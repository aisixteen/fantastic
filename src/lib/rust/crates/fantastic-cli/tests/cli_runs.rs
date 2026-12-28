//! Integration tests for the `fantastic` binary.
//!
//! Each test runs the binary in a fresh tempdir so the workdir lock
//! and on-disk state stay scoped.

use std::process::Command;

mod sys;

fn fantastic_bin() -> &'static str {
    env!("CARGO_BIN_EXE_fantastic_kernel")
}

/// Read the FIRST line from a piped child stream, bounded — a plain blocking
/// `read_line` has no deadline, so this hands the read to a throwaway thread
/// and waits on it with a timeout. `None` on timeout or EOF-with-no-line.
///
/// The reader thread keeps DRAINING the stream (discarding everything past
/// the first line) until the writer closes it, rather than dropping the
/// stream the moment it has its answer: dropping early closes the pipe's
/// read end while the child may still be alive, and a later `println!`/
/// `eprintln!` on the now-broken pipe PANICS the child (`std::io::stdio`
/// treats a failed print as fatal) — turning a test assertion into a crash
/// in the very process under test.
fn read_line_bounded<R: std::io::Read + Send + 'static>(
    stream: R,
    timeout: std::time::Duration,
) -> Option<String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        use std::io::{BufRead, BufReader};
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        let _ = reader.read_line(&mut line);
        let _ = tx.send(line);
        // Keep draining so the pipe never looks "closed" to the writer.
        let mut sink = String::new();
        while reader.read_line(&mut sink).unwrap_or(0) > 0 {
            sink.clear();
        }
    });
    rx.recv_timeout(timeout)
        .ok()
        .map(|s| s.trim_end().to_string())
}

#[test]
fn no_args_in_virgin_dir_exits_zero_silently() {
    // No web agent persisted → the daemon mode boots, finds nothing
    // worth keeping the process alive, and exits 0.
    let tmp = tempfile::TempDir::new().unwrap();
    let output = Command::new(fantastic_bin())
        .current_dir(tmp.path())
        .output()
        .expect("run fantastic");
    assert!(
        output.status.success(),
        "fantastic exited non-zero: stderr={}",
        String::from_utf8_lossy(&output.stderr),
    );
}

#[test]
fn reflect_returns_uniform_json() {
    let tmp = tempfile::TempDir::new().unwrap();
    let output = Command::new(fantastic_bin())
        .arg("reflect")
        .current_dir(tmp.path())
        .output()
        .expect("run fantastic reflect");
    assert!(
        output.status.success(),
        "fantastic reflect exited non-zero: stderr={}",
        String::from_utf8_lossy(&output.stderr),
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    // Uniform reflect: id + tree (default all). No primer keys.
    assert!(
        stdout.contains("\"id\""),
        "reflect missing id key: {stdout}"
    );
    assert!(stdout.contains("\"tree\""), "reflect missing tree key");
    // No top-level `transports` PRIMER key (transports docs moved into the readme).
    // Match the key form `"transports":` — the word also appears as a VALUE now
    // (the `readmes` doc index carries a topic keyed "transports"), which is fine.
    assert!(
        !stdout.contains("\"transports\":"),
        "transports should have moved to the readme: {stdout}"
    );
    assert!(
        !stdout.contains("\"available_bundles\""),
        "available_bundles is now the bundles flag: {stdout}"
    );
}

#[test]
fn reflect_bundles_all_lists_catalog() {
    let tmp = tempfile::TempDir::new().unwrap();
    let output = Command::new(fantastic_bin())
        .args(["reflect", "bundles=all"])
        .current_dir(tmp.path())
        .output()
        .expect("run fantastic reflect bundles=all");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("\"bundles\"") && stdout.contains("\"handler_module\""),
        "reflect bundles=all missing catalog: {stdout}"
    );
}

/// `reflect <id> <word>` with a word that is no `k=v`: refused on stderr naming the word,
/// exit 1, and nothing on stdout — never a reflect with the word dropped.
#[test]
fn reflect_refuses_an_argument_without_an_equals_sign() {
    let tmp = tempfile::TempDir::new().unwrap();
    let out = Command::new(fantastic_bin())
        .args(["reflect", "kernel_state", "tree=none", "no_equals"])
        .current_dir(tmp.path())
        .output()
        .expect("run fantastic reflect with a bare word");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(
        out.stdout.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let r: serde_json::Value = serde_json::from_slice(&out.stderr).expect("the refusal on stderr");
    assert_eq!(r["reason"], "bad_arg", "{r}");
    assert_eq!(r["arg"], "no_equals", "{r}");
    assert_eq!(
        r["error"],
        "reflect: no_equals must be written k=v (an argument without `=` is refused, never dropped)",
        "{r}"
    );
}

/// Wire the persistence provider: a `file_bridge` store rooted at the loader's
/// own `.fantastic`, which the root's `store_id` names. Persistence is
/// provider-routed — without a store, records stay in RAM (lost on a one-shot's
/// exit). The root record naming it is written first (a one-shot has no store to
/// persist it through yet); the store then persists ITSELF through itself, so it
/// survives to the next one-shot, after which other agents persist through it.
fn create_store(dir: &std::path::Path) {
    let root = dir.join(".fantastic/agent.yaml");
    if !root.exists() {
        std::fs::create_dir_all(dir.join(".fantastic")).unwrap();
        std::fs::write(
            &root,
            "{\"id\": \"kernel_state\", \"handler_module\": \"kernel_state.tools\", \"store_id\": \"store\"}",
        )
        .unwrap();
    }
    let out = Command::new(fantastic_bin())
        .args([
            "kernel_state",
            "create_agent",
            "parent_id=kernel",
            "handler_module=file_bridge.tools",
            r#"allow=["."]"#,
            "id=store",
            "root=.fantastic",
        ])
        .current_dir(dir)
        .output()
        .expect("create store");
    assert!(
        out.status.success(),
        "create store failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn one_shot_create_agent_persists_record() {
    let tmp = tempfile::TempDir::new().unwrap();
    // Wire the store first — it self-persists, so .fantastic/agents/store
    // survives this process and the NEXT one-shot loads it as the provider.
    create_store(tmp.path());
    assert!(
        tmp.path()
            .join(".fantastic/agents/store/agent.yaml")
            .exists(),
        "the store must persist itself through itself"
    );
    let output = Command::new(fantastic_bin())
        .args([
            "kernel_state",
            "create_agent",
            "parent_id=kernel",
            "handler_module=file_bridge.tools",
            r#"allow=["."]"#,
            "id=ff",
            "root=notes",
        ])
        .current_dir(tmp.path())
        .output()
        .expect("create_agent");
    assert!(
        output.status.success(),
        "create_agent exited non-zero: stderr={}",
        String::from_utf8_lossy(&output.stderr),
    );
    let path = tmp.path().join(".fantastic/agents/ff/agent.yaml");
    assert!(
        path.exists(),
        "agent.yaml not written (through the provider)"
    );
    let content = std::fs::read_to_string(&path).unwrap();
    assert!(content.contains("file_bridge.tools"));
    assert!(content.contains("notes"));
}

/// A one-shot `<id> <verb>` sends
/// `{type:boot}` to the root BEFORE dispatching the call, so a mutation the
/// call makes persists through the record writer that boot subscribes —
/// `one_shot_create_agent_persists_record` is the same proof; this pins the
/// item by its own name.
#[test]
fn one_shot_boots_the_root_before_the_call() {
    let tmp = tempfile::TempDir::new().unwrap();
    create_store(tmp.path());
    let out = Command::new(fantastic_bin())
        .args([
            "kernel_state",
            "create_agent",
            "parent_id=kernel",
            "handler_module=file_bridge.tools",
            r#"allow=["."]"#,
            "id=second",
            "root=notes",
        ])
        .current_dir(tmp.path())
        .output()
        .expect("create_agent");
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        tmp.path()
            .join(".fantastic/agents/second/agent.yaml")
            .exists(),
        "the root must boot (subscribe the record writer) BEFORE the call \
         dispatches, or this record never reaches disk"
    );
}

#[test]
fn one_shot_dispatch_returns_json_reply() {
    let tmp = tempfile::TempDir::new().unwrap();
    // Wire the provider, then create a file agent that persists through it.
    create_store(tmp.path());
    Command::new(fantastic_bin())
        .args([
            "kernel_state",
            "create_agent",
            "parent_id=kernel",
            "handler_module=file_bridge.tools",
            r#"allow=["."]"#,
            "id=ff",
            "root=notes",
        ])
        .current_dir(tmp.path())
        .output()
        .unwrap();
    // Now dispatch reflect on it (rehydrated from the persisted record).
    let output = Command::new(fantastic_bin())
        .args(["ff", "reflect"])
        .current_dir(tmp.path())
        .output()
        .expect("reflect on ff");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("\"id\""));
    assert!(stdout.contains("\"sentence\""));
    assert!(stdout.contains("\"verbs\""));
}

/// `help` / `-h` / `--help` as the FIRST word prints the kernel's docs, rendered from
/// its declarations, exits 0 and writes nothing. Later words are ignored.
#[test]
fn help_prints_the_kernels_docs() {
    for spelling in [
        vec!["help"],
        vec!["-h"],
        vec!["--help"],
        // Later words are IGNORED — argv[0] is checked before anything else.
        vec!["help", "foo"],
    ] {
        let tmp = tempfile::TempDir::new().unwrap();
        let out = Command::new(fantastic_bin())
            .args(&spelling)
            .current_dir(tmp.path())
            .output()
            .expect("run fantastic help");
        assert!(
            out.status.success(),
            "{spelling:?} exited non-zero: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            stdout.contains("create_agent"),
            "{spelling:?} did not print the kernel's verbs: {stdout}"
        );
        assert!(
            !tmp.path().join(".fantastic").exists(),
            "{spelling:?} takes no lock, so it writes nothing"
        );
    }
}

/// No readme or `docs/` is ever written into `.fantastic` — not with the cold
/// root record, not through a wired store on a later root persist. The manual
/// is served from the compiled bundle.
#[test]
fn no_readme_or_docs_land_in_dot_fantastic() {
    let tmp = tempfile::TempDir::new().unwrap();
    let fdir = tmp.path().join(".fantastic");
    let run = |args: &[&str]| {
        let out = Command::new(fantastic_bin())
            .args(args)
            .current_dir(tmp.path())
            .output()
            .expect("run fantastic");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run(&["kernel", "list_agents"]);
    assert!(fdir.join("agent.yaml").exists());
    // A wired store and a root record write — the old warm-seed path.
    run(&[
        "kernel_state",
        "create_agent",
        "parent_id=kernel",
        "handler_module=file_bridge.tools",
        r#"allow=["."]"#,
        "id=store",
        "root=.fantastic",
    ]);
    run(&[
        "kernel",
        "update_agent",
        "id=kernel_state",
        "description=warm",
    ]);
    assert!(!fdir.join("readme.md").exists(), "no root readme copy");
    assert!(!fdir.join("docs").exists(), "no docs/ copy");
    assert!(
        !fdir.join("agents/store/readme.md").exists(),
        "no per-agent readme copy"
    );
}

/// Exactly one remaining word that is not `help`/`reflect`/`init`
/// prints the four-line usage on stderr and exits 2 (never daemon mode
/// with a silent exit 0).
#[test]
fn single_positional_prints_usage_and_exits_2() {
    let tmp = tempfile::TempDir::new().unwrap();
    let out = Command::new(fantastic_bin())
        .arg("wat")
        .current_dir(tmp.path())
        .output()
        .expect("run fantastic wat");
    assert_eq!(out.status.code(), Some(2), "a bad arg exits 2");
    assert!(out.stdout.is_empty(), "the usage goes to STDERR");
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "usage: fantastic <id> <verb> [k=v ...]\n\
         \u{20}      fantastic reflect [<id>]\n\
         \u{20}      fantastic                              (interactive REPL when stdin is a tty;\n\
         \u{20}                                              daemon if the root says daemon: true)\n",
    );
    assert!(
        !tmp.path().join(".fantastic").exists(),
        "a lockless usage error writes nothing"
    );
}

/// `boot <word>` is a one-shot to an agent called `boot`, not a mode.
#[test]
fn boot_word_is_an_agent_id() {
    let tmp = tempfile::TempDir::new().unwrap();
    let out = Command::new(fantastic_bin())
        .args(["boot", "reflect"])
        .current_dir(tmp.path())
        .output()
        .expect("run fantastic boot reflect");
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        // The `!r` spelling — single quotes, so no JSON escaping at all.
        stdout.contains("no agent 'boot'"),
        "`boot reflect` must dispatch to agent `boot`: {stdout}"
    );
}

/// Stdout JSON is indented by 2 and ASCII-only: a non-ASCII character leaves as
/// a `\uXXXX` escape.
#[test]
fn one_shot_json_escapes_non_ascii() {
    let tmp = tempfile::TempDir::new().unwrap();
    let out = Command::new(fantastic_bin())
        // The id is echoed back inside the unknown-agent refusal.
        .args(["caf\u{2014}\u{e9}", "reflect"])
        .current_dir(tmp.path())
        .output()
        .expect("run fantastic on a non-ascii id");
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("caf\\u2014\\u00e9"),
        "ensure_ascii must escape both code points: {stdout}"
    );
    // Only the JSON REPLY is ensure_ascii-checked — the trailing
    // kernel-shutdown status line ("no store wired…") is plain human text,
    // exactly as a bare print leaves it, raw em dash included.
    let json_only: String = stdout
        .lines()
        .take_while(|l| !l.starts_with("  ["))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !json_only.contains('\u{2014}'),
        "no raw non-ascii may reach the JSON reply: {json_only}"
    );
}

/// Stdout carries the reply JSON and NOTHING else. The old
/// `tracing_subscriber` wrote ANSI WARN lines there (a `boot ... errored`
/// warning, a corrupt `agent.yaml` skip), so a caller piping into `jq` broke.
#[test]
fn one_shot_stdout_is_only_the_reply_json() {
    let tmp = tempfile::TempDir::new().unwrap();
    // A record the bundle registry cannot resolve AND a corrupt sibling: both
    // are warnings that must stay off stdout.
    std::fs::create_dir_all(tmp.path().join(".fantastic/agents/broken")).unwrap();
    std::fs::write(
        tmp.path().join(".fantastic/agents/broken/agent.yaml"),
        "{ not json",
    )
    .unwrap();
    let out = Command::new(fantastic_bin())
        .args([
            "kernel_state",
            "create_agent",
            "parent_id=kernel",
            "handler_module=nope.tools",
            "id=np",
        ])
        .current_dir(tmp.path())
        .output()
        .expect("run fantastic create_agent");
    let stdout = String::from_utf8_lossy(&out.stdout);
    // The JSON reply OPENS stdout — the kernel-shutdown status line
    // ("no store wired…", a bare print) trails it when (as
    // here) no store was ever wired. Parse only the leading JSON value; the
    // stream deserializer stops there without touching what follows.
    let mut de = serde_json::Deserializer::from_str(&stdout).into_iter::<serde_json::Value>();
    de.next()
        .expect("a json value")
        .unwrap_or_else(|e| panic!("stdout must OPEN with one json document ({e}): {stdout}"));
    assert!(
        !stdout.contains("WARN"),
        "no tracing line may reach stdout: {stdout}"
    );
}

/// No `tracing` formatting reaches stderr either: the subscriber is
/// gone, so nothing prints the `<timestamp>  WARN <target>:` shape.
#[test]
fn daemon_stderr_has_no_tracing_prefix() {
    let tmp = tempfile::TempDir::new().unwrap();
    std::fs::create_dir_all(tmp.path().join(".fantastic/agents/broken")).unwrap();
    std::fs::write(
        tmp.path().join(".fantastic/agents/broken/agent.yaml"),
        "{ not json",
    )
    .unwrap();
    let out = Command::new(fantastic_bin())
        .current_dir(tmp.path())
        .output()
        .expect("run fantastic (daemon, nothing to serve)");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("WARN"), "tracing WARN on stderr: {stderr}");
    assert!(
        !stderr.contains("ERROR"),
        "tracing ERROR on stderr: {stderr}"
    );
    assert!(
        stderr.contains("agents/broken/agent.yaml"),
        "the record that cannot be read is named: {stderr}"
    );
}

/// "nothing to serve" (no web agent, no tty) is decided BEFORE the
/// lock and before any boot, so the lock is never taken. Proof: no `lock.yaml` is ever created, and stdout
/// never gets a `[kernel] up` (nothing was ever booted to announce).
#[test]
fn no_web_daemon_boots_nothing() {
    let tmp = tempfile::TempDir::new().unwrap();
    let out = Command::new(fantastic_bin())
        .current_dir(tmp.path())
        .output()
        .expect("run fantastic (daemon, nothing to serve)");
    assert!(out.status.success());
    assert!(
        out.stdout.is_empty(),
        "no [kernel] up — nothing was ever booted: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert!(
        !tmp.path().join(".fantastic/lock.yaml").exists(),
        "no lock is ever taken when there is nothing to serve"
    );
}

/// The daemon's lifecycle lines, byte for byte: `[kernel] up` on
/// stdout once booted; a leading blank line + the signal's name + `—
/// shutting down...` on stderr the moment SIGTERM lands; `tearing down
/// agents...` / `down` bracketing the graceful `Kernel::shutdown()` walk.
#[test]
fn daemon_output_lines_are_exact() {
    let tmp = tempfile::TempDir::new().unwrap();
    // An ephemeral port up front — the web bundle treats `0` as falsy (no
    // port at all), so a real, currently-free port is needed.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    // A root record too — a VIRGIN dir (no `.fantastic/agent.yaml`) reseeds
    // fresh and hydrates NO children on that boot
    // (`bootstrap.rs`'s `boot_disk`), so a bare `agents/web/agent.yaml` with
    // no root record alongside it is invisible on the very first boot.
    // …and the root names its MEMORY STORE, or it does not start.
    std::fs::create_dir_all(tmp.path().join(".fantastic")).unwrap();
    std::fs::write(
        tmp.path().join(".fantastic/agent.yaml"),
        "{\"id\": \"kernel_state\", \"handler_module\": \"kernel_state.tools\", \
         \"memory_store_id\": \"memory\", \"daemon\": true}",
    )
    .unwrap();
    std::fs::create_dir_all(tmp.path().join(".fantastic/agents/memory")).unwrap();
    std::fs::write(
        tmp.path().join(".fantastic/agents/memory/agent.yaml"),
        "{\"id\": \"memory\", \"handler_module\": \"ram_store.tools\", \
         \"parent_id\": \"kernel_state\", \"operator\": true}",
    )
    .unwrap();
    std::fs::create_dir_all(tmp.path().join(".fantastic/agents/web")).unwrap();
    std::fs::write(
        tmp.path().join(".fantastic/agents/web/agent.yaml"),
        format!(
            "{{\"id\": \"web\", \"handler_module\": \"web.tools\", \
             \"parent_id\": \"kernel_state\", \"port\": {port}}}"
        ),
    )
    .unwrap();

    let mut child = sys::stoppable(&mut Command::new(fantastic_bin()))
        .current_dir(tmp.path())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn the daemon");

    let stdout = child.stdout.take().expect("piped stdout");
    let up_line = read_line_bounded(stdout, std::time::Duration::from_secs(10))
        .expect("the daemon must print [kernel] up within 10s");
    assert_eq!(up_line, "[kernel] up");

    // SIGTERM — one of the three signals the daemon installs a handler for
    // (Ctrl-Break on Windows).
    sys::stop(&child);

    let out = child
        .wait_with_output()
        .expect("the daemon exits after the stop");
    assert!(
        out.status.success(),
        "a clean stop exits 0: status={:?} stderr={}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains(&format!(
            "\n[kernel] {} — shutting down...\n",
            sys::STOP_NAME
        )),
        "stderr={stderr}"
    );
    assert!(
        stderr.contains("[kernel] tearing down agents...\n"),
        "stderr={stderr}"
    );
    assert!(stderr.contains("[kernel] down\n"), "stderr={stderr}");
    // Order: shutting-down, THEN tearing-down, THEN down.
    let shutting = stderr.find("shutting down...").expect("present");
    let tearing = stderr.find("tearing down agents").expect("present");
    let down = stderr.rfind("[kernel] down").expect("present");
    assert!(shutting < tearing && tearing < down, "stderr={stderr}");
}

/// `.env` is autoloaded as the first step of every mode and the count
/// is announced on stderr. An entry already in the environment always wins.
#[test]
fn dotenv_is_loaded_and_announced() {
    let tmp = tempfile::TempDir::new().unwrap();
    std::fs::write(
        tmp.path().join(".env"),
        "# a comment\n\nexport FANTASTIC_TEST_A=\"one two\"\nFANTASTIC_TEST_B = 'three'\nFANTASTIC_TEST_C=from_file\nnokey\n",
    )
    .unwrap();
    let out = Command::new(fantastic_bin())
        .arg("reflect")
        .arg("tree=none")
        .current_dir(tmp.path())
        // The shell beats the file: C is already set, so only A and B land.
        .env("FANTASTIC_TEST_C", "from_shell")
        .env_remove("FANTASTIC_TEST_A")
        .env_remove("FANTASTIC_TEST_B")
        .output()
        .expect("run fantastic reflect with a .env");
    assert!(out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("[kernel] loaded 2 var(s) from .env"),
        "the count is announced on stderr: {stderr}"
    );
    // No .env at all → silence.
    let tmp2 = tempfile::TempDir::new().unwrap();
    let out2 = Command::new(fantastic_bin())
        .arg("reflect")
        .current_dir(tmp2.path())
        .output()
        .unwrap();
    assert!(
        !String::from_utf8_lossy(&out2.stderr).contains("from .env"),
        "a missing .env is a silent no-op"
    );
}

/// `--ledger-cap <v>` is stripped from argv wherever it sits (and only
/// when a value follows), falls back to `FANTASTIC_LEDGER_CAP`, and a value
/// that is not an integer kills the process with the ValueError text.
#[test]
fn ledger_cap_flag_is_stripped_and_applied() {
    // Stripped mid-argv: the call still resolves to `kernel_state reflect`.
    let tmp = tempfile::TempDir::new().unwrap();
    let out = Command::new(fantastic_bin())
        .args(["--ledger-cap", "5", "kernel_state", "reflect", "tree=none"])
        .current_dir(tmp.path())
        .output()
        .expect("run fantastic with --ledger-cap");
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("\"id\""),
        "the flag must not become the target id"
    );
    // `inf` is unbounded, not an int parse.
    let tmp = tempfile::TempDir::new().unwrap();
    let out = Command::new(fantastic_bin())
        .args([
            "--ledger-cap",
            "inf",
            "kernel_state",
            "reflect",
            "tree=none",
        ])
        .current_dir(tmp.path())
        .output()
        .unwrap();
    assert!(out.status.success());
    // A TRAILING bare flag keeps its place in argv — here it is the lone
    // positional, so the usage fires.
    let tmp = tempfile::TempDir::new().unwrap();
    let out = Command::new(fantastic_bin())
        .arg("--ledger-cap")
        .current_dir(tmp.path())
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(2),
        "a bare trailing flag stays argv"
    );
    // The environment fallback, with a value `int()` rejects.
    let tmp = tempfile::TempDir::new().unwrap();
    let out = Command::new(fantastic_bin())
        .arg("reflect")
        .current_dir(tmp.path())
        .env("FANTASTIC_LEDGER_CAP", "abc")
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(1),
        "a cap that is not a count is refused"
    );
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .contains("--ledger-cap \"abc\": invalid digit found in string"),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A one-shot refuses a LIVE lock with the `[call] …` line on
/// stderr, prints nothing on stdout and exits 1. `reflect` is unaffected: it
/// never takes the lock. LIVE = the flock is held: this test process takes the
/// daemon's own lock.
#[test]
fn one_shot_refuses_a_live_lock_with_the_call_line() {
    let tmp = tempfile::TempDir::new().unwrap();
    fantastic_kernel::lock::acquire(&tmp.path().join(".fantastic")).expect("hold the workdir lock");
    let pid = std::process::id();
    let out = Command::new(fantastic_bin())
        .args(["kernel_state", "reflect"])
        .current_dir(tmp.path())
        .output()
        .expect("run a one-shot against a live lock");
    assert_eq!(out.status.code(), Some(1), "a live lock exits 1");
    assert!(out.stdout.is_empty(), "stdout stays empty");
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        format!(
            "[call] another fantastic owns this dir (pid={pid}). \
             Stop it, or forward your call over the WS bridge \
             (see ws_bridge bundle).\n"
        ),
    );
    // Read-only `reflect` takes no lock, so it still answers.
    let ok = Command::new(fantastic_bin())
        .args(["reflect", "tree=none"])
        .current_dir(tmp.path())
        .output()
        .unwrap();
    assert!(ok.status.success(), "reflect is lock-free");
    fantastic_kernel::lock::release(&tmp.path().join(".fantastic")).unwrap();
}

/// A one-shot probes the OS lock, not the pid: a lock file
/// naming a LIVE pid that holds no flock (a dead holder's file, its pid reused)
/// is stale and taken over — `call` and `init` both run, and release it.
#[test]
fn one_shots_take_over_a_lock_whose_pid_holds_no_flock() {
    let tmp = tempfile::TempDir::new().unwrap();
    std::fs::create_dir_all(tmp.path().join(".fantastic")).unwrap();
    let mut alive = sys::sleeper();
    let pid = alive.id();
    let stale = || {
        std::fs::write(
            tmp.path().join(".fantastic/lock.yaml"),
            format!("pid: {pid}\n"),
        )
        .unwrap();
    };
    stale();
    let out = Command::new(fantastic_bin())
        .args(["kernel", "reflect", "tree=ids"])
        .current_dir(tmp.path())
        .output()
        .expect("run a one-shot over a stale lock");
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("\"tree\""));
    assert!(
        !tmp.path().join(".fantastic/lock.yaml").exists(),
        "released"
    );
    stale();
    std::fs::write(
        tmp.path().join(".fantastic").join("fantastic.yaml"),
        "agents: []\n",
    )
    .unwrap();
    let out = Command::new(fantastic_bin())
        .args(["init", "static_loader", "./fantastic.yaml"])
        .current_dir(tmp.path())
        .output()
        .expect("run init over a stale lock");
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        !tmp.path().join(".fantastic/lock.yaml").exists(),
        "released"
    );
    let _ = alive.kill();
    let _ = alive.wait();
}

/// A virgin dir's root IS the `kernel_state` loader, and the daemon
/// boots it FIRST — the boot that rehydrates the ledger, starts the pump and
/// subscribes the record writer. The proof a one-shot can see is that a record
/// created by the SAME invocation is on disk when the process exits: nothing
/// persists without that boot.
#[test]
fn the_root_is_the_kernel_state_loader_and_boots_before_the_roster() {
    let tmp = tempfile::TempDir::new().unwrap();
    let out = Command::new(fantastic_bin())
        .arg("reflect")
        .current_dir(tmp.path())
        .output()
        .expect("reflect");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("\"id\": \"kernel_state\""),
        "the root id is kernel_state: {stdout}"
    );
    assert!(
        stdout.contains("\"handler_module\": \"kernel_state.tools\""),
        "the root carries the loader's handler_module: {stdout}"
    );
    // Its frame is the LOADER's contribution, merged on the root only.
    assert!(stdout.contains("\"persistence\""), "{stdout}");
    assert!(stdout.contains("\"guid\""), "{stdout}");

    // The store persists itself in the SAME one-shot that creates it — only the
    // root's boot (and the synchronous drain after the call) makes that true.
    create_store(tmp.path());
    assert!(tmp
        .path()
        .join(".fantastic/agents/store/agent.yaml")
        .exists());
}

/// `init <loader_bundle> <manifest>` creates a loader agent under the
/// root and boots it.
#[test]
fn init_creates_the_loader_under_the_root() {
    let tmp = tempfile::TempDir::new().unwrap();
    // An empty document boots an empty roster (`static_loader`'s own rule) —
    // this test is about `init`'s own routing, not the loader's YAML. The
    // manifest is read under the state folder.
    std::fs::create_dir_all(tmp.path().join(".fantastic")).unwrap();
    std::fs::write(tmp.path().join(".fantastic").join("fantastic.yaml"), "").unwrap();
    let out = Command::new(fantastic_bin())
        .args(["init", "static_loader", "./fantastic.yaml"])
        .current_dir(tmp.path())
        .output()
        .expect("run fantastic init");
    assert!(
        out.status.success(),
        "init failed: stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("\"id\": \"static_loader\""),
        "the loader's id is the bundle name: {stdout}"
    );
    assert!(
        stdout.contains("\"handler_module\": \"static_loader.tools\""),
        "{stdout}"
    );
    assert!(
        stdout.contains("\"manifest\": \"./fantastic.yaml\""),
        "the manifest path rides the record verbatim: {stdout}"
    );
}

/// Fewer than 2 args after `init` is the two-line usage, exit 2.
#[test]
fn init_with_one_arg_prints_usage_exit_2() {
    let tmp = tempfile::TempDir::new().unwrap();
    let out = Command::new(fantastic_bin())
        .args(["init", "static_loader"])
        .current_dir(tmp.path())
        .output()
        .expect("run fantastic init with one arg");
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty(), "stdout stays empty");
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "usage: fantastic init <loader_bundle> <manifest>\n   \
         e.g. fantastic init static_loader ./fantastic.yaml\n"
    );
    // a lockless usage error writes nothing
    assert!(!tmp.path().join(".fantastic").exists());
}

/// A root record that is there but does not parse is never written over: the
/// boot refuses.
#[test]
fn an_unreadable_root_record_is_never_written_over() {
    let tmp = tempfile::TempDir::new().unwrap();
    let d = tmp.path().join(".fantastic");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("agent.yaml"), "id: [unclosed\n").unwrap();
    let out = Command::new(fantastic_bin())
        .args(["kernel", "list_agents"])
        .current_dir(tmp.path())
        .output()
        .expect("run fantastic");
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("unreadable"));
    assert_eq!(
        std::fs::read_to_string(d.join("agent.yaml")).unwrap(),
        "id: [unclosed\n"
    );
}

/// `init` against a LIVE lock prints the `[init] …` line on
/// stderr, nothing on stdout, and exits 1.
#[test]
fn init_refuses_a_live_lock_with_the_init_line() {
    let tmp = tempfile::TempDir::new().unwrap();
    fantastic_kernel::lock::acquire(&tmp.path().join(".fantastic")).expect("hold the workdir lock");
    let pid = std::process::id();
    let out = Command::new(fantastic_bin())
        .args(["init", "static_loader", "./fantastic.yaml"])
        .current_dir(tmp.path())
        .output()
        .expect("run init against a live lock");
    assert_eq!(out.status.code(), Some(1), "a live lock exits 1");
    assert!(out.stdout.is_empty(), "stdout stays empty");
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        format!("[init] another fantastic owns this dir (pid={pid}). Stop it first.\n"),
    );
    fantastic_kernel::lock::release(&tmp.path().join(".fantastic")).unwrap();
}

/// A CLI kv argument that coerces to a non-finite float or an int wider
/// than 64 bits must round-trip to the reply, not take the process down.
///
/// `fantastic_kernel kernel create_agent … inf=inf nan=nan big2=<30 digits>`
/// exited 101 with `panicked … invalid number`, and printed nothing where
/// the record should print. Two
/// causes, both from the arbitrary-precision number: `json!` and
/// `serde_json::to_value` re-parse the stored text (`crate::jsonsafe`), and
/// `py_json_dumps` read it through `as_f64().unwrap_or(0.0)`.
#[test]
fn a_non_finite_kv_argument_round_trips_instead_of_panicking() {
    let tmp = tempfile::TempDir::new().unwrap();
    let out = Command::new(fantastic_bin())
        .args([
            "kernel",
            "create_agent",
            "parent_id=kernel",
            "handler_module=kernel_state.tools",
            "id=coerced",
            "big2=123456789012345678901234567890",
            "inf=inf",
            "nan=nan",
            "neg_inf=-Infinity",
        ])
        .current_dir(tmp.path())
        .output()
        .expect("run fantastic kernel create_agent");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "exit {:?}; stderr={stderr}",
        out.status.code()
    );
    assert!(!stderr.contains("panicked"), "{stderr}");
    // a field the record does not type is the text as written: the wide integer's
    // exact digits and the non-finite words come back unchanged.
    for want in [
        "\"big2\": \"123456789012345678901234567890\"",
        "\"inf\": \"inf\"",
        "\"nan\": \"nan\"",
        "\"neg_inf\": \"-Infinity\"",
        "\"id\": \"coerced\"",
    ] {
        assert!(stdout.contains(want), "missing {want} in:\n{stdout}");
    }
}

/// Run a one-shot and assert it succeeded — the boilerplate every durability
/// test below repeats.
fn run_cli(dir: &std::path::Path, args: &[&str]) -> std::process::Output {
    let out = Command::new(fantastic_bin())
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap_or_else(|e| panic!("run {args:?}: {e}"));
    assert!(
        out.status.success(),
        "{args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

/// Talk to a RUNNING daemon over its REST surface with a raw socket — the CLI
/// carries no HTTP client in its dev-deps, and the wire form is the point.
/// `x-fantastic-execution-id` names the execution, so the ledger row this call
/// settles is identifiable on disk by a string only this test knows.
/// A WATCHER of one leg over the daemon's ws face — a minimal blocking RFC 6455
/// client (masked text frames out, unmasked frames in, pings answered): the REST
/// leg tells each call's `settle` on its own stream (#795).
struct LegWatch {
    sock: std::net::TcpStream,
    buf: Vec<u8>,
}

impl LegWatch {
    /// Connect, watch `leg`, and return once the watch is LIVE: the connection's
    /// frames take effect in order, so an `emit` to the leg sent after the `watch`
    /// comes back on it only once the watch is in place (no sleep).
    fn open(port: u16, leg: &str) -> Self {
        use std::io::{Read, Write};
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut sock = loop {
            match std::net::TcpStream::connect(("127.0.0.1", port)) {
                Ok(s) => break s,
                Err(e) => {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "no listener on {port}: {e}"
                    );
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            }
        };
        sock.set_read_timeout(Some(std::time::Duration::from_secs(30)))
            .unwrap();
        sock.write_all(
            format!(
                "GET /web/ws HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\n\
                 Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
                 Sec-WebSocket-Version: 13\r\n\r\n"
            )
            .as_bytes(),
        )
        .unwrap();
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            sock.read_exact(&mut byte).expect("the upgrade answer");
            head.push(byte[0]);
        }
        assert!(
            String::from_utf8_lossy(&head).starts_with("HTTP/1.1 101"),
            "{}",
            String::from_utf8_lossy(&head)
        );
        let mut w = Self {
            sock,
            buf: Vec::new(),
        };
        w.send(&serde_json::json!({"type": "watch", "src": leg}));
        w.send(
            &serde_json::json!({"type": "emit", "target": leg, "payload": {"type": "watch_ready"}}),
        );
        w.until(|f| f["type"] == "event" && f["payload"]["type"] == "watch_ready");
        w
    }

    fn send(&mut self, v: &serde_json::Value) {
        use std::io::Write;
        let body = v.to_string().into_bytes();
        let mut f = vec![0x81u8];
        match body.len() {
            n if n < 126 => f.push(0x80 | n as u8),
            n => {
                f.push(0x80 | 126);
                f.extend_from_slice(&(n as u16).to_be_bytes());
            }
        }
        let mask = [7u8, 1, 9, 3];
        f.extend_from_slice(&mask);
        f.extend(body.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
        self.sock.write_all(&f).unwrap();
    }

    fn read(&mut self, n: usize) -> Vec<u8> {
        use std::io::Read;
        while self.buf.len() < n {
            let mut chunk = [0u8; 4096];
            let got = self
                .sock
                .read(&mut chunk)
                .expect("a frame in time (hang guard)");
            assert!(got > 0, "the ws face closed");
            self.buf.extend_from_slice(&chunk[..got]);
        }
        self.buf.drain(..n).collect()
    }

    /// Text frames until one matches `want`.
    fn until(&mut self, want: impl Fn(&serde_json::Value) -> bool) -> serde_json::Value {
        loop {
            let h = self.read(2);
            let mut n = usize::from(h[1] & 0x7F);
            if n == 126 {
                let l = self.read(2);
                n = usize::from(u16::from_be_bytes([l[0], l[1]]));
            } else if n == 127 {
                let l = self.read(8);
                n = usize::try_from(u64::from_be_bytes(l.try_into().unwrap())).unwrap();
            }
            let body = self.read(n);
            match h[0] & 0x0F {
                0x1 => {
                    let f: serde_json::Value = serde_json::from_slice(&body).expect("json");
                    if want(&f) {
                        return f;
                    }
                }
                0x9 => {
                    use std::io::Write;
                    let mut pong = vec![0x8Au8, 0x80 | body.len() as u8, 0, 0, 0, 0];
                    pong.extend_from_slice(&body);
                    self.sock.write_all(&pong).unwrap();
                }
                0x8 => panic!("the ws face closed"),
                _ => {}
            }
        }
    }

    /// The settle of the call `pid` on the watched leg: `{type, re, status, data}`.
    fn settle(&mut self, pid: &serde_json::Value) -> serde_json::Value {
        let pid = pid.clone();
        self.until(|f| {
            f["type"] == "event" && f["payload"]["type"] == "settle" && f["payload"]["re"] == pid
        })["payload"]
            .clone()
    }
}

fn post_rest(port: u16, path: &str, execution_id: &str, body: &str) -> String {
    use std::io::{Read, Write};
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let mut sock = loop {
        match std::net::TcpStream::connect(("127.0.0.1", port)) {
            Ok(s) => break s,
            Err(e) => {
                assert!(
                    std::time::Instant::now() < deadline,
                    "no listener on {port}: {e}"
                );
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }
    };
    sock.set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .unwrap();
    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nconnection: close\r\n\
         content-type: application/json\r\nx-fantastic-execution-id: {execution_id}\r\n\
         content-length: {}\r\n\r\n{body}",
        body.len()
    );
    sock.write_all(req.as_bytes()).unwrap();
    let mut out = String::new();
    let _ = sock.read_to_string(&mut out);
    out
}

/// Name the root's MEMORY STORE: a `ram_store` under the root (operator on), and
/// `memory_store_id` on the root. A root without one does not start — the
/// kernel keeps no conversation and no tape; its execution rows live in that
/// store. Needs [`create_store`] first so the records persist.
/// The root says this tree runs as a daemon (`daemon: true`).
fn mark_daemon(dir: &std::path::Path) {
    let out = run_cli(
        dir,
        &[
            "kernel_state",
            "update_agent",
            "id=kernel_state",
            "daemon=true",
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A web agent alone does not make a daemon: without `daemon: true` on the root the
/// run boots nothing, takes no lock and exits 0 (#920: no agent is found by its bundle).
#[test]
fn a_web_agent_without_the_daemon_flag_exits() {
    let tmp = tempfile::TempDir::new().unwrap();
    create_store(tmp.path());
    name_memory_store(tmp.path());
    run_cli(
        tmp.path(),
        &[
            "kernel_state",
            "create_agent",
            "parent_id=kernel",
            "handler_module=web.tools",
            "id=web",
            "port=0",
        ],
    );
    let out = Command::new(fantastic_bin())
        .current_dir(tmp.path())
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run fantastic");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        out.stdout.is_empty(),
        "nothing booted: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert!(
        !tmp.path().join(".fantastic/lock.yaml").exists(),
        "no lock taken"
    );
}

fn name_memory_store(dir: &std::path::Path) {
    let out = run_cli(
        dir,
        &[
            "kernel_state",
            "create_agent",
            "parent_id=kernel",
            "handler_module=ram_store.tools",
            "id=memory",
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out = run_cli(
        dir,
        &[
            "kernel_state",
            "update_agent",
            "id=kernel_state",
            "memory_store_id=memory",
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The product path: a one-shot in a tree with a store named. A one-shot is an
/// UNSTARTED kernel: it answers and exits, fast.
#[test]
fn a_one_shot_with_a_store_named_is_fast_and_clean() {
    let tmp = tempfile::TempDir::new().unwrap();
    create_store(tmp.path());
    name_memory_store(tmp.path());
    let t0 = std::time::Instant::now();
    let out = run_cli(tmp.path(), &["kernel", "ps"]);
    let wall = t0.elapsed();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        wall < std::time::Duration::from_secs(5),
        "one-shot took {wall:?}"
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("\"tasks\""), "{stdout}");
    assert!(
        !tmp.path().join(".fantastic/messages.yaml").exists()
            && !tmp.path().join(".fantastic/ledger.json").exists(),
        "the kernel keeps no tape"
    );
}

/// A root with no `memory_store_id` does not start: the daemon fails loud,
/// exits non-zero, names the missing precondition, and releases its lock.
#[test]
fn a_daemon_without_a_memory_store_does_not_start() {
    let tmp = tempfile::TempDir::new().unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    create_store(tmp.path());
    let port_kv = format!("port={port}");
    run_cli(
        tmp.path(),
        &[
            "kernel_state",
            "create_agent",
            "parent_id=kernel",
            "handler_module=web.tools",
            "id=web",
            &port_kv,
        ],
    );
    mark_daemon(tmp.path());
    let out = Command::new(fantastic_bin())
        .current_dir(tmp.path())
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run the daemon");
    assert!(!out.status.success(), "a root with no store must not start");
    assert_eq!(out.status.code(), Some(1), "a root with no store exits 1");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("memory_store_id"), "{stderr}");
    // `[kernel] <error>` for every RuntimeError.
    let line = stderr
        .lines()
        .find(|l| l.contains("memory_store_id"))
        .expect("the fatal line");
    assert!(line.starts_with("[kernel] "), "{line}");
    assert!(
        !String::from_utf8_lossy(&out.stdout).contains("[kernel] up"),
        "it never came up"
    );
    assert!(
        !tmp.path().join(".fantastic/lock.yaml").exists(),
        "the lock must be released"
    );
}

/// A DAEMON with its memory store named stops cleanly at SIGTERM: a live REST
/// call settles, the signal exits 0, and `lock.yaml` is gone — the graceful stop
/// (whose final flush lands the last execution rows in the store) finishes
/// inside the stop window. What lands in the store is pinned in-process by
/// `fantastic-ram-store/tests/kernel_store.rs`: a RAM store is gone with the
/// process, so nothing is on disk to read back here.
#[test]
fn a_daemon_with_a_store_stops_cleanly_and_releases_its_lock() {
    let tmp = tempfile::TempDir::new().unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    create_store(tmp.path());
    name_memory_store(tmp.path());
    let port_kv = format!("port={port}");
    run_cli(
        tmp.path(),
        &[
            "kernel_state",
            "create_agent",
            "parent_id=kernel",
            "handler_module=web.tools",
            "id=web",
            // the host pulls its legs' routes: its own tree, by position
            &port_kv,
            // and caps its legs (rule 6): it holds the line its leg holds
            "can={\"kernel_state\": {\"call\": [\"*\"]}}",
        ],
    );
    mark_daemon(tmp.path());
    // The relay dispatches into the kernel AS ITSELF: its own `can` says where
    // into the kernel it may land.
    run_cli(
        tmp.path(),
        &[
            "kernel_state",
            "create_agent",
            "parent_id=web",
            "handler_module=web_rest.tools",
            "id=rest",
            "can={\"kernel_state\": {\"call\": [\"*\"]}}",
        ],
    );
    // the ws face a client follows the REST leg's settles on (#795)
    run_cli(
        tmp.path(),
        &[
            "kernel_state",
            "create_agent",
            "parent_id=web",
            "handler_module=web_ws.tools",
            "id=ws",
            "can={\"rest\": {\"call\": [\"*\"]}}",
        ],
    );

    let mut child = sys::stoppable(&mut Command::new(fantastic_bin()))
        .current_dir(tmp.path())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn the daemon");
    let stdout = child.stdout.take().expect("piped stdout");
    let up = read_line_bounded(stdout, std::time::Duration::from_secs(10))
        .expect("the daemon must print [kernel] up within 10s");
    assert_eq!(up, "[kernel] up");

    // the leg's settles, watched BEFORE the POST (its ws face, watching `rest`)
    let mut watcher = LegWatch::open(port, "rest");
    let execution_id = "probe_last_exec";
    let reply = post_rest(
        port,
        "/rest/kernel_state",
        execution_id,
        "{\"type\":\"reflect\",\"tree\":\"ids\"}",
    );
    // THE POST ANSWERS ITS ACK (#795); the call's result is its settle, told on the
    // REST leg's own stream — read over the ws face, watching the leg
    assert!(
        reply.contains("\"status\":\"accepted\""),
        "the live REST call must be accepted: {reply}"
    );
    let ack: serde_json::Value =
        serde_json::from_str(reply.split("\r\n\r\n").nth(1).unwrap_or("")).expect("a JSON ack");
    let settle = watcher.settle(&ack["pid"]);
    assert_eq!(
        settle["status"], "completed",
        "the live REST call must settle: {settle}"
    );
    assert!(settle["data"]["tree"].is_array(), "{settle}");

    sys::stop(&child);
    let out = child
        .wait_with_output()
        .expect("the daemon exits after the stop");
    assert!(
        out.status.success(),
        "a clean stop exits 0: status={:?} stderr={}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        !tmp.path().join(".fantastic/lock.yaml").exists(),
        "the lock must be released"
    );
}

/// Run one one-shot call in `dir` and parse its stdout — the reply JSON, alone.
fn one_shot_json(dir: &std::path::Path, args: &[&str]) -> serde_json::Value {
    let out = Command::new(fantastic_bin())
        .args(args)
        .current_dir(dir)
        .output()
        .expect("one-shot");
    let stdout = String::from_utf8_lossy(&out.stdout);
    serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("not json ({e}): {stdout}"))
}

/// Lib request #3:
/// a set-up page reads what a KIND's record takes before any agent of it exists —
/// every field with required/type/enum/default/hint — a key included, as a
/// `credentials` field (a store ref), never an environment variable — from the
/// REAL catalog of this binary.
#[test]
fn the_catalog_carries_each_backend_kinds_record_schema() {
    let tmp = tempfile::TempDir::new().unwrap();
    let r = one_shot_json(
        tmp.path(),
        &["kernel", "reflect", "bundles=all", "tree=none"],
    );
    let by: std::collections::HashMap<&str, &serde_json::Value> = r["bundles"]
        .as_array()
        .expect("bundles")
        .iter()
        .map(|b| (b["name"].as_str().unwrap(), b))
        .collect();
    let vllm = &by["vllm_backend"]["schema"];
    let fields: std::collections::HashMap<&str, &serde_json::Value> = vllm["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (f["name"].as_str().unwrap(), f))
        .collect();
    let required: Vec<&str> = vllm["fields"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["required"] == serde_json::json!(true))
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert_eq!(required, ["endpoint", "kv_overflow", "memory_store_id"]);
    // a required field has no default; the counts a record leaves out are read
    // from the server before a pass — no default either
    assert!(required.iter().all(|n| fields[n].get("default").is_none()));
    for n in ["model", "context_window", "kv_slots"] {
        assert!(fields[n].get("default").is_none(), "{n}");
        assert!(
            fields[n]["hint"]
                .as_str()
                .is_some_and(|h| h.contains("read from the server")),
            "{n}"
        );
    }
    assert_eq!(
        fields["kv_overflow"]["type"],
        serde_json::json!("'evict'|'reject'")
    );
    // the request knobs are the PROVIDER's (#632): declared on it with no default (the
    // backend fills its own for a knob the record leaves out), and none on the chat
    for n in ["temperature", "effort", "max_tokens", "stop"] {
        assert!(fields[n].get("default").is_none(), "{n}");
    }
    assert_eq!(
        fields["effort"]["type"],
        serde_json::json!("'low'|'medium'|'high'|'max'")
    );
    let chat: Vec<&str> = by["ai_chat"]["schema"]["fields"]
        .as_array()
        .expect("ai_chat declares a record")
        .iter()
        .filter_map(|f| f["name"].as_str())
        .collect();
    for n in [
        "temperature",
        "top_p",
        "effort",
        "max_tokens",
        "stop",
        "seed",
    ] {
        assert!(!chat.contains(&n), "{n} is the provider's, not the chat's");
    }
    // the key: optional where a server may be keyless, required where it never is
    assert_eq!(fields["credentials"]["type"], serde_json::json!("object"));
    assert_eq!(fields["credentials"]["required"], serde_json::json!(false));
    let sch = &by["responses_backend"]["schema"];
    assert!(sch.get("key_var").is_none());
    let cred = sch["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"] == "credentials")
        .expect("responses_backend: no credentials field");
    assert_eq!(cred["required"], serde_json::json!(true));
    // every installed bundle publishes the record it declares
    assert_eq!(
        by["credential_store"]["handler_module"],
        serde_json::json!("credential_store.tools")
    );
    let store_fields: Vec<&str> = by["credential_store"]["schema"]["fields"]
        .as_array()
        .expect("credential_store declares a record")
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        store_fields,
        ["backend", "file", "keychain_namespace", "refs"]
    );
    let bridge_fields = by["file_bridge"]["schema"]["fields"]
        .as_array()
        .expect("file_bridge declares a record");
    assert!(bridge_fields.iter().any(|f| f["name"] == "root"));
    assert_eq!(
        by["file_bridge"]["schema"]["open"],
        serde_json::json!(false)
    );
}

/// ONE TRUTH. A create missing the schema's required fields is refused at the write,
/// every one named; an enum value outside its set is refused too.
#[test]
fn the_schema_is_what_the_write_enforces() {
    let tmp = tempfile::TempDir::new().unwrap();
    create_store(tmp.path());
    let create = |extra: &[&str]| {
        let mut args = vec![
            "kernel_state",
            "create_agent",
            "parent_id=kernel",
            "handler_module=responses_backend.tools",
        ];
        args.extend_from_slice(extra);
        one_shot_json(tmp.path(), &args)
    };
    let r = create(&["id=a1"]);
    assert_eq!(r["reason"], "missing_arg", "{r}");
    assert!(
        r["error"].as_str().unwrap().contains("'credentials'"),
        "{r}"
    );
    // an enum value outside its set never reaches the kernel: the CLI types each
    // `k=v` by the verb's declaration and refuses it on stderr, exit 1
    let out = Command::new(fantastic_bin())
        .args([
            "kernel_state",
            "create_agent",
            "parent_id=kernel",
            "handler_module=responses_backend.tools",
            "id=a2",
            "endpoint=http://127.0.0.1:9/stub",
            "model=m",
            "memory_store_id=memory",
            r#"credentials={"store": "creds", "ref": "claude"}"#,
            "caching=bogus",
        ])
        .current_dir(tmp.path())
        .output()
        .expect("one-shot");
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    let r: serde_json::Value = serde_json::from_slice(&out.stderr).expect("the refusal on stderr");
    assert_eq!(r["reason"], "bad_arg", "{r}");
    assert!(r["error"].as_str().unwrap().contains("caching"), "{r}");
    let r = create(&[
        "id=a3",
        "endpoint=http://127.0.0.1:9/stub",
        "model=m",
        "memory_store_id=memory",
        r#"credentials={"store": "creds"}"#,
    ]);
    assert_eq!(r["reason"], "missing_arg", "{r}");
    assert!(
        r["error"].as_str().unwrap().contains("credentials.ref"),
        "{r}"
    );
    let r = create(&[
        "id=a4",
        "endpoint=http://127.0.0.1:9/stub",
        "model=m",
        "memory_store_id=memory",
        r#"credentials={"store": "creds", "ref": "claude"}"#,
    ]);
    assert_eq!(r["id"], "a4", "{r}");
}

/// THE DURABLE STORE IN THE HEADLESS KERNEL: `sqlite_store` is in the catalog; an
/// app names it as the root's `memory_store_id` with the file as the record's
/// `path` (config, never hardcoded); a row written by one process is read by the
/// next with the id counter continuing; and a STOP (one-shot or daemon) folds the
/// WAL into the file (`close_all` after the kernel's last flush), leaving only
/// `memory.db`.
#[test]
fn sqlite_store_is_in_the_headless_catalog_and_survives_a_stop() {
    let tmp = tempfile::TempDir::new().unwrap();
    let dir = tmp.path();
    let db = dir.join(".fantastic/memory.db");
    let no_wal = || {
        for f in ["memory.db-wal", "memory.db-shm"] {
            assert!(
                !dir.join(".fantastic").join(f).exists(),
                "{f} survived the stop"
            );
        }
    };
    let cat = run_cli(dir, &["reflect", "bundles=all"]);
    let cat: serde_json::Value = serde_json::from_slice(&cat.stdout).expect("catalog json");
    let kinds: Vec<&str> = cat["bundles"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|b| b["name"].as_str())
        .collect();
    assert!(
        kinds.contains(&"sqlite_store"),
        "reflect bundles=all lists the kind sqlite_store: {kinds:?}"
    );

    create_store(dir);
    run_cli(
        dir,
        &[
            "kernel_state",
            "create_agent",
            "parent_id=kernel",
            "handler_module=sqlite_store.tools",
            "id=memory",
            "path=.fantastic/memory.db",
        ],
    );
    run_cli(
        dir,
        &[
            "kernel_state",
            "update_agent",
            "id=kernel_state",
            "memory_store_id=memory",
        ],
    );

    // process 1: a one-shot writes a row as the operator
    let first = one_shot_json(
        dir,
        &["memory", "append", r#"rows=[{"content":"the lighthouse"}]"#],
    );
    let id1 = first["ids"][0]
        .as_i64()
        .unwrap_or_else(|| panic!("{first}"));
    assert!(db.is_file(), "the file is the record's path");
    no_wal();

    // process 2: a daemon over the same dir reads it back, then is stopped
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let port_kv = format!("port={port}");
    run_cli(
        dir,
        &[
            "kernel_state",
            "create_agent",
            "parent_id=kernel",
            "handler_module=web.tools",
            "id=web",
            &port_kv,
        ],
    );
    mark_daemon(dir);
    let mut child = sys::stoppable(&mut Command::new(fantastic_bin()))
        .current_dir(dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn the daemon");
    let stdout = child.stdout.take().expect("piped stdout");
    let up = read_line_bounded(stdout, std::time::Duration::from_secs(10))
        .expect("the daemon must print [kernel] up within 10s");
    assert_eq!(up, "[kernel] up");
    sys::stop(&child);
    let out = child
        .wait_with_output()
        .expect("the daemon exits after the stop");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(db.is_file(), "a stop keeps the file");
    no_wal();

    // process 3: the row is back, and the counter continues
    let read = one_shot_json(dir, &["memory", "read"]);
    let rows = read["rows"].as_array().unwrap_or_else(|| panic!("{read}"));
    assert!(
        rows.iter()
            .any(|r| r["id"] == serde_json::json!(id1) && r["content"] == "the lighthouse"),
        "the row survived two stops: {read}"
    );
    let second = one_shot_json(
        dir,
        &["memory", "append", r#"rows=[{"content":"the harbour"}]"#],
    );
    let id2 = second["ids"][0]
        .as_i64()
        .unwrap_or_else(|| panic!("{second}"));
    assert!(
        id2 > id1,
        "ids never repeat across a restart: {id1} then {id2}"
    );
    no_wal();
}

/// `--workdir DIR` and `--statedir DIR` place the kernel's state wherever the process
/// runs: a one-shot started from another folder writes its records under
/// `<workdir>/.fantastic`, or under the named state folder.
#[test]
fn workdir_and_statedir_flags_place_the_state_folder() {
    let elsewhere = tempfile::TempDir::new().unwrap();
    let run = |flags: &[&str], store_root: &str| {
        for (id, root) in [("store", store_root), ("ff", "notes")] {
            let mut args: Vec<&str> = flags.to_vec();
            args.extend([
                "kernel_state",
                "create_agent",
                "parent_id=kernel",
                "handler_module=file_bridge.tools",
                r#"allow=["."]"#,
            ]);
            let (id_arg, root_arg) = (format!("id={id}"), format!("root={root}"));
            args.extend([id_arg.as_str(), root_arg.as_str()]);
            let out = Command::new(fantastic_bin())
                .args(&args)
                .current_dir(elsewhere.path())
                .output()
                .expect("create");
            assert!(
                out.status.success(),
                "{flags:?} {id}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    };
    let seed = |state: &std::path::Path| {
        std::fs::create_dir_all(state).unwrap();
        std::fs::write(
            state.join("agent.yaml"),
            "{\"id\": \"kernel_state\", \"handler_module\": \"kernel_state.tools\", \"store_id\": \"store\"}",
        )
        .unwrap();
    };
    let work = tempfile::TempDir::new().unwrap();
    seed(&work.path().join(".fantastic"));
    run(&["--workdir", work.path().to_str().unwrap()], ".fantastic");
    assert!(
        work.path().join(".fantastic/agents/ff/agent.yaml").exists(),
        "--workdir: no record under <workdir>/.fantastic"
    );
    let state = tempfile::TempDir::new().unwrap();
    let st = state.path().join("st");
    seed(&st);
    run(&["--statedir", st.to_str().unwrap()], "@state");
    assert!(
        st.join("agents/ff/agent.yaml").exists(),
        "--statedir: no record under the state folder"
    );
    assert!(
        !elsewhere.path().join(".fantastic").exists(),
        "nothing is written in the folder the process runs in"
    );
    let bad = Command::new(fantastic_bin())
        .args(["reflect", "--statedir"])
        .current_dir(elsewhere.path())
        .output()
        .unwrap();
    assert!(
        !bad.status.success()
            && String::from_utf8_lossy(&bad.stderr).contains("--statedir needs a folder")
    );
}

/// A daemon tree with a store and the daemon flag, nothing else.
fn daemon_dir() -> tempfile::TempDir {
    let tmp = tempfile::TempDir::new().unwrap();
    create_store(tmp.path());
    name_memory_store(tmp.path());
    mark_daemon(tmp.path());
    tmp
}

/// Wait for `child` to exit, bounded; the child is killed and the test fails on a miss.
fn wait_bounded(child: &mut std::process::Child, secs: u64) -> std::process::ExitStatus {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(secs);
    loop {
        if let Some(status) = child.try_wait().expect("poll the daemon") {
            return status;
        }
        if std::time::Instant::now() > end {
            let _ = child.kill();
            panic!("the daemon did not exit within {secs}s");
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// `--exit-on-stdin-eof`: the host closes the daemon's stdin (it died) and the daemon
/// takes its stop path — graceful teardown, lock released, exit 0.
#[test]
fn the_daemon_stops_when_its_stdin_ends() {
    let tmp = daemon_dir();
    let mut child = sys::stoppable(&mut Command::new(fantastic_bin()))
        .arg("--exit-on-stdin-eof")
        .current_dir(tmp.path())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn the daemon");
    let stdout = child.stdout.take().expect("piped stdout");
    let up = read_line_bounded(stdout, std::time::Duration::from_secs(10)).expect("up within 10s");
    assert_eq!(up, "[kernel] up");
    drop(child.stdin.take());
    let status = wait_bounded(&mut child, 10);
    let out = child.wait_with_output().expect("collect");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(status.success(), "status={status:?} stderr={stderr}");
    assert!(
        stderr.contains("[kernel] stdin EOF — shutting down...\n"),
        "stderr={stderr}"
    );
    assert!(stderr.contains("[kernel] down\n"), "stderr={stderr}");
    assert!(
        !tmp.path().join(".fantastic/lock.yaml").exists(),
        "the lock is released"
    );
}

/// Without the flag an ended stdin changes nothing: the daemon keeps running.
#[test]
fn the_daemon_ignores_its_stdin_without_the_flag() {
    let tmp = daemon_dir();
    let mut child = sys::stoppable(&mut Command::new(fantastic_bin()))
        .current_dir(tmp.path())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn the daemon");
    let stdout = child.stdout.take().expect("piped stdout");
    let up = read_line_bounded(stdout, std::time::Duration::from_secs(10)).expect("up within 10s");
    assert_eq!(up, "[kernel] up");
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert!(child.try_wait().expect("poll").is_none(), "still running");
    sys::stop(&child);
    assert!(wait_bounded(&mut child, 10).success());
}

/// The reader of the daemon's stderr is gone before the stop: every log line fails to
/// write, and the daemon still tears down and exits 0 (a panic in a log call exits 101
/// and leaves the lock held).
#[test]
fn a_closed_stderr_pipe_does_not_panic_the_daemon() {
    let tmp = daemon_dir();
    let mut child = sys::stoppable(&mut Command::new(fantastic_bin()))
        .current_dir(tmp.path())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn the daemon");
    let stdout = child.stdout.take().expect("piped stdout");
    let up = read_line_bounded(stdout, std::time::Duration::from_secs(10)).expect("up within 10s");
    assert_eq!(up, "[kernel] up");
    drop(child.stderr.take());
    sys::stop(&child);
    let status = wait_bounded(&mut child, 10);
    assert!(
        status.success(),
        "a closed stderr must not panic: {status:?}"
    );
    assert!(
        !tmp.path().join(".fantastic/lock.yaml").exists(),
        "the lock is released"
    );
}

/// The host read `[kernel] up` and closed the daemon's stdout: a request for a foreign host is
/// still answered 403 (#1318; a panic in its log line answers nothing).
#[test]
fn a_closed_stdout_pipe_does_not_take_a_refusal() {
    use std::io::{Read, Write};
    let tmp = daemon_dir();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let port_kv = format!("port={port}");
    run_cli(
        tmp.path(),
        &[
            "kernel_state",
            "create_agent",
            "parent_id=kernel",
            "handler_module=web.tools",
            "id=web",
            &port_kv,
        ],
    );
    let mut child = sys::stoppable(&mut Command::new(fantastic_bin()))
        .current_dir(tmp.path())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn the daemon");
    let mut stdout = child.stdout.take().expect("piped stdout");
    let mut up = [0; 12];
    stdout.read_exact(&mut up).expect("the up line");
    assert_eq!(&up, b"[kernel] up\n");
    drop(stdout);
    let mut web = std::net::TcpStream::connect(("127.0.0.1", port)).expect("the web agent");
    web.set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .unwrap();
    web.write_all(b"GET / HTTP/1.1\r\nHost: other.example\r\nConnection: close\r\n\r\n")
        .unwrap();
    let mut answer = String::new();
    let _ = web.read_to_string(&mut answer);
    sys::stop(&child);
    let status = wait_bounded(&mut child, 10);
    assert!(answer.starts_with("HTTP/1.1 403"), "answer={answer:?}");
    assert!(status.success(), "{status:?}");
}

/// #1153: a kernel killed (SIGKILL, no stop) at several points while calls are in flight
/// boots cleanly every time, never hands out an id twice, and leaves no call without its
/// ending: the calls a kill cut are settled at the next boot, none stays open, and the
/// rows the store holds are one per id. The last run settles a call (the flusher is not
/// stalled by a duplicated id) and stops with exit 0.
#[test]
fn a_kernel_killed_at_several_points_boots_clean_with_no_duplicated_or_open_rows() {
    let tmp = tempfile::TempDir::new().unwrap();
    let dir = tmp.path();
    create_store(dir);
    run_cli(
        dir,
        &[
            "kernel_state",
            "create_agent",
            "parent_id=kernel",
            "handler_module=sqlite_store.tools",
            "id=memory",
            "path=.fantastic/memory.db",
        ],
    );
    run_cli(
        dir,
        &[
            "kernel_state",
            "update_agent",
            "id=kernel_state",
            "memory_store_id=memory",
        ],
    );
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let port_kv = format!("port={port}");
    let line = "can={\"kernel_state\": {\"call\": [\"*\"]}}";
    run_cli(
        dir,
        &[
            "kernel_state",
            "create_agent",
            "parent_id=kernel",
            "handler_module=web.tools",
            "id=web",
            &port_kv,
            line,
        ],
    );
    mark_daemon(dir);
    run_cli(
        dir,
        &[
            "kernel_state",
            "create_agent",
            "parent_id=web",
            "handler_module=web_rest.tools",
            "id=rest",
            line,
        ],
    );
    run_cli(
        dir,
        &[
            "kernel_state",
            "create_agent",
            "parent_id=web",
            "handler_module=web_ws.tools",
            "id=ws",
            "can={\"rest\": {\"call\": [\"*\"]}}",
        ],
    );
    let spawn = || {
        let mut child = sys::stoppable(&mut Command::new(fantastic_bin()))
            .current_dir(dir)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("spawn the daemon");
        let stdout = child.stdout.take().expect("piped stdout");
        let up = read_line_bounded(stdout, std::time::Duration::from_secs(20));
        assert_eq!(
            up.as_deref(),
            Some("[kernel] up"),
            "a clean boot after every kill"
        );
        child
    };
    for run in 0..5 {
        let mut child = spawn();
        // the face is up once a watcher is let in (the routes mount after the boot line)
        let _watch = LegWatch::open(port, "rest");
        // each run is killed after a different number of calls: at a different point
        for n in 0..(run * 3 + 1) {
            let reply = post_rest(
                port,
                "/rest/kernel_state",
                &format!("kill_{run}_{n}"),
                "{\"type\":\"reflect\"}",
            );
            assert!(reply.contains("\"status\":\"accepted\""), "{reply}");
        }
        child.kill().expect("SIGKILL");
        let _ = child.wait();
    }
    // the last run: a call settles, then a clean stop
    let mut child = spawn();
    let mut watcher = LegWatch::open(port, "rest");
    let reply = post_rest(
        port,
        "/rest/kernel_state",
        "after_the_kills",
        "{\"type\":\"reflect\"}",
    );
    let ack: serde_json::Value =
        serde_json::from_str(reply.split("\r\n\r\n").nth(1).unwrap_or("")).expect("a JSON ack");
    let settle = watcher.settle(&ack["pid"]);
    assert_eq!(settle["status"], "completed", "{settle}");
    sys::stop(&child);
    let out = child
        .wait_with_output()
        .expect("the daemon exits after the stop");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        !String::from_utf8_lossy(&out.stderr).contains("STALL")
            && !String::from_utf8_lossy(&out.stderr).contains("already holds"),
        "the store refused rows (an id handed out twice): {}",
        String::from_utf8_lossy(&out.stderr)
    );
    // the rows: one per id, and every call has its ending
    let read = one_shot_json(dir, &["memory", "read"]);
    let rows = read["rows"].as_array().unwrap_or_else(|| panic!("{read}"));
    let ids: Vec<i64> = rows.iter().filter_map(|r| r["id"].as_i64()).collect();
    let unique: std::collections::HashSet<i64> = ids.iter().copied().collect();
    assert_eq!(
        ids.len(),
        unique.len(),
        "an id was handed out twice: {ids:?}"
    );
    let settled: std::collections::HashSet<i64> = rows
        .iter()
        .filter(|r| r["kind"] == "settle")
        .filter_map(|r| r["parent"].as_i64())
        .collect();
    for r in rows
        .iter()
        .filter(|r| r["kind"] == "call" && r["internal"] != true)
    {
        let id = r["id"].as_i64().expect("a call row has an id");
        assert!(settled.contains(&id), "call {id} has no ending: {r}");
    }
}

/// A field the bundle no longer has, left on a stored record, is said at the load by agent and
/// name (#1320); a record its bundle would take whole says nothing.
#[test]
fn a_stored_field_the_bundle_does_not_declare_is_named_at_the_load() {
    let tmp = tempfile::TempDir::new().unwrap();
    create_store(tmp.path());
    let lead = tmp.path().join(".fantastic/agents/lead");
    std::fs::create_dir_all(&lead).unwrap();
    std::fs::write(
        lead.join("agent.yaml"),
        r#"{"id": "lead", "handler_module": "ai_chat.tools", "provider_id": "provider", "temperature": 1.0, "max_tokens": 64}"#,
    )
    .unwrap();
    let out = Command::new(fantastic_bin())
        .args(["kernel_state", "reflect"])
        .current_dir(tmp.path())
        .output()
        .expect("reflect");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    let said: Vec<&str> = stderr
        .lines()
        .skip_while(|l| !l.starts_with("[kernel] agent "))
        .collect();
    assert!(
        said.first()
            .is_some_and(|l| l.starts_with("[kernel] agent lead: ")),
        "{stderr}"
    );
    for field in ["temperature", "max_tokens"] {
        assert!(stderr.contains(field), "{field}: {stderr}");
    }
    assert_eq!(stderr.matches("[kernel] agent ").count(), 1, "{stderr}");
}
