//! `fantastic_kernel` — the pure **headless host** binary: composes the kernel
//! lib + default bundle set, boots, serves, and blocks. It carries NO
//! interactive front-end (no REPL, no renderer, no PTY) — the `fantastic` shell
//! (`src/tui/`) owns all of that and embeds the kernel as a library.
//!
//! Modes, matched in this order:
//!
//! 1. `help` / `-h` / `--help` as the FIRST word (later words ignored) —
//!    print the `cli` bundle's `help.md`, exit 0.
//! 2. `fantastic_kernel reflect [<agent_id>] [k=v ...]` — one-shot reflect on
//!    root (or a specific id). No lock acquired; works while a daemon owns
//!    the dir.
//! 3. `fantastic_kernel <agent_id> <verb> [k=v ...]` — one-shot RPC.
//!    Acquires the lock; refuses with a `[call] …` line if a daemon
//!    already holds it.
//! 4. exactly ONE remaining word — the 4-line usage on stderr, exit 2.
//! 5. `fantastic_kernel` (no args) — daemon mode. Bootstrap the state folder,
//!    dispatch `boot` on every loaded agent, then block until
//!    SIGINT/SIGTERM, then `shutdown` gracefully — when the root record says
//!    `daemon: true`. Otherwise it boots nothing and exits 0.
//!
//! The daemon stops on stdin end of file when `--exit-on-stdin-eof` is given.
//!
//! Every mode autoloads `.env` first and honours `--ledger-cap` /
//! `FANTASTIC_LEDGER_CAP`, `--statedir DIR` (the state folder, default
//! `<workdir>/.fantastic`) and `--workdir DIR` (the work folder, default the current
//! folder), each stripped from argv wherever it sits.

use fantastic_bundle::{is_space, py_json_dumps, py_splitlines, py_strip};
use fantastic_kernel::bootstrap::{self, BootedKernel, BootstrapOptions, DEFAULT_ROOT_ID};
use fantastic_kernel::{lock, AgentId, BundleRegistry, Item, KernelError};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

mod sys;

/// Stop the kernel in the order the durable store needs: every row flushed
/// (`shutdown`), THEN each sqlite_store folds its WAL into its file and closes,
/// and the caller releases the lock last (as the app's host does).
async fn stop_kernel(kernel: &Arc<fantastic_kernel::Kernel>) {
    kernel.shutdown().await;
    for line in fantastic_sqlite_store::close_all(kernel) {
        fantastic_kernel::elog!("[kernel] shutdown: {line}");
    }
}

fn register_default_bundles() -> BundleRegistry {
    let mut reg = BundleRegistry::new();

    // ── Always-available bundles (work under both `desktop` and `embedded`).
    //
    // None of these spawn subprocesses, fork, or load dynamic libraries,
    // so they all compile + run on iOS. The Bundle trait is the only
    // dependency the kernel cares about; everything below is pure-Rust
    // async over axum/tokio.
    // THE ROOT LOADER. `kernel_state.tools` is the root's own handler_module —
    // without it the tree root has a bundle that is not installed, so its boot
    // (the guid, the record writer) never runs.
    reg.register(
        fantastic_core::HANDLER_MODULE,
        fantastic_core::KernelStateBundle::default(),
    );
    reg.register("file_bridge.tools", fantastic_file::FileBundle::default());
    // THE MEMORY STORE in RAM — the root's `memory_store_id` and every AI agent's
    // name one. Ephemeral: gone with the process.
    reg.register(
        fantastic_ram_store::HANDLER_MODULE,
        fantastic_ram_store::RamStoreBundle::default(),
    );
    // THE DURABLE STORE — the same verbs over one SQLite file. Which file is
    // CONFIG: the record's `path` (relative to the work folder), never hardcoded.
    reg.register(
        fantastic_sqlite_store::HANDLER_MODULE,
        fantastic_sqlite_store::SqliteStoreBundle,
    );
    // SECRETS BY REF — every AI backend reads its key here (`credentials:
    // {store, ref}` on its record), before each request. The OS keychain is
    // reached only by a store whose record chooses `backend: keychain`.
    reg.register(
        fantastic_credential_store::HANDLER_MODULE,
        fantastic_credential_store::CredentialStoreBundle::default(),
    );
    // A MAILBOX — IMAP read, SMTP send behind a person's approval; its login is a
    // credential-store ref on its record.
    reg.register(
        fantastic_mail::HANDLER_MODULE,
        fantastic_mail::MailBundle::default(),
    );
    // TEST-ONLY. The shared e2e scenarios declare stateful fixture roles
    // (`dispenser`, `flaky_plant`, `purchase_desk`) that other runtimes register
    // in process. A compiled kernel can only run what is compiled in, and the
    // e2e driver reaches this binary over REST, so without these three the
    // scenarios naming them are SKIPPED. Behind a feature: a default build has
    // none of it. UNLISTED: they are registered with
    // `register_unlisted` (no `fantastic.bundles` entry point), so they dispatch
    // but never appear in the `bundles` catalog.
    #[cfg(feature = "scenario-probes")]
    {
        use fantastic_scenario_probes as probes;
        reg.register_unlisted(probes::DISPENSER_MODULE, probes::DispenserProbe::default());
        reg.register_unlisted(probes::PLANT_MODULE, probes::PlantProbe::default());
        reg.register_unlisted(probes::PURCHASE_MODULE, probes::PurchaseProbe::default());
        // THE HUMAN, as an agent. Every AI probe tasks its model through this
        // one, so the task is a gated `user -> ai` send with a ledger row
        // instead of an operator injection from outside the kernel.
        reg.register_unlisted(probes::USER_MODULE, probes::UserProbe::default());
        reg.register_unlisted(probes::ORACLE_MODULE, probes::OracleProbe::default());
        // In-flight, failing and timed work: what a timeout, a stop or a
        // reboot lands on.
        reg.register_unlisted(probes::SLOW_MODULE, probes::SlowProbe::default());
        // The `docs_mechanics` vault: opens with a code only its detailed docs teach.
        reg.register_unlisted(probes::VAULT_MODULE, probes::VaultProbe::default());
    }
    reg.register("web.tools", fantastic_web::WebBundle);
    reg.register("web_ws.tools", fantastic_web_ws::WebWsBundle);
    reg.register("web_rest.tools", fantastic_web_rest::WebRestBundle);
    reg.register("scheduler.tools", fantastic_scheduler::SchedulerBundle);
    reg.register(
        fantastic_static_loader::HANDLER_MODULE,
        fantastic_static_loader::StaticLoaderBundle,
    );
    reg.register(
        "ollama_backend.tools",
        fantastic_ollama_backend::OllamaBackendBundle,
    );
    reg.register(
        fantastic_openai_backend::HANDLER_MODULE,
        fantastic_openai_backend::OpenAiBackendBundle,
    );
    // The bridge ships TWO derivations of io_bridge (mirrors py's separate
    // ws_bridge + relay_connector bundles): ws/ssh transports vs the relay-kernel router.
    reg.register("ws_bridge.tools", fantastic_bridge::WsBridgeBundle);
    reg.register(
        "relay_connector.tools",
        fantastic_bridge::RelayConnectorBundle,
    );
    reg.register(
        fantastic_responses_backend::HANDLER_MODULE,
        fantastic_responses_backend::ResponsesBundle,
    );
    reg.register(
        fantastic_vllm_backend::HANDLER_MODULE,
        fantastic_vllm_backend::VllmBundle,
    );
    reg.register(
        fantastic_anthropic_backend::HANDLER_MODULE,
        fantastic_anthropic_backend::AnthropicBundle,
    );
    // the AI agent apart from any provider: it completes through `provider_id`
    reg.register(
        fantastic_ai_core::chat_bundle::HANDLER_MODULE,
        fantastic_ai_core::chat_bundle::AiChatBundle,
    );
    // a remote MCP server (protocol 2026-07-28) as an agent: its tools are the
    // agent's verbs
    reg.register(
        fantastic_mcp_client::HANDLER_MODULE,
        fantastic_mcp_client::McpClientBundle::default(),
    );
    // Apple's on-device model — the swift FMCore through its C ABI on macOS.
    // Registered in both tiers and on every target, as swift's registry does:
    // where the model cannot run, a send fails naming why. Registering it calls
    // nothing; the model is asked only when an agent is used.
    reg.register(
        fantastic_foundation_models_backend::HANDLER_MODULE,
        fantastic_foundation_models_backend::FoundationModelsBackendBundle::system(),
    );
    // ── Full-tier-only bundles (subprocess / dynamic-loading / etc.).
    //
    // These spawn child processes (`std::process::Command` /
    // `tokio::process::Command`). The `embedded` build (iOS Lite,
    // visionOS, sandboxed macOS) compiles cleanly without them — the
    // `optional = true` dep + `#[cfg(feature = "full")]` gate enforces
    // that at compile time.
    #[cfg(feature = "full")]
    {
        // Via the exported const: the root reflect's `self_extension`
        // advertises executors by intersecting its table with THIS registry,
        // so a typo'd literal here would silently drop the one executor from
        // what a model is told it has.
        reg.register(
            fantastic_exec_bridge::HANDLER_MODULE,
            fantastic_exec_bridge::ExecBridgeBundle,
        );
        // the base a folder bundle (`<root>/bundles/<name>/`, `base: py_agent`)
        // extends — it runs the folder's program
        reg.register(
            fantastic_py_agent::HANDLER_MODULE,
            fantastic_py_agent::PyAgentBundle,
        );
    }

    reg
}

#[tokio::main]
async fn main() -> ExitCode {
    // NO tracing subscriber. It wrote ANSI WARN lines to STDOUT ahead of
    // a one-shot's reply, so stdout stopped parsing as JSON; diagnostics are
    // plain, explicit lines.

    // `.env` autoload is the FIRST step of every mode.
    let loaded = load_dotenv(Path::new(".env"));
    if loaded > 0 {
        eprintln!("[kernel] loaded {loaded} var(s) from .env");
    }

    let args: Vec<String> = std::env::args().skip(1).collect();
    // `--ledger-cap` is stripped from argv wherever it sits, then the
    // environment. A value that is not an integer kills the process
    // (the error is raised straight out of the dispatch).
    let (args, cap) = match ledger_cap_from(args) {
        Ok(pair) => pair,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let (args, dirs) = match dirs_from(args) {
        Ok(pair) => pair,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let (args, exit_on_stdin_eof) = exit_on_stdin_eof_from(args);
    match dispatch(args, cap, dirs, exit_on_stdin_eof).await {
        Ok(code) => code,
        Err(e) => {
            // The error prints as `[kernel] {e}` on stderr and exits 1 — a lock conflict (its
            // 3-line text on `KernelError::LockHeld`'s Display) and a failed
            // `kernel_start` alike.
            eprintln!("[kernel] {e}");
            ExitCode::FAILURE
        }
    }
}

/// A one-shot's bootstrap (`call`, `init`): the disk kernel WITH the workdir lock
/// — the daemon's own flock, taken by the bootstrap. A live holder is `Ok(None)`
/// after `refusal(pid)` (the pid its file names) went to stderr, and the caller
/// exits with status 1. There is no pid pre-check: a lock file naming a pid that
/// is alive but holds no flock (a reused pid) is stale, and taken over.
fn one_shot_bootstrap(
    state_dir: &Path,
    work_dir: &Path,
    refusal: impl FnOnce(u32) -> String,
) -> Result<Option<BootedKernel>, Box<dyn std::error::Error>> {
    match bootstrap::bootstrap(
        register_default_bundles(),
        BootstrapOptions::daemon(state_dir, work_dir),
    ) {
        Ok(booted) => Ok(Some(booted)),
        Err(KernelError::LockHeld { pid }) => {
            eprintln!("{}", refusal(pid));
            Ok(None)
        }
        Err(e) => Err(e.into()),
    }
}

/// The four-line usage for a single positional with no verb, byte for byte. Printed to stderr; the
/// process then exits 2.
const USAGE: &str = concat!(
    "usage: fantastic <id> <verb> [k=v ...]\n",
    "       fantastic reflect [<id>]\n",
    "       fantastic                              (interactive REPL when stdin is a tty;\n",
    "                                               daemon if the root says daemon: true)",
);

/// `KEY=value` lines from `.env`
/// in the cwd into the environment. Blank and `#` lines skipped, a leading
/// `export ` tolerated, matching surrounding quotes stripped, NO expansion — and
/// an entry already in the environment always wins (the shell beats the file).
/// Returns how many vars were actually set.
fn load_dotenv(path: &Path) -> usize {
    if !path.exists() {
        return 0;
    }
    let Ok(text) = std::fs::read_to_string(path) else {
        return 0;
    };
    let mut count = 0usize;
    for raw in py_splitlines(&text) {
        let mut line = py_strip(raw);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(rest) = line.strip_prefix("export ") {
            line = rest.trim_start_matches(is_space);
        }
        let Some((key, val)) = line.split_once('=') else {
            continue;
        };
        let key = py_strip(key);
        let mut val = py_strip(val);
        if key.is_empty() {
            continue;
        }
        let first = val.chars().next();
        if val.chars().count() >= 2
            && matches!(first, Some('\'') | Some('"'))
            && val.chars().next_back() == first
        {
            let mut it = val.chars();
            it.next();
            it.next_back();
            val = it.as_str();
        }
        if std::env::var_os(key).is_none() {
            std::env::set_var(key, val);
            count += 1;
        }
    }
    count
}

/// `--ledger-cap <v>` is removed
/// from argv wherever it sits — but ONLY when a value follows, so a trailing bare
/// flag stays an ordinary word. With no flag the value comes from
/// `FANTASTIC_LEDGER_CAP`. `inf` means unbounded; anything else must parse as
/// an integer.
///
/// `Ok((argv, None))` = the cap was never set (leave the ledger's own default);
/// `Ok((argv, Some(cap)))` = set it, where `cap` is `None` for unbounded.
#[allow(clippy::type_complexity)]
fn ledger_cap_from(argv: Vec<String>) -> Result<(Vec<String>, Option<Option<usize>>), String> {
    let mut raw: Option<String> = None;
    let mut out: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < argv.len() {
        if argv[i] == "--ledger-cap" && i + 1 < argv.len() {
            raw = Some(argv[i + 1].clone());
            i += 2;
            continue;
        }
        out.push(argv[i].clone());
        i += 1;
    }
    if raw.is_none() {
        raw = std::env::var("FANTASTIC_LEDGER_CAP").ok();
    }
    let Some(raw) = raw else {
        return Ok((out, None));
    };
    if raw == "inf" {
        return Ok((out, Some(None)));
    }
    // the operator's flag, read as the count it is: `inf` or a non-negative integer
    match raw.parse::<usize>() {
        Ok(n) => Ok((out, Some(Some(n)))),
        Err(e) => Err(format!("--ledger-cap {raw:?}: {e}")),
    }
}

/// The text this binary builds (#760), by key.
static TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/texts.txt"));

/// The `--statedir DIR` and `--workdir DIR` a command line names, as `(statedir, workdir)`.
type Dirs = (Option<PathBuf>, Option<PathBuf>);

/// `--statedir DIR` and `--workdir DIR` are removed from argv wherever they sit. A flag
/// with no folder after it is an error, as on `fantastic`.
fn dirs_from(argv: Vec<String>) -> Result<(Vec<String>, Dirs), String> {
    let (mut out, mut dirs): (Vec<String>, Dirs) = (Vec::new(), (None, None));
    let mut it = argv.into_iter();
    while let Some(a) = it.next() {
        let slot = match a.as_str() {
            "--statedir" => &mut dirs.0,
            "--workdir" => &mut dirs.1,
            _ => {
                out.push(a);
                continue;
            }
        };
        match it.next() {
            Some(v) if !v.starts_with("--") => *slot = Some(PathBuf::from(v)),
            _ => return Err(TEXTS.render("needs_folder", &[("flag", &a)])),
        }
    }
    Ok((out, dirs))
}

/// `--exit-on-stdin-eof`: removed from argv wherever it sits. The daemon then
/// stops, on the SIGTERM path, when its stdin reaches end of file — the host
/// that holds the other end of the pipe died or closed it.
fn exit_on_stdin_eof_from(argv: Vec<String>) -> (Vec<String>, bool) {
    let n = argv.len();
    let out: Vec<String> = argv
        .into_iter()
        .filter(|a| a != "--exit-on-stdin-eof")
        .collect();
    let found = out.len() != n;
    (out, found)
}

/// Resolves when `input` reaches end of file or fails to read. A plain thread, not
/// a runtime blocking task: the process may leave while the read is still waiting.
fn stdin_eof_from<R: std::io::Read + Send + 'static>(
    mut input: R,
) -> tokio::sync::oneshot::Receiver<()> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while matches!(input.read(&mut buf), Ok(n) if n > 0) {}
        let _ = tx.send(());
    });
    rx
}

/// Apply the parsed `--ledger-cap` to a freshly bootstrapped kernel. Every mode
/// bootstraps its own kernel, so every mode applies it.
fn apply_ledger_cap(booted: &BootedKernel, cap: Option<Option<usize>>) {
    if let Some(cap) = cap {
        booted.kernel.set_ledger_cap(cap);
    }
}

async fn dispatch(
    args: Vec<String>,
    cap: Option<Option<usize>>,
    (statedir, workdir): Dirs,
    exit_on_stdin_eof: bool,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let work_dir = match workdir {
        Some(w) => std::path::absolute(w)?,
        None => std::env::current_dir()?,
    };
    let state_dir = bootstrap::state_dir_for(statedir.as_deref(), Some(&work_dir))?;

    // Mode 1: `help` / `-h` / `--help` as the FIRST word — later words are
    // IGNORED. The bootstrap here takes no
    // lock, so it writes nothing and works under a running daemon.
    if matches!(
        args.first().map(String::as_str),
        Some("-h") | Some("--help") | Some("help")
    ) {
        let opts = BootstrapOptions::one_shot(&state_dir, &work_dir);
        let booted = bootstrap::bootstrap(register_default_bundles(), opts)?;
        apply_ledger_cap(&booted, cap);
        // The help is the kernel's own verb docs (its `reflect` at a tier),
        // rendered from its declarations.
        let reply = one_call(
            &booted.kernel,
            Item::new(
                AgentId::from("kernel"),
                json!({"type": "reflect", "tier": "oneliners", "tree": "none"}),
            ),
        )
        .await;
        println!("{}", py_json_dumps(&reply, true, Some(2)));
        // Every non-daemon mode ends with an idempotent kernel
        // shutdown, even here where no
        // lock was ever taken.
        stop_kernel(&booted.kernel).await;
        return Ok(ExitCode::SUCCESS);
    }

    // Mode 2: `reflect [<id>] [k=v ...]`. The first token after `reflect`
    // is the target unless it's a `k=v` pair (then target defaults to the
    // root); remaining `k=v` compose the reflect payload — `tree=ids`,
    // `bundles=all`, etc.
    if args.first().map(String::as_str) == Some("reflect") {
        let opts = BootstrapOptions::one_shot(&state_dir, &work_dir);
        let booted = bootstrap::bootstrap(register_default_bundles(), opts)?;
        apply_ledger_cap(&booted, cap);
        let rest = &args[1..];
        let (target, kvs): (String, &[String]) = match rest.first() {
            Some(first) if !first.contains('=') => (first.clone(), &rest[1..]),
            _ => (DEFAULT_ROOT_ID.to_string(), rest),
        };
        let payload = match typed_payload(&booted.kernel, &target, "reflect", kvs) {
            Ok(p) => p,
            Err(refused) => return Ok(refuse_args(&refused)),
        };
        let reply = one_call(
            &booted.kernel,
            Item::new(AgentId::from(target.as_str()), Value::Object(payload)),
        )
        .await;
        // The reply prints through `py_json_dumps`: indented JSON with ASCII
        // escapes and its own float spelling, not serde's pretty printer.
        println!("{}", py_json_dumps(&reply, true, Some(2)));
        // Every non-daemon mode ends with an idempotent kernel shutdown.
        stop_kernel(&booted.kernel).await;
        return Ok(ExitCode::SUCCESS);
    }

    // Mode 2.5: `init <loader_bundle> <manifest>` — seed a
    // declarative loader.
    if args.first().map(String::as_str) == Some("init") {
        let rest = &args[1..];
        if rest.len() < 2 {
            // lockless: the usage error writes nothing
            let opts = BootstrapOptions::one_shot(&state_dir, &work_dir);
            let booted = bootstrap::bootstrap(register_default_bundles(), opts)?;
            apply_ledger_cap(&booted, cap);
            eprintln!(
                "usage: fantastic init <loader_bundle> <manifest>\n   \
                 e.g. fantastic init static_loader ./fantastic.yaml"
            );
            stop_kernel(&booted.kernel).await;
            return Ok(ExitCode::from(2));
        }
        let loader_name = rest[0].clone();
        let manifest = rest[1].clone();
        // THE DAEMON'S OWN LOCK — the flock the bootstrap takes; a live holder
        // refuses with `init`'s line (see [`one_shot_bootstrap`]).
        let Some(booted) = one_shot_bootstrap(&state_dir, &work_dir, |pid| {
            format!("[init] another fantastic owns this dir (pid={pid}). Stop it first.")
        })?
        else {
            return Ok(ExitCode::from(1));
        };
        apply_ledger_cap(&booted, cap);
        let root_id = booted.kernel.root().expect("root").id.clone();
        // Boot the root loader so the new record subscribes + persists: a
        // lifecycle hook, run directly (Q2).
        boot_root(&booted.kernel).await;
        // `create_agent` boots the loader child → its own boot reads the
        // manifest and hydrates the roster. The kernel never parses YAML;
        // the loader does. No duplicate-init guard: a store-less kernel
        // creates again on every run; only a persisted record makes
        // `create_agent` refuse (the same id twice). Once loaded the loader is
        // an agent like any other: its roster pass is its own sends, so the
        // operator gives it a create line on itself.
        let reply = one_call(
            &booted.kernel,
            Item::new(
                root_id.clone(),
                json!({
                    "type": "create_agent",
                    // The ROOT'S OWN
                    // id, not the reserved `kernel` address.
                    "parent_id": root_id.as_str(),
                    "handler_module": format!("{loader_name}.tools"),
                    "id": loader_name,
                    "manifest": manifest,
                    "can": {loader_name.as_str(): {"create": {"who": ["*"], "what": "*"}}},
                }),
            ),
        )
        .await;
        println!("{}", py_json_dumps(&reply, true, Some(2)));
        booted.kernel.flush_records().await;
        // The lock release, THEN the kernel shutdown — see the same
        // note on Mode 3 below.
        bootstrap::shutdown(&state_dir)?;
        stop_kernel(&booted.kernel).await;
        return Ok(ExitCode::SUCCESS);
    }

    // Mode 3: `<id> <verb> [k=v ...]`. `boot` is an agent id like any other
    // — `boot x` is routed here, it never means "daemon".
    if args.len() >= 2 {
        let id = args[0].clone();
        let verb = args[1].clone();
        // THE DAEMON'S OWN LOCK, the flock the bootstrap takes; a live
        // holder refuses with the `[call]` line, not the kernel's LockHeld
        // text (see [`one_shot_bootstrap`]).
        let Some(booted) = one_shot_bootstrap(&state_dir, &work_dir, |pid| {
            format!(
                "[call] another fantastic owns this dir (pid={pid}). Stop it, or forward \
                 your call over the WS bridge (see ws_bridge bundle)."
            )
        })?
        else {
            return Ok(ExitCode::from(1));
        };
        apply_ledger_cap(&booted, cap);
        // THE VALUES take the type the verb's declaration asks for (the kernel is up, so
        // its bundles' declared verbs are known).
        let payload = match typed_payload(&booted.kernel, &id, &verb, &args[2..]) {
            Ok(p) => p,
            Err(refused) => return Ok(refuse_args(&refused)),
        };
        // BOOT THE ROOT LOADER so this call's mutations (create/update/delete)
        // subscribe and persist. The debounce never ticks before we exit, so
        // the writer is drained synchronously after the call.
        boot_root(&booted.kernel).await;
        let reply = one_call(
            &booted.kernel,
            Item::new(AgentId::from(id.as_str()), Value::Object(payload)),
        )
        .await;
        println!("{}", py_json_dumps(&reply, true, Some(2)));
        booted.kernel.flush_records().await;
        // The lock release, THEN the kernel shutdown: the lock is
        // released synchronously inside the call, and the kernel shutdown
        // runs LAST, at process exit.
        bootstrap::shutdown(&state_dir)?;
        stop_kernel(&booted.kernel).await;
        return Ok(ExitCode::SUCCESS);
    }

    // Mode 4: exactly ONE remaining word that is not a subcommand — the
    // usage on stderr, exit 2. The workdir
    // is seeded first, as it is for every other mode.
    if !args.is_empty() {
        let opts = BootstrapOptions::one_shot(&state_dir, &work_dir);
        let booted = bootstrap::bootstrap(register_default_bundles(), opts)?;
        apply_ledger_cap(&booted, cap);
        eprintln!("{USAGE}");
        // The exit 2 still runs the shutdown chain.
        stop_kernel(&booted.kernel).await;
        return Ok(ExitCode::from(2));
    }

    // Mode 5: daemon.
    //
    // NO LOCK YET — hydration only, so the "nothing to serve" decision below
    // can be made BEFORE the lock and before any
    // boot. There is no tty REPL: this binary
    // stays headless on a tty, exactly as its own doc comment declares —
    // only the web-daemon half of the decision exists.
    let opts = BootstrapOptions::one_shot(&state_dir, &work_dir);
    let booted = bootstrap::bootstrap(register_default_bundles(), opts)?;
    apply_ledger_cap(&booted, cap);
    let kernel = Arc::clone(&booted.kernel);

    // THE ROOT'S RECORD SAYS whether this run is a daemon (`daemon: true`); no agent is
    // looked for by its bundle.
    let daemon = kernel.root().is_some_and(|r| {
        r.record()
            .meta
            .get("daemon")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
    });
    if !daemon {
        // nothing to serve: silent, exit 0, no lock ever taken.
        return Ok(ExitCode::SUCCESS);
    }

    // LOCK-FIRST, before booting, so port binds don't happen on
    // conflict. `?` surfaces `KernelError::LockHeld` through main()'s
    // `[kernel] {e}` printer.
    lock::acquire(&state_dir)?;
    // A fresh root's record lands only now, under the lock.
    let mut booted = booted;
    booted.write_seed()?;

    // THE START SEQUENCE — the root's memory store first, then everyone. A root with no `memory_store_id` does not
    // start: fail loud, exit non-zero — the lock released and the agents torn
    // down on the way out.
    let started = kernel.start(true).await;
    if let Some(mut msg) = fantastic_kernel::refusal::error_text(&started) {
        if let Some(hint) = started
            .get("hint")
            .and_then(Value::as_str)
            .filter(|h| !h.is_empty())
        {
            msg.push_str(&format!("\n  hint: {hint}"));
        }
        stop_kernel(&kernel).await;
        bootstrap::shutdown(&state_dir)?;
        return Err(msg.into());
    }

    // The stop handlers go in BEFORE `[kernel] up`: whoever reads that line may
    // signal at once, and a SIGTERM that landed before the handler existed took
    // the default action — the process died with no teardown and the lock held
    // (the daemon output test flaked on exactly that window).
    let mut stop = match sys::StopSignals::install() {
        Ok(s) => s,
        Err(e) => {
            stop_kernel(&kernel).await;
            bootstrap::shutdown(&state_dir)?;
            return Err(format!("cannot install the stop-signal handlers: {e}").into());
        }
    };

    // The `[kernel] up` line, flushed. The tty half
    // (`cli` intro/booted verbs) does not exist (above).
    println!("[kernel] up");
    let _ = std::io::Write::flush(&mut std::io::stdout());

    let stdin_eof = exit_on_stdin_eof.then(|| stdin_eof_from(std::io::stdin()));
    let sig = tokio::select! {
        sig = stop.recv() => sig,
        // The host is gone: the same stop path as a SIGTERM.
        _ = async {
            match stdin_eof {
                Some(rx) => { let _ = rx.await; }
                None => std::future::pending::<()>().await,
            }
        } => TEXTS.text("stdin_eof"),
        // A root-only `kernel_stop` verb fired (over web_rest / web_ws).
        // The verb already DEFERRED this signal ~100ms (see send.rs) so the
        // ack was enqueued + flushed over the web surface (WS frame across
        // out_tx -> send_task -> sink; HTTP body written by hyper after the
        // handler returned) before we got here. This extra short grace is
        // belt-and-suspenders before we drain the listeners below.
        // Backend-agnostic stop: this exit stops the container (PID 1) or
        // kills the bare process, identically. The `kernel_stop`
        // verb sets the SAME `stop` event a signal does, but does NOT
        // go through the signal path — no per-signal line for this branch.
        _ = kernel.shutdown_requested() => {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            "kernel_stop"
        },
    };
    // The exact per-OS-signal line: a
    // leading blank line, the signal's name, stderr, flushed.
    if sig != "kernel_stop" {
        fantastic_kernel::elog!("\n[kernel] {sig} — shutting down...");
    }
    // A SECOND stop signal while the stop is waiting for in-flight work: stop waiting
    // and go on to the checkpoint.
    let hurry = {
        let k = Arc::clone(&kernel);
        tokio::spawn(async move {
            let again = stop.recv().await;
            fantastic_kernel::elog!("[kernel] {again} again — not waiting for in-flight work");
            k.hurry_shutdown();
        })
    };
    // ALWAYS-RUN CLEANUP: depth-first call each
    // agent's `on_shutdown`/`on_delete` hook. Idempotent — `Kernel::
    // shutdown`'s own completion flag makes a second call a no-op.
    fantastic_kernel::elog!("[kernel] tearing down agents...");
    stop_kernel(&kernel).await;
    hurry.abort();
    fantastic_kernel::elog!("[kernel] down");
    // Lock release LAST — it wraps the whole
    // boot-through-teardown body, so it runs AFTER the teardown prints above.
    bootstrap::shutdown(&state_dir)?;
    Ok(ExitCode::SUCCESS)
}

/// A `k=v` that is not the type its verb declares: the refusal, on stderr, exit 1.
fn refuse_args(refused: &Value) -> ExitCode {
    eprintln!(
        "{}",
        serde_json::to_string_pretty(refused).unwrap_or_default()
    );
    ExitCode::from(1)
}

/// THE ONE-SHOT CALL (#795): `item` is the operator's call, and its settle comes back
/// to this process as a message — the one message a one-shot run reads before it
/// prints the result and ends. The result (a refusal as data).
async fn one_call(kernel: &Arc<fantastic_kernel::Kernel>, item: Item) -> Value {
    let (tx, mut inbox) = tokio::sync::mpsc::unbounded_channel();
    fantastic_kernel::send::as_operator(kernel.call_then(item, move |out| async move {
        let _ = tx.send(out.result);
    }))
    .await;
    inbox.recv().await.unwrap_or(Value::Null)
}

/// Boot the ROOT LOADER so this run's mutations (create/update/delete) subscribe and
/// persist: the root's `boot` hook, a lifecycle hook run directly (Q2, `announce`).
async fn boot_root(kernel: &Arc<fantastic_kernel::Kernel>) {
    if let Some(root) = kernel.root() {
        let _ = kernel.announce(&root, json!({"type": "boot"})).await;
    }
}

/// The payload of a one-shot `fantastic <id> <verb> k=v …` call: each value is read as
/// the type the verb's OWN declaration asks for that argument (`limit=7` is the integer 7
/// where the verb declares an integer, the text `7` where it declares text; a JSON
/// literal is a list or an object only where the verb declares one). The reader is the
/// kernel's ([`fantastic_kernel::typing`]), the same code the model's `<k>v</k>` goes
/// through; a value that is not its declared type is refused by argument name, and an
/// agent or verb this kernel does not declare is refused by the reader.
fn typed_payload(
    kernel: &std::sync::Arc<fantastic_kernel::Kernel>,
    target: &str,
    verb: &str,
    kvs: &[String],
) -> Result<Map<String, Value>, Value> {
    let mut pairs: Vec<(String, String)> = Vec::new();
    for kv in kvs {
        let Some((k, v)) = kv.split_once('=') else {
            return Err(fantastic_kernel::refusal::bad(
                verb,
                kv,
                "written k=v (an argument without `=` is refused, never dropped)",
            ));
        };
        pairs.push((k.to_string(), v.to_string()));
    }
    fantastic_kernel::typing::operator_payload(kernel, target, verb, &pairs)
}

#[cfg(test)]
mod typed_payload_tests {
    use super::typed_payload;
    use serde_json::json;
    use std::sync::Arc;

    #[test]
    fn a_value_for_an_undeclared_verb_stays_the_text_written() {
        let kernel = Arc::new(fantastic_kernel::Kernel::new());
        let p = typed_payload(
            &kernel,
            "nobody",
            "ping",
            &["n=42".into(), "flag=true".into(), "w=[1]".into()],
        )
        .unwrap();
        assert_eq!(
            serde_json::Value::Object(p),
            json!({"type": "ping", "n": "42", "flag": "true", "w": "[1]"})
        );
    }

    #[test]
    fn an_argument_without_an_equals_sign_is_refused_not_dropped() {
        let kernel = Arc::new(fantastic_kernel::Kernel::new());
        let e = typed_payload(
            &kernel,
            "nobody",
            "ping",
            &["n=42".into(), "no_equals".into()],
        )
        .unwrap_err();
        assert_eq!(e["reason"], json!("bad_arg"));
        assert_eq!(e["arg"], json!("no_equals"));
    }
}

/// The `bundles` catalog lists INSTALLABLE bundles only. The e2e probes
/// are registered with `register_unlisted` (no
/// `fantastic.bundles` entry point), so they dispatch but never reach
/// `reflect bundles=ids`.
#[cfg(all(test, feature = "scenario-probes"))]
mod catalog_tests {
    use super::register_default_bundles;
    use fantastic_scenario_probes as probes;

    #[test]
    fn scenario_probes_dispatch_but_are_not_in_the_catalog() {
        let reg = register_default_bundles();
        let listed: Vec<&str> = reg.catalog().map(|(hm, _)| hm).collect();
        for hm in [
            probes::DISPENSER_MODULE,
            probes::PLANT_MODULE,
            probes::PURCHASE_MODULE,
            probes::USER_MODULE,
            probes::ORACLE_MODULE,
            probes::SLOW_MODULE,
        ] {
            assert!(reg.get(hm).is_some(), "{hm} must still dispatch");
            assert!(
                !listed.contains(&hm),
                "{hm} is a fixture, not a bundle: {listed:?}"
            );
        }
        assert!(listed.contains(&"file_bridge.tools"), "{listed:?}");
    }
}

/// The `.env` loader and the `--ledger-cap` tests. Each `.env` case uses its own key names: the loader
/// writes to the PROCESS environment, which the whole test binary shares.
#[cfg(test)]
mod cli_shell_tests {
    use super::{ledger_cap_from, load_dotenv, USAGE};

    fn write_env(body: &str) -> (tempfile::TempDir, std::path::PathBuf) {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join(".env");
        std::fs::write(&path, body).unwrap();
        (tmp, path)
    }

    #[test]
    fn a_missing_env_file_is_a_silent_noop() {
        let tmp = tempfile::TempDir::new().unwrap();
        assert_eq!(load_dotenv(&tmp.path().join(".env")), 0);
    }

    #[test]
    fn basic_pairs_blank_lines_and_comments() {
        let (_t, p) =
            write_env("\n# a comment\n   \nDOTENV_T1_FOO=bar\n# another\nDOTENV_T1_BAZ=qux\n");
        std::env::remove_var("DOTENV_T1_FOO");
        std::env::remove_var("DOTENV_T1_BAZ");
        assert_eq!(load_dotenv(&p), 2);
        assert_eq!(std::env::var("DOTENV_T1_FOO").unwrap(), "bar");
        assert_eq!(std::env::var("DOTENV_T1_BAZ").unwrap(), "qux");
    }

    #[test]
    fn the_shell_wins_over_the_file() {
        let (_t, p) = write_env("DOTENV_T2_FOO=from-file\n");
        std::env::set_var("DOTENV_T2_FOO", "from-shell");
        assert_eq!(load_dotenv(&p), 0, "nothing is actually set");
        assert_eq!(std::env::var("DOTENV_T2_FOO").unwrap(), "from-shell");
    }

    #[test]
    fn matching_surrounding_quotes_are_stripped() {
        let (_t, p) = write_env(
            "DOTENV_T3_A=\"quoted value\"\n\
             DOTENV_T3_B='single quoted'\n\
             DOTENV_T3_C=unquoted\n\
             DOTENV_T3_D=\"mixed'\n",
        );
        for k in ["DOTENV_T3_A", "DOTENV_T3_B", "DOTENV_T3_C", "DOTENV_T3_D"] {
            std::env::remove_var(k);
        }
        assert_eq!(load_dotenv(&p), 4);
        assert_eq!(std::env::var("DOTENV_T3_A").unwrap(), "quoted value");
        assert_eq!(std::env::var("DOTENV_T3_B").unwrap(), "single quoted");
        assert_eq!(std::env::var("DOTENV_T3_C").unwrap(), "unquoted");
        // Mismatched quotes are LEFT as written.
        assert_eq!(std::env::var("DOTENV_T3_D").unwrap(), "\"mixed'");
    }

    #[test]
    fn export_prefix_is_tolerated_including_extra_space() {
        let (_t, p) = write_env("export DOTENV_T4_FOO=bar\nexport  DOTENV_T4_BAZ=qux\n");
        std::env::remove_var("DOTENV_T4_FOO");
        std::env::remove_var("DOTENV_T4_BAZ");
        assert_eq!(load_dotenv(&p), 2);
        assert_eq!(std::env::var("DOTENV_T4_FOO").unwrap(), "bar");
        assert_eq!(std::env::var("DOTENV_T4_BAZ").unwrap(), "qux");
    }

    #[test]
    fn lines_without_an_equals_and_empty_keys_are_skipped() {
        let (_t, p) = write_env("garbage line no equals\n=value\nDOTENV_T5_FOO=bar\n");
        std::env::remove_var("DOTENV_T5_FOO");
        assert_eq!(load_dotenv(&p), 1);
        assert_eq!(std::env::var("DOTENV_T5_FOO").unwrap(), "bar");
    }

    #[test]
    fn everything_after_the_first_equals_is_the_value() {
        let (_t, p) = write_env("DOTENV_T6_URL=postgres://u:p@host/db?sslmode=require\n");
        std::env::remove_var("DOTENV_T6_URL");
        assert_eq!(load_dotenv(&p), 1);
        assert_eq!(
            std::env::var("DOTENV_T6_URL").unwrap(),
            "postgres://u:p@host/db?sslmode=require"
        );
    }

    #[test]
    fn usage_is_four_lines() {
        let lines: Vec<&str> = USAGE.split('\n').collect();
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[0], "usage: fantastic <id> <verb> [k=v ...]");
        assert_eq!(lines[1], "       fantastic reflect [<id>]");
        // The alignment IS the text: these exact columns.
        assert_eq!(lines[2].len(), 84);
        assert_eq!(lines[3].len(), 84);
        assert!(lines[3].starts_with("                                               daemon "));
    }

    #[test]
    fn the_stdin_flag_is_stripped_wherever_it_sits() {
        let argv = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<String>>();
        let (rest, on) = super::exit_on_stdin_eof_from(argv(&["--exit-on-stdin-eof", "a", "b"]));
        assert_eq!((rest, on), (argv(&["a", "b"]), true));
        let (rest, on) = super::exit_on_stdin_eof_from(argv(&["a", "--exit-on-stdin-eof"]));
        assert_eq!((rest, on), (argv(&["a"]), true));
        let (rest, on) = super::exit_on_stdin_eof_from(argv(&["a", "b"]));
        assert_eq!((rest, on), (argv(&["a", "b"]), false));
    }

    #[tokio::test]
    async fn the_stdin_end_resolves_when_the_input_ends() {
        let rx = super::stdin_eof_from(std::io::Cursor::new(b"some bytes".to_vec()));
        tokio::time::timeout(std::time::Duration::from_secs(5), rx)
            .await
            .expect("an input that ends resolves")
            .expect("the thread sends");
    }

    #[test]
    fn ledger_cap_is_stripped_only_when_a_value_follows() {
        let argv = |v: &[&str]| v.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
        std::env::remove_var("FANTASTIC_LEDGER_CAP");
        let (rest, cap) = ledger_cap_from(argv(&["--ledger-cap", "5", "a", "b"])).unwrap();
        assert_eq!(rest, argv(&["a", "b"]));
        assert_eq!(cap, Some(Some(5)));
        // Mid-argv, not just leading.
        let (rest, cap) = ledger_cap_from(argv(&["a", "b", "--ledger-cap", "7"])).unwrap();
        assert_eq!(rest, argv(&["a", "b"]));
        assert_eq!(cap, Some(Some(7)));
        // A TRAILING bare flag keeps its place — nothing follows it.
        let (rest, cap) = ledger_cap_from(argv(&["a", "--ledger-cap"])).unwrap();
        assert_eq!(rest, argv(&["a", "--ledger-cap"]));
        assert_eq!(cap, None);
        // `inf` is unbounded.
        assert_eq!(
            ledger_cap_from(argv(&["--ledger-cap", "inf"])).unwrap().1,
            Some(None)
        );
        // a count is plain digits; anything else is refused.
        assert_eq!(
            ledger_cap_from(argv(&["--ledger-cap", "1000"])).unwrap().1,
            Some(Some(1000))
        );
        assert_eq!(
            ledger_cap_from(argv(&["--ledger-cap", " +1_000 "])).unwrap_err(),
            "--ledger-cap \" +1_000 \": invalid digit found in string"
        );
        assert_eq!(
            ledger_cap_from(argv(&["--ledger-cap", "abc"])).unwrap_err(),
            "--ledger-cap \"abc\": invalid digit found in string"
        );
    }
}
