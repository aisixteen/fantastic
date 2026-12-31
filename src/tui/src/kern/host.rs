//! BOOTING AND DRIVING THE KERNEL IN THIS PROCESS.
//!
//! `bootstrap` is synchronous and takes the bundle registry by value, so the
//! registry is built first and completely. What comes back is an `Arc<Kernel>`;
//! from there every operation is a direct call.
//!
//! THE START IS THE KERNEL'S: `Kernel::start` (the `kernel_start` verb) boots the
//! root — which mints the guid and installs the record writer — then the MEMORY
//! STORE the root names in `memory_store_id`, probes that it serves the operator,
//! and starts flushing execution rows into it. Without a store it refuses, loud.
//! Everyone else is booted by this shell afterwards: every sidebar first, then the rest in
//! registration order ([`boot_order`]). A recorded
//! `web` host is booted in every mode: it is the core listener whose routes every agent shares.
//!
//! THE KERNEL KEEPS NO CONVERSATION. An AI agent's rows live in the memory store
//! under its own key; the kernel's execution rows (call / settle / task) live
//! there under the operator's key once flushed, and in RAM until then. Reading
//! an agent's rows is therefore a `read` on the store, made as the operator — the
//! store's admin.
//!
//! IDENTITY COMES ONLY FROM DISPATCH. THE SHELL IS THE OPERATOR: every call it
//! makes goes through [`Host::operator_then`] (ungated): the ack at once, the rest of
//! the work in the continuation that runs with the settle (#795, `fantastic_host::cps`). A call
//! made inside a bundle's handler is that agent's ([`Host::agent_then`]) or its
//! asker's ([`Host::asker_then`]). The boot's own writes are calls like any (#920, nothing
//! waits): the root's fields, then the start from their settle; `web`'s fields
//! ([`set_web_fields`]), then its boot from theirs.

use std::sync::Arc;
use std::time::Duration;

/// The whole budget of a signal stop: the kernel's own ([`fantastic_kernel::kernel::STOP_BUDGET`]),
/// sized to a 120 s preemption notice. A clean stop finishes inside it; only a real hang is
/// cut at it (#562). No page writes records, so nothing stops before the drain.
pub(crate) const STOP_GRACE: Duration = fantastic_kernel::kernel::STOP_BUDGET;

use fantastic_kernel::{
    bootstrap::{self, BootstrapOptions},
    AgentId, BundleRegistry, Item, Kernel,
};
use serde_json::{json, Value};

use crate::env::Paths;
use fantastic_host::cps::Done;
use fantastic_host::model::KernelErr;
use fantastic_host::{ClientCfg, Host};

/// The ledger cap: calls kept before the kernel prunes its store (owner 2026-10-09).
pub const LEDGER_CAP: usize = 100_000;

/// Every bundle this shell's roster can name. Deliberately short: the set of
/// agents is the user's to grow, and registering a bundle nobody declared only
/// widens what a stray record could become. `extras` (an embedding binary's
/// own bundles, #248; `main_with`'s for the `fantastic` binary) run AFTER the stock set.
pub(crate) fn registry_with(state: &std::path::Path, extras: &[crate::Extra]) -> BundleRegistry {
    let mut reg = BundleRegistry::new();
    // THE ROOT. Its handler is the durable-state loader; see the module header.
    reg.register(
        fantastic_core::HANDLER_MODULE,
        fantastic_core::KernelStateBundle::default(),
    );
    // The one disk surface. Clamped to its declared root; a path outside is
    // refused rather than normalised.
    reg.register("file_bridge.tools", fantastic_file::FileBundle::default());
    // THE TWO MEMORY STORES: the KERNEL'S execution rows (call / settle / task /
    // ack / flush) in the root's `kernel_memory`, a sqlite_store with the default
    // `synchronous`, and every AI agent's conversation in ONE shared SQLite file (`memory`).
    reg.register(
        fantastic_ram_store::HANDLER_MODULE,
        fantastic_ram_store::RamStoreBundle::default(),
    );
    // THE SCHEDULER (#507): `scheduler.tools` runs a call on an interval, as itself.
    reg.register(
        fantastic_scheduler::HANDLER_MODULE,
        fantastic_scheduler::SchedulerBundle,
    );
    reg.register(
        fantastic_sqlite_store::HANDLER_MODULE,
        fantastic_sqlite_store::SqliteStoreBundle,
    );
    // The shell. `allowed` is a list of regexes fullmatched against the joined
    // command line.
    reg.register(
        fantastic_exec_bridge::HANDLER_MODULE,
        fantastic_exec_bridge::ExecBridgeBundle,
    );
    // THE BRIDGES: a `ws_bridge` dials another kernel's `web_ws` (an ssh tunnel is an
    // `exec_bridge` job it dials locally); `relay_connector` joins a relay kernel (#469).
    reg.register(
        fantastic_bridge::WS_HANDLER_MODULE,
        fantastic_bridge::WsBridgeBundle,
    );
    reg.register(
        fantastic_bridge::RELAY_HANDLER_MODULE,
        fantastic_bridge::RelayConnectorBundle,
    );
    // THE MCP LEG — a bundle from outside the kernel tree; its record is the
    // blueprint's (`web/mcp`).
    reg.register(
        fantastic_web_mcp::HANDLER_MODULE,
        fantastic_web_mcp::WebMcpBundle,
    );
    // THE USER'S HOME (`home`): the stored fantastic locations in
    // the user's home. Its directory and "here" (this fantastic's
    // state folder) are fixed here, by the binary — never by a record.
    reg.register(
        fantastic_user_home_store::user_store::HANDLER_MODULE,
        fantastic_user_home_store::user_store::UserStore::new(
            fantastic_user_home_store::home_dir_from_env(),
            std::path::absolute(state).unwrap_or_else(|_| state.to_path_buf()),
        ),
    );
    // THE WEB HOST (the one HTTP/WS listener: a recorded one listens in every mode, and
    // agents add routes to it), the canvas's page and its socket leg: the blueprint's
    // records.
    reg.register(fantastic_web::HANDLER_MODULE, fantastic_web::WebBundle);
    reg.register(
        fantastic_canvas_page::HANDLER_MODULE,
        fantastic_canvas_page::CanvasPageBundle,
    );
    reg.register(
        fantastic_web_ws::HANDLER_MODULE,
        fantastic_web_ws::WebWsBundle,
    );
    // THE ADDRESS for plain requests on this computer: the blueprint's `web/rest`.
    reg.register(
        fantastic_web_rest::HANDLER_MODULE,
        fantastic_web_rest::WebRestBundle,
    );
    // THE SIDEBAR (#871): the left column, a container of its children — the kernel list
    // (`kern/kernels`) above the agent list (`kern/agents`), each with its own views.
    reg.register(
        fantastic_sidebar::HANDLER_MODULE,
        fantastic_sidebar::SidebarBundle,
    );
    reg.register(
        fantastic_kernels::HANDLER_MODULE,
        fantastic_kernels::KernelsBundle,
    );
    reg.register(
        fantastic_agents::HANDLER_MODULE,
        fantastic_agents::AgentsBundle,
    );
    // A VIEW GROUP (#1099): a cell showing several agents' views in tabs and splits.
    reg.register(
        fantastic_view_group::HANDLER_MODULE,
        fantastic_view_group::ViewGroupBundle,
    );
    // THE PAGE'S SKIN AND BACKGROUND (#845): one agent each, the stock list theirs, the
    // one shown picked by name in the record (the blueprint's `skin` and `background`).
    reg.register(fantastic_skin::HANDLER_MODULE, fantastic_skin::SkinBundle);
    reg.register(
        fantastic_background::HANDLER_MODULE,
        fantastic_background::BackgroundBundle,
    );
    // THE TUI'S CHANNEL (#1260): the person's acts in this shell, each sent onward as it.
    reg.register(
        fantastic_tui_channel::HANDLER_MODULE,
        fantastic_tui_channel::TuiChannelBundle,
    );
    // THE CANVAS, host side: its node `canvas_root` — creates and deletes its
    // cells' agents and places them.
    reg.register(
        fantastic_canvas::HANDLER_MODULE,
        fantastic_canvas::CanvasBundle,
    );
    // KEYS: the credential store — every provider key, by ref; its backend and refs are
    // its own record's.
    reg.register(
        fantastic_credential_store::HANDLER_MODULE,
        fantastic_credential_store::CredentialStoreBundle::default(),
    );
    // PYTHON CODE AS AN AGENT (`py_agent.tools`): the agent's own record names its
    // program (`command`, `verbs`, `renderer`, `folder`).
    reg.register(
        fantastic_py_agent::HANDLER_MODULE,
        fantastic_py_agent::PyAgentBundle::default(),
    );
    reg.register(
        fantastic_mcp_client::HANDLER_MODULE,
        fantastic_mcp_client::McpClientBundle::default(),
    );
    // A MAILBOX (`mail.tools`): IMAP read, SMTP send behind a person's approval, given on
    // the agent's own page (`?canvas=<its id>`).
    reg.register(
        fantastic_mail::HANDLER_MODULE,
        fantastic_mail::MailBundle::default(),
    );
    // The AI agent apart from any provider (`ai_chat.tools`): it completes through
    // the provider agent its record names (`provider_id`). Always linked.
    reg.register(
        fantastic_ai_core::chat_bundle::HANDLER_MODULE,
        fantastic_ai_core::chat_bundle::AiChatBundle,
    );
    // The vLLM backend: linked by default (feature `vllm`).
    #[cfg(feature = "vllm")]
    reg.register(
        fantastic_vllm_backend::HANDLER_MODULE,
        fantastic_vllm_backend::VllmBundle,
    );
    // The Anthropic Messages backend: linked by default (feature `anthropic`).
    #[cfg(feature = "anthropic")]
    reg.register(
        fantastic_anthropic_backend::HANDLER_MODULE,
        fantastic_anthropic_backend::AnthropicBundle,
    );
    // The Ollama backend: linked by default (feature `ollama`).
    #[cfg(feature = "ollama")]
    reg.register(
        fantastic_ollama_backend::HANDLER_MODULE,
        fantastic_ollama_backend::OllamaBackendBundle,
    );
    // The OpenAI-compatible backend: linked by default (feature `openai`).
    #[cfg(feature = "openai")]
    reg.register(
        fantastic_openai_backend::HANDLER_MODULE,
        fantastic_openai_backend::OpenAiBackendBundle,
    );
    // The stdio backend: linked by default (feature `stdio`).
    #[cfg(feature = "stdio")]
    reg.register(
        fantastic_stdio_backend::HANDLER_MODULE,
        fantastic_stdio_backend::StdioBackendBundle,
    );
    // The setup script: linked by default (feature `setup`).
    #[cfg(feature = "setup")]
    reg.register(
        fantastic_setup_backend::HANDLER_MODULE,
        fantastic_setup_backend::SetupBackendBundle,
    );
    // The OpenAI Responses backend: linked by default (feature `responses`).
    #[cfg(feature = "responses")]
    reg.register(
        fantastic_responses_backend::HANDLER_MODULE,
        fantastic_responses_backend::ResponsesBundle,
    );
    // THE EMBEDDER'S BUNDLES (#248), after the stock set: a record naming one
    // hydrates like any other.
    for extra in extras {
        extra(&mut reg);
    }
    reg
}

/// The fields `--port` / `--host` set on `web`'s record before its listener boots, only
/// those the record does not hold already: `port` the one picked; for `--host ADDR` the
/// listener's `bind` is ADDR, and the guard's identity (`host`) is ADDR too, unless ADDR is a
/// wildcard, which a browser cannot dial: the record keeps its loopback identity, so
/// `localhost:<port>` is the address the guard admits (see `web.rs`). A wildcard over a
/// recorded concrete `host` (an earlier LAN bind) resets it to loopback, so the guard never
/// judges by an address the listener no longer names.
fn web_patch(
    kernel: &Kernel,
    id: &AgentId,
    port: Option<u16>,
    bind: Option<&str>,
) -> serde_json::Map<String, Value> {
    let meta = kernel
        .resolve_target(id.as_str())
        .map(|a| a.record().meta)
        .unwrap_or_default();
    let mut patch = serde_json::Map::new();
    if let Some(p) = port {
        patch.insert("port".into(), json!(p));
    }
    if let Some(addr) = bind {
        patch.insert("bind".into(), json!(addr));
        if !fantastic_canvas::link::is_wildcard(addr) {
            patch.insert("host".into(), json!(addr));
        } else if meta.contains_key("host") {
            patch.insert("host".into(), json!("127.0.0.1"));
        }
    }
    patch.retain(|k, v| meta.get(k) != Some(v));
    patch
}

/// Write `patch` ([`web_patch`]) on `web`'s record before its listener boots: ONE call, and
/// NOTHING WAITS FOR IT (#920, everything async): `then` runs once, from its settle (at once
/// when there is nothing to write), with the note of a refused write; the boot goes on with
/// the recorded values.
async fn set_web_fields(
    kernel: &Arc<Kernel>,
    id: &AgentId,
    patch: serde_json::Map<String, Value>,
    then: Done<Option<String>>,
) {
    if patch.is_empty() {
        return then(None).await;
    }
    let shown = Value::Object(patch.clone());
    let mut update = json!({"type": "update_agent", "id": id.0});
    for (k, v) in patch {
        update[k] = v;
    }
    let who = id.clone();
    let item = Item::new(AgentId::from("kernel"), update);
    fantastic_kernel::send::as_operator(kernel.call_then(item, move |out| async move {
        let note = out.result.get("error").and_then(Value::as_str).map(|err| {
            crate::text(
                "boot.port_not_set",
                &[
                    ("who", &who.to_string()),
                    ("shown", &shown.to_string()),
                    ("why", &err.to_string()),
                ],
            )
        });
        then(note).await;
    }))
    .await;
}

/// THE WEB HOST this run serves through, found by what it is (#920, no id the shell knows):
/// the web host (`web.tools`) that holds a canvas page, else the only web host. `--port` and
/// `--host` are set on it, and the boot follows its settle. Any other web host boots like
/// every agent.
pub(crate) fn web_host(kernel: &Kernel) -> Option<String> {
    use fantastic_host::find;
    let webs = find::by_bundle(kernel, find::WEB);
    webs.iter()
        .find(|w| !find::under(kernel, w, find::PAGE).is_empty())
        .cloned()
        .or_else(|| match webs.as_slice() {
            [one] => Some(one.clone()),
            _ => None,
        })
}

/// The agents a sidebar draws: the children of every sidebar (`sidebar.tools`), found by its
/// bundle and their place (#920, no list of ids). Booted first.
fn parts_of(kernel: &Kernel) -> Vec<String> {
    fantastic_host::find::by_bundle(kernel, fantastic_sidebar::HANDLER_MODULE)
        .into_iter()
        .filter_map(|s| kernel.resolve_target(&s))
        .flat_map(|s| s.child_ids())
        .map(|c| c.0)
        .collect()
}

/// The order the shell boots the tree in: the sidebar's parts first, the agent and kernel
/// lists (their boot taps the kernel's state stream, so a chat's status said at its own boot
/// — `paused` from its store — is one they see), then everyone else in registration order.
pub(crate) fn boot_order(kernel: &Kernel) -> Vec<AgentId> {
    let parts = parts_of(kernel);
    let (mut first, rest): (Vec<AgentId>, Vec<AgentId>) = kernel
        .agent_ids()
        .into_iter()
        .partition(|id| parts.contains(&id.0));
    first.extend(rest);
    first
}

/// Boot every agent the kernel's start did not (`done`), in [`boot_order`]. A recorded
/// `web` host boots too, in every mode: it is the one HTTP/WS listener, and every agent with
/// a route reuses it. `web_port`/`web_bind` (`--port`/`--host`) are set on it before
/// it listens ([`set_web_fields`]); a `web` with neither the flag nor a recorded port is asked
/// for port `0`: it binds the port the OS gives and records it itself before its boot settles.
/// NOTHING WAITS FOR THOSE WRITES OR THAT BOOT (#920, everything async): each is a call, the
/// boot runs from the writes' settle, and `served` runs once, from the boot's settle (the
/// web's own boot answer, after the record holds the port it listens on): `Ok` with the
/// kernel, or the boot's refusal as `Err`; at once with `Ok` when no `web` boots. A tree with
/// no `web` record binds no port. Any other failure is a note, and the boot goes on.
async fn boot_the_rest(
    kernel: &Arc<Kernel>,
    done: &[String],
    web_port: Option<u16>,
    web_bind: Option<&str>,
    served: Done<Result<Arc<Kernel>, String>>,
) -> Vec<String> {
    let mut served = Some(served);
    let mut notes = Vec::new();
    // the web host this run serves through (found by its bundle, #920)
    let web = web_host(kernel);
    for id in boot_order(kernel) {
        if done.contains(&id.0) {
            continue;
        }
        let declares_boot = kernel.advertises(&id, "boot").await;
        if web.as_deref() == Some(id.as_str()) {
            // No `--port` and none recorded (a `web` seeded without one): the web binds port 0
            // itself and writes the port it got to its own record, before its boot settles;
            // later runs reuse it.
            let recorded = kernel.resolve_target(id.as_str()).is_some_and(|a| {
                a.record()
                    .meta
                    .get("port")
                    .and_then(Value::as_u64)
                    .is_some_and(|p| p > 0)
            });
            let picked = match (web_port, recorded) {
                (None, false) => Some(0),
                _ => web_port,
            };
            let patch = web_patch(kernel, &id, picked, web_bind);
            let Some(served) = served.take() else {
                continue;
            };
            let (who, k) = (id.clone(), Arc::clone(kernel));
            // THE WEB'S FIELDS, THEN ITS BOOT, each a call whose settle the next runs from: the
            // web boot settles once it serves and has recorded the port it bound (a lifecycle
            // announce answers at once, before the listener binds); the boot goes on at once,
            // and `served` follows that settle
            set_web_fields(
                kernel,
                &id,
                patch,
                fantastic_host::cps::done(move |note: Option<String>| async move {
                    if let Some(n) = note {
                        tracing::warn!("{n}");
                    }
                    if !declares_boot {
                        return served(Ok(k)).await;
                    }
                    let item = Item::new(who.clone(), json!({"type": "boot"}));
                    let k2 = Arc::clone(&k);
                    fantastic_kernel::send::as_operator(k.call_then(item, move |out| async move {
                        let r = match out.result.get("error").and_then(Value::as_str) {
                            Some(err) => Err(crate::text(
                                "boot.failed",
                                &[("who", &who.to_string()), ("why", &err.to_string())],
                            )),
                            None => Ok(k2),
                        };
                        served(r).await;
                    }))
                    .await;
                }),
            )
            .await;
            continue;
        }
        if !declares_boot {
            continue;
        }
        // A LOADED AGENT BOOTS AS ITSELF ([`Kernel::announce`]), never as the
        // operator: its record names no creator, so what its boot does for its asker
        // is checked as its own lines.
        let Some(agent) = kernel.resolve_target(id.as_str()) else {
            continue;
        };
        let Some(out) = kernel.announce(&agent, json!({"type": "boot"})).await else {
            continue;
        };
        let reply = out.result;
        if let Some(err) = reply.get("error").and_then(Value::as_str) {
            notes.push(crate::text(
                "boot.agent_failed",
                &[("id", &id.to_string()), ("why", &err.to_string())],
            ));
        }
    }
    // no `web` booted: nothing to follow
    if let Some(served) = served {
        served(Ok(Arc::clone(kernel))).await;
    }
    notes
}

/// Boot over `paths.store` (the state) and `paths.work`, with the stock bundles plus `extras`. Acquires the directory
/// lock, so a second shell in the same directory fails here rather than corrupting the
/// store.
///
/// `web_port`: `--port` — a recorded `web` on another port is set to it
/// BEFORE its listener boots (nothing runs here yet, so it is the user's to
/// overwrite). `web_bind`: `--host`, set on the record the same way.
///
/// NOTHING WAITS (#920, everything async): the blueprint's root fields are a call, and the
/// kernel's start reads them, so the start, the boots ([`boot_the_rest`]) and the steps
/// after them run from that call's settle. `started` runs once: with the host once all of
/// that ran, or why the boot stopped. `served` runs once, from the `web` boot's settle
/// ([`boot_the_rest`]); a boot that stopped before the boots never runs it.
pub async fn boot(
    paths: &Paths,
    extras: &[crate::Extra],
    web_port: Option<u16>,
    web_bind: Option<String>,
    started: Done<Result<Host, KernelErr>>,
    served: Done<Result<Arc<Kernel>, String>>,
) {
    let booted = match bootstrap::bootstrap(
        registry_with(&paths.store, extras),
        BootstrapOptions::daemon(&paths.store, &paths.work),
    ) {
        Ok(b) => b,
        Err(e) => return started(Err(KernelErr::Boot(format!("{e}")))).await,
    };
    let kernel = Arc::clone(&booted.kernel);
    // THE LEDGER CAP (owner 2026-10-09): 100 000 calls; past it the kernel
    // prunes its store to 90% — oldest settled first, unnamed before named,
    // never in-flight work or unacked dead letters. In-proc, the cap is
    // this shell's to set (the headless kernel binary parses `--ledger-cap`).
    kernel.set_ledger_cap(Some(LEDGER_CAP));
    let Some(root) = kernel.root().map(|r| r.id.0.clone()) else {
        return started(Err(KernelErr::Boot(crate::text("boot.no_root", &[])))).await;
    };

    // The blueprints' root fields (the stock one's and a product's), each only while the root
    // lacks it.
    let mut patch = serde_json::Map::new();
    {
        let r = kernel.root().expect("root checked above");
        let meta = r.record().meta;
        let fields = match crate::boot::seed::root_fields_of(&paths.store) {
            Ok(f) => f,
            Err(e) => return started(Err(KernelErr::Boot(e))).await,
        };
        for (k, v) in fields {
            if !meta.contains_key(&k) {
                patch.insert(k, v);
            }
        }
        // The root keeps the work folder: set on the first start, and again when a
        // `--workdir` was given while no kernel runs (`Paths::resolve`).
        let work = paths.work.display().to_string();
        if meta.get("workdir").and_then(Value::as_str) != Some(work.as_str()) {
            patch.insert("workdir".into(), json!(work));
        }
    }
    let host = Host {
        kernel: Arc::clone(&kernel),
        cfg: ClientCfg::here(),
        root: root.clone(),
    };
    if patch.is_empty() {
        return start_the_rest(host, web_port, web_bind, started, served).await;
    }
    let mut p = json!({"type": "update_agent", "id": root});
    for (k, v) in patch {
        p[k] = v;
    }
    // THE ROOT'S FIELDS, THEN THE START: the start runs from this call's settle, as the
    // shell's own task (not inside the settle's delivery)
    fantastic_kernel::send::as_operator(kernel.call_then(
        Item::new(AgentId::from("kernel"), p),
        move |out| async move {
            if let Some(e) = out.result.get("error").and_then(Value::as_str) {
                return started(Err(KernelErr::Boot(crate::text(
                    "boot.root_fields",
                    &[("why", &e.to_string())],
                ))))
                .await;
            }
            tokio::spawn(start_the_rest(host, web_port, web_bind, started, served));
        },
    ))
    .await;
}

/// THE KERNEL'S START (root, then its memory store, then the flusher), every other agent's
/// boot ([`boot_the_rest`]) and the steps after them; `started` gets the host once they ran,
/// or why the start was refused.
async fn start_the_rest(
    host: Host,
    web_port: Option<u16>,
    web_bind: Option<String>,
    started: Done<Result<Host, KernelErr>>,
    served: Done<Result<Arc<Kernel>, String>>,
) {
    let kernel = Arc::clone(&host.kernel);
    let start = kernel.start(false).await;
    if start.get("started") != Some(&json!(true)) {
        let why = start
            .get("error")
            .and_then(Value::as_str)
            .map_or_else(|| crate::text("boot.refused", &[]), str::to_string);
        let hint = start
            .get("hint")
            .and_then(Value::as_str)
            .map(|h| format!(" — {h}"))
            .unwrap_or_default();
        return started(Err(KernelErr::Boot(format!("{why}{hint}")))).await;
    }
    let done: Vec<String> = serde_json::from_value(start["booted"].clone()).unwrap_or_default();

    // Everyone else: the agent and kernel lists, then the rest in registration order. A failure is logged and
    // skipped: one bundle refusing must not take the shell down with it.
    let mut notes = boot_the_rest(&kernel, &done, web_port, web_bind.as_deref(), served).await;

    // THE PROJECT'S SYSTEM BLOCK: `prompt.md` in the state folder, its file
    // written when missing, read by every AI through its view (`kern/prompt`).
    // What the steps below call (#795) says its trouble when the call settles:
    // boot waits for none of it.
    if let Err(e) = crate::kern::prompt::ensure(&host).await {
        notes.push(e);
    }
    // THE PROJECT'S `.mcp.json`: written by the `mcp` leg's boot, through its
    // bridge (`kern/mcp_config`) — its write error, if any
    crate::kern::mcp_config::check(
        &host,
        fantastic_host::cps::done(|r: Result<(), String>| async move {
            if let Err(e) = r {
                tracing::warn!("{e}");
            }
        }),
    )
    .await;
    // the state folder's readme, rewritten from the live values
    match (host.kernel.state_dir(), host.kernel.work_dir()) {
        (Ok(state), Ok(work)) => {
            if let Err(e) = crate::kern::orient::write_readme(&host, &state, &work).await {
                notes.push(e);
            }
        }
        (Err(e), _) | (_, Err(e)) => notes.push(e),
    }
    for n in notes {
        tracing::warn!("{n}");
    }
    started(Ok(host)).await;
}

/// Shut down IN THE KERNEL'S ORDER, on the runtime that booted it:
/// `Kernel::shutdown` (drain, each agent's `shutdown` verb, cancel what
/// remains, the last execution rows flushed into the memory store, the
/// records written, the teardown walk), and only then the lock release.
/// Releasing the lock first used to lose the last execution. The one stop: every mode,
/// every refused boot and an embedder end in it. `quiet`: how long running calls get to
/// finish before the stop hurries — [`fantastic_kernel::kernel::QUIET_TIMEOUT`] for a
/// headless or server stop, [`fantastic_kernel::kernel::INTERACTIVE_QUIET`] for a person
/// waiting at a quit (#1153).
pub async fn stop(kernel: &Arc<Kernel>, quiet: Duration) {
    // The kernel lands every record and every message itself
    // (`flush_pending`) before its teardown walk; the lock goes last.
    kernel.shutdown_within(quiet).await;
    // Every row has landed: the SQLite stores fold their WAL into the file
    // and close, so a stopped kernel leaves only `memory.db`.
    for e in fantastic_sqlite_store::close_all(kernel) {
        tracing::warn!("shutdown: {e}");
    }
    match kernel.state_dir() {
        Ok(state) => {
            if let Err(e) = bootstrap::shutdown(&state) {
                tracing::warn!("shutdown: {e}");
            }
        }
        Err(e) => tracing::warn!("shutdown: {e}"),
    }
}

/// THE ONE BOOT, every mode's and an embedder's: [`boot`] (the stock bundles plus
/// `extras`). Every line is in the records; nothing writes one here. With
/// `web_port`/`web_bind` and no canvas, a `web` agent must have loaded to set them on;
/// none is refused: the kernel is stopped ([`stop`]) and the reason given. Opens no
/// socket, never seeds.
///
/// NOTHING WAITS (#920, everything async): `started` runs once, with the host once the
/// kernel is up and its agents booted, or why it is not. `served` runs once, from the `web`
/// boot's settle (at once when no `web` boots). With `canvas`, it gets the canvas's URLs,
/// checked against the records then and asked of the canvas ([`crate::kern::web::ensure`]:
/// the record holds the bound port by that settle), or why there are none; a refused web
/// boot is an `Err` too. With no canvas it gets `Ok(None)`, or the refusal of the web boot
/// (#1443: a port another program holds answers for that program); the kernel runs on, and
/// the refusal is a warning in its log.
pub async fn boot_all(
    paths: &Paths,
    extras: &[crate::Extra],
    web_port: Option<u16>,
    web_bind: Option<String>,
    canvas: bool,
    started: Done<Result<Arc<Host>, String>>,
    served: Done<Result<Option<crate::kern::web::Urls>, String>>,
) {
    let asked = web_port.is_some() || web_bind.is_some();
    let bind = web_bind.clone();
    let on_settle = fantastic_host::cps::done(move |r: Result<Arc<Kernel>, String>| async move {
        let k = match (r, canvas) {
            (Err(e), true) => return served(Err(e)).await,
            (Err(e), false) => {
                tracing::warn!("{e}");
                return served(Err(e)).await;
            }
            (Ok(_), false) => return served(Ok(None)).await,
            (Ok(k), true) => k,
        };
        let Some(root) = k.root().map(|r| r.id.0.clone()) else {
            return served(Err(crate::text("boot.no_root", &[]))).await;
        };
        let host = Host {
            kernel: k,
            cfg: ClientCfg::here(),
            root,
        };
        let then =
            fantastic_host::cps::done(move |urls: Result<crate::kern::web::Urls, String>| {
                served(urls.map(Some))
            });
        crate::kern::web::ensure(&host, web_port, bind.as_deref(), then).await;
    });
    let on_started = fantastic_host::cps::done(move |r: Result<Host, KernelErr>| async move {
        let host = match r {
            Ok(h) => Arc::new(h),
            Err(e) => return started(Err(format!("{e}"))).await,
        };
        if asked && !canvas && web_host(&host.kernel).is_none() {
            stop(&host.kernel, fantastic_kernel::kernel::QUIET_TIMEOUT).await;
            return started(Err(crate::text("boot.no_web", &[]))).await;
        }
        started(Ok(host)).await;
    });
    boot(paths, extras, web_port, web_bind, on_started, on_settle).await;
}

/// How a bounded stop ended. Clean: the kernel's clean stop finished. Cut: it
/// hung past the grace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stopped {
    Clean,
    Cut,
}

/// Run the clean stop, but never past `grace`. A SECOND STOP SIGNAL HURRIES IT
/// ([`Kernel::hurry_shutdown`], as the CLI does): running calls are no longer waited for,
/// what remains is cancelled and settled, and the rows are still flushed. Only a real hang
/// is cut at the grace; a cut releases the lock, so the caller only exits.
pub(crate) async fn stop_bounded(
    kernel: &Kernel,
    clean: impl std::future::Future<Output = ()>,
    second: impl std::future::Future<Output = ()>,
    grace: Duration,
    state: &std::path::Path,
) -> Stopped {
    let mut clean = std::pin::pin!(clean);
    let mut second = std::pin::pin!(second);
    let mut cut = std::pin::pin!(tokio::time::sleep(grace));
    let mut hurried = false;
    loop {
        tokio::select! {
            biased;
            _ = &mut clean => return Stopped::Clean,
            _ = &mut second, if !hurried => {
                tracing::warn!("stop: a second signal — not waiting for running calls; the rows are still flushed");
                kernel.hurry_shutdown();
                hurried = true;
            }
            _ = &mut cut => {
                tracing::warn!("stop: the clean stop did not finish within {grace:?} — cut");
                break;
            }
        }
    }
    if let Err(e) = bootstrap::shutdown(state) {
        tracing::warn!("stop: {e}")
    }
    Stopped::Cut
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lists_boot_before_a_chat_registered_ahead_of_them() {
        // `canvas_root`'s chat registered before `sidebar` (a tree the disk walk reads in name
        // order: one staged with no order file)
        let kernel = Kernel::new();
        for (id, hm, parent) in [
            ("kernel_state", "kernel_state.tools", None),
            ("canvas_root", "canvas.tools", Some("kernel_state")),
            ("c1", "vllm_backend.tools", Some("canvas_root")),
            (
                "sidebar",
                fantastic_sidebar::HANDLER_MODULE,
                Some("kernel_state"),
            ),
            (
                "kernels",
                fantastic_kernels::HANDLER_MODULE,
                Some("sidebar"),
            ),
            ("agents", fantastic_agents::HANDLER_MODULE, Some("sidebar")),
            ("exec", "exec_bridge.tools", Some("kernel_state")),
        ] {
            // the sidebar's children are its parts, by position (#920)
            let meta = serde_json::Map::new();
            fantastic_kernel::test_support::adopt(
                &kernel,
                fantastic_kernel::Agent::new(
                    AgentId::from(id),
                    Some(hm.to_string()),
                    parent.map(AgentId::from),
                    meta,
                    std::path::PathBuf::new(),
                    false,
                ),
            );
        }
        let order: Vec<String> = boot_order(&kernel).into_iter().map(|a| a.0).collect();
        assert_eq!(
            order,
            [
                "kernels",
                "agents",
                "kernel_state",
                "canvas_root",
                "c1",
                "sidebar",
                "exec"
            ]
        );
    }

    /// #920: the web host is found by what it is: the one holding a canvas page, else the
    /// only one; several with no page among them is none.
    #[test]
    fn the_web_host_is_the_one_holding_a_page_else_the_only_one() {
        let kernel = Kernel::new();
        let root = fantastic_kernel::Agent::new(
            AgentId::from("kernel_state"),
            Some("kernel_state.tools".into()),
            None,
            Default::default(),
            std::path::PathBuf::new(),
            false,
        );
        fantastic_kernel::test_support::register(&kernel, std::sync::Arc::clone(&root));
        kernel.set_root(root);
        let add = |id: &str, hm: &str, parent: &str| {
            fantastic_kernel::test_support::register(
                &kernel,
                fantastic_kernel::Agent::new(
                    AgentId::from(id),
                    Some(hm.to_string()),
                    Some(AgentId::from(parent)),
                    Default::default(),
                    std::path::PathBuf::new(),
                    false,
                ),
            );
        };
        assert_eq!(web_host(&kernel), None, "no web host in the tree");
        add("web", "web.tools", "kernel_state");
        assert_eq!(web_host(&kernel).as_deref(), Some("web"), "the only one");
        add("api", "web.tools", "kernel_state");
        assert_eq!(web_host(&kernel), None, "two, and no page names either");
        add("page", "canvas_page.tools", "api");
        assert_eq!(
            web_host(&kernel).as_deref(),
            Some("api"),
            "the one holding the page"
        );
    }

    #[test]
    fn the_registry_holds_exactly_the_declared_set() {
        let reg = registry_with(std::path::Path::new("."), &[]);
        for m in [
            "kernel_state.tools",
            "file_bridge.tools",
            "sqlite_store.tools",
            "ram_store.tools",
            "user_store.tools",
            "canvas.tools",
            "skin.tools",
            "background.tools",
            "exec_bridge.tools",
            "web_mcp.tools",
            "web.tools",
            "canvas_page.tools",
            "web_ws.tools",
            "web_rest.tools",
            "ws_bridge.tools",
            "relay_connector.tools",
        ] {
            assert!(reg.get(m).is_some(), "{m} must be registered");
        }
        // Nothing that was never asked for. A bundle registered here is a bundle a
        // stray record could become.
        for m in ["web_ui.tools", "static_loader.tools", "ui.tools"] {
            assert!(reg.get(m).is_none(), "{m} was never asked for");
        }
    }

    /// Every argument of every registered agent, given as text, is read as the type it is
    /// declared.
    #[test]
    fn every_declared_argument_reads_from_text() {
        use fantastic_kernel::test_support::arguments;
        let reg = registry_with(std::path::Path::new("."), &[]);
        let wrong = arguments::of_each(&reg, arguments::unread);
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// A wrong text for any argument of any registered agent is refused by its full path.
    #[test]
    fn every_declared_argument_refuses_by_its_path() {
        use fantastic_kernel::test_support::arguments;
        let reg = registry_with(std::path::Path::new("."), &[]);
        let wrong = arguments::of_each(&reg, arguments::unrefused);
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// THROUGH BOTH HALVES (#1313): a call of every verb of every registered agent, written in
    /// each declared dialect, read back and given to the agent's entry, is the typed call.
    #[test]
    fn every_dialect_carries_every_call_to_its_entry() {
        use fantastic_ai::dialect::{by_id, ids, Call, Say, What};
        use fantastic_kernel::{test_support::arguments, verbs::validate};
        let reg = registry_with(std::path::Path::new("."), &[]);
        let calls: Vec<_> = reg
            .catalog()
            .flat_map(|(_, b)| arguments::requests(b.as_ref()))
            .collect();
        assert!(calls.len() > 100, "{} calls", calls.len());
        let one = &|id: &str| -> Vec<String> {
            let d = by_id(id);
            let written: Vec<Call> = calls
                .iter()
                .map(|(verb, sample)| {
                    let mut arguments = sample.clone();
                    arguments["type"] = json!(verb.name);
                    arguments["routing"] = json!({"target_id": "a"});
                    Call {
                        name: "send".into(),
                        arguments,
                    }
                })
                .collect();
            let text = d.write(Say::Calls(&written)).expect("written");
            let read: Vec<Call> = d
                .read(&text)
                .into_iter()
                .filter_map(|p| match p.what {
                    What::Calls(c) => Some(c),
                    _ => None,
                })
                .flatten()
                .collect();
            assert_eq!(read.len(), calls.len(), "{id}");
            calls
                .iter()
                .zip(read)
                .filter_map(|((verb, sample), call)| {
                    let mut payload = call.arguments;
                    let args = payload.as_object_mut().expect("named values");
                    assert!(args.remove("routing").is_some(), "{id}");
                    assert_eq!(args.remove("type"), Some(json!(verb.name)), "{id}");
                    let got = validate(verb.name, verb.schema(), &payload);
                    let want = validate(verb.name, verb.schema(), sample);
                    (got != want).then(|| format!("{id} {}:\n  {want:?}\n  {got:?}", verb.name))
                })
                .collect()
        };
        let wrong: Vec<String> = std::thread::scope(|s| {
            let runs: Vec<_> = ids()
                .into_iter()
                .map(|id| s.spawn(move || one(id)))
                .collect();
            runs.into_iter()
                .flat_map(|r| r.join().expect("the check ends"))
                .collect()
        });
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// An embedder's bundle (#248): answers every call with a fixed reply.
    struct ExtraProbe;

    const PROBE: &str = "extra_probe.tools";

    fantastic_kernel::stand_in_verbs!(extra_probe_verbs { Ping "ping" {} });

    #[async_trait::async_trait]
    impl fantastic_kernel::bundle::Handler for ExtraProbe {
        type Call = extra_probe_verbs::Call;

        fn name(&self) -> &str {
            "extra_probe"
        }

        fn man(&self) -> &'static str {
            "A test stand-in an embedder registers."
        }

        fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
            extra_probe_verbs::VERBS
        }

        fn record(&self) -> &'static fantastic_kernel::RecordDecl {
            fantastic_kernel::fixture_record!()
        }

        async fn handle(
            &self,
            _id: &AgentId,
            call: Self::Call,
            _kernel: &Arc<Kernel>,
        ) -> Result<Option<Value>, fantastic_kernel::bundle::BundleError> {
            Ok(match call {
                extra_probe_verbs::Call::Ping(_) => Some(json!({"probe": "pong"})),
                extra_probe_verbs::Call::Reflect(_) => None,
            })
        }
    }

    /// The `Extra` an embedding binary passes to `main_with`.
    fn probe_extra(reg: &mut BundleRegistry) {
        reg.register(PROBE, ExtraProbe);
    }

    /// THE STOCK SET, pinned: exactly these handler modules (plus the backends the
    /// build's features link). A bundle added to or dropped from the roster
    /// changes this list on purpose.
    #[test]
    fn the_stock_registry_is_exactly_this_list() {
        let reg = registry_with(std::path::Path::new("."), &[]);
        let mut got: Vec<&str> = reg.catalog().map(|(m, _)| m).collect();
        got.sort_unstable();
        #[allow(unused_mut)]
        let mut want: Vec<&str> = vec![
            "ai_chat.tools",
            "background.tools",
            "canvas.tools",
            "canvas_page.tools",
            "credential_store.tools",
            "exec_bridge.tools",
            "file_bridge.tools",
            "kernel_state.tools",
            "mail.tools",
            "mcp_client.tools",
            "py_agent.tools",
            "ram_store.tools",
            "relay_connector.tools",
            "scheduler.tools",
            "skin.tools",
            "sidebar.tools",
            "view_group.tools",
            "kernels.tools",
            "agents.tools",
            "sqlite_store.tools",
            "tui_channel.tools",
            "user_store.tools",
            "web.tools",
            "web_mcp.tools",
            "web_rest.tools",
            "web_ws.tools",
            "ws_bridge.tools",
        ];
        #[cfg(feature = "vllm")]
        want.push(fantastic_vllm_backend::HANDLER_MODULE);
        #[cfg(feature = "anthropic")]
        want.push(fantastic_anthropic_backend::HANDLER_MODULE);
        #[cfg(feature = "ollama")]
        want.push(fantastic_ollama_backend::HANDLER_MODULE);
        #[cfg(feature = "openai")]
        want.push(fantastic_openai_backend::HANDLER_MODULE);
        #[cfg(feature = "responses")]
        want.push(fantastic_responses_backend::HANDLER_MODULE);
        #[cfg(feature = "stdio")]
        want.push(fantastic_stdio_backend::HANDLER_MODULE);
        #[cfg(feature = "setup")]
        want.push(fantastic_setup_backend::HANDLER_MODULE);
        want.sort_unstable();
        assert_eq!(got, want, "the stock handler-module list");
    }

    #[test]
    fn an_extra_bundle_is_registered_after_the_stock_set() {
        let here = std::path::Path::new(".");
        let stock = registry_with(here, &[]);
        let reg = registry_with(here, &[probe_extra]);
        assert!(stock.get(PROBE).is_none(), "not in the stock set");
        assert!(reg.get(PROBE).is_some(), "the extra registered it");
        assert!(
            reg.get(fantastic_core::HANDLER_MODULE).is_some(),
            "the stock set stays"
        );
        assert_eq!(
            reg.catalog().count(),
            stock.catalog().count() + 1,
            "one bundle more, listed"
        );
    }

    /// `main_with` sets the process's extras; the registry built from `crate::extras()` —
    /// what the modes pass `kern::host::boot` — runs them. (The only test that sets them: the first set wins.)
    #[test]
    fn the_extras_main_with_sets_reach_the_host_registry() {
        crate::set_extras(&[probe_extra]);
        assert_eq!(crate::extras().len(), 1);
        assert!(
            registry_with(std::path::Path::new("."), crate::extras())
                .get(PROBE)
                .is_some(),
            "the registry built from the process extras has it"
        );
    }

    /// A record on disk naming the extra's handler module HYDRATES with the extra,
    /// and is weak-skipped without it.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_extra_bundle_hydrates_its_record() {
        let dir = std::env::temp_dir().join(format!("fc-extra-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let rec = dir
            .join(".fantastic")
            .join("agents")
            .join("probe")
            .join("agent.yaml");
        std::fs::create_dir_all(rec.parent().unwrap()).unwrap();
        std::fs::write(
            &rec,
            fantastic_kernel::yaml_io::dump(&json!({"id": "probe", "handler_module": PROBE})),
        )
        .unwrap();

        // one_shot: no lock, nothing written
        let booted = bootstrap::bootstrap(
            registry_with(&dir, &[probe_extra]),
            BootstrapOptions::one_shot(dir.join(".fantastic"), &dir),
        )
        .expect("boots");
        assert!(
            booted.loaded.contains(&AgentId::from("probe")),
            "hydrated: {:?}",
            booted.loaded
        );

        let stock = bootstrap::bootstrap(
            registry_with(&dir, &[]),
            BootstrapOptions::one_shot(dir.join(".fantastic"), &dir),
        )
        .expect("boots");
        assert!(
            !stock.loaded.contains(&AgentId::from("probe")),
            "weak-skipped without the extra: {:?}",
            stock.loaded
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A booted in-memory kernel from the CLI host's own registry, with `guid`.
    fn host_kernel(guid: &str) -> Arc<Kernel> {
        let k = bootstrap::bootstrap(
            registry_with(std::path::Path::new("."), &[]),
            BootstrapOptions::in_memory(),
        )
        .expect("boots")
        .kernel;
        let root = k.root().expect("root").id.clone();
        let mut m = serde_json::Map::new();
        m.insert("guid".into(), json!(guid));
        fantastic_kernel::test_support::update(&k, &root, m);
        k
    }

    async fn send(k: &Arc<Kernel>, to: &str, payload: Value) -> Value {
        fantastic_kernel::test_support::send_settled(k, vec![Item::new(AgentId::from(to), payload)])
            .await
            .remove(0)
            .result
    }

    fn free_port() -> u16 {
        let l = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        l.local_addr().expect("addr").port()
    }

    async fn accepts(port: u16) -> bool {
        for _ in 0..50 {
            if tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .is_ok()
            {
                return true;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        false
    }

    /// A port nothing answers on: the stop is asynchronous, so the close is waited for.
    async fn closes(port: u16) -> bool {
        for _ in 0..100 {
            if tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .is_err()
            {
                return true;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        false
    }

    /// [`boot_the_rest`], and the web boot's settle it hands `served` (#920: it does not
    /// wait for it): the notes, then that settle's outcome.
    async fn boot_and_serve(
        k: &Arc<Kernel>,
        done: &[String],
        port: Option<u16>,
    ) -> (Vec<String>, Result<(), String>) {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let served = fantastic_host::cps::done(move |r: Result<Arc<Kernel>, String>| async move {
            let _ = tx.send(r.map(|_| ()));
        });
        let notes = boot_the_rest(k, done, port, None, served).await;
        let r = tokio::time::timeout(std::time::Duration::from_secs(60), rx)
            .await
            .expect("served (hang guard)")
            .expect("served once");
        (notes, r)
    }

    /// The web host table is process-wide and keyed by agent id, so each test names its own.
    async fn make_web(k: &Arc<Kernel>, id: &str, root: &str, port: u16) {
        let made = send(
            k,
            "kernel",
            json!({"type": "create_agent", "parent_id": root, "id": id,
                   "handler_module": fantastic_web::HANDLER_MODULE, "port": port}),
        )
        .await;
        assert_eq!(made["id"], id, "{made}");
        // create_agent boots it; stop it, so a boot is what brings it back (as after a rehydrate)
        send(k, id, json!({"type": "stop"})).await;
    }

    /// #560: `--headless`, the terminal UI and `fantastic mcp` pass no port; a recorded `web` still listens.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_recorded_web_listens_with_no_port_given() {
        let k = host_kernel("g560a");
        let root = k.root().expect("root").id.0.clone();
        let p = free_port();
        make_web(&k, "web560a", &root, p).await;
        assert!(closes(p).await, "nothing listens before the boot");
        let (notes, r) = boot_and_serve(&k, &[root], None).await;
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(r, Ok(()));
        assert!(accepts(p).await, "the recorded web must listen");
        send(&k, "web560a", json!({"type": "stop"})).await;
    }

    /// A `web` with no recorded port and no `--port` binds port 0 itself and writes the port it
    /// got to its own record, before its boot settles. The shell's boot does not wait for that
    /// settle (#920): it learns the port from it (`served`), and the record holds the port the
    /// listener has by then.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_web_with_no_port_binds_one_itself_and_the_boot_learns_it_from_the_settle() {
        let k = host_kernel("g935c");
        let root = k.root().expect("root").id.0.clone();
        make_web(&k, "web935c", &root, free_port()).await;
        // a record that holds no port: the stopped web is told 0, as a seeded one carries none
        let zero = send(
            &k,
            "kernel",
            json!({"type": "update_agent", "id": "web935c", "port": 0}),
        )
        .await;
        assert!(zero.get("error").is_none(), "{zero}");
        let (notes, r) = boot_and_serve(&k, &[root], None).await;
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(r, Ok(()), "the web's boot settled served");
        let got = k.resolve_target("web935c").expect("web").record().meta["port"]
            .as_u64()
            .expect("a port");
        assert!(got > 0, "the record holds the port web bound, not 0");
        assert!(
            accepts(got as u16).await,
            "the web listens on the port it reported"
        );
        send(&k, "web935c", json!({"type": "stop"})).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn canvas_still_sets_the_port_before_the_web_listens() {
        let k = host_kernel("g560b");
        let root = k.root().expect("root").id.0.clone();
        let (a, b) = (free_port(), free_port());
        make_web(&k, "web560b", &root, a).await;
        assert!(closes(a).await, "stopped before the boot");
        let (notes, r) = boot_and_serve(&k, &[root], Some(b)).await;
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(r, Ok(()));
        let got = k.resolve_target("web560b").expect("web").record().meta["port"].clone();
        assert_eq!(got, json!(b));
        assert!(accepts(b).await, "the web listens on the given port");
        assert!(!accepts(a).await, "not on the recorded one");
        send(&k, "web560b", json!({"type": "stop"})).await;
    }

    /// #560: a folder with no `web` record binds no port.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_tree_without_a_web_record_boots_no_web() {
        let k = host_kernel("g560c");
        let root = k.root().expect("root").id.0.clone();
        let made = send(
            &k,
            "kernel",
            json!({"type": "create_agent", "parent_id": root, "id": "st", "handler_module": "ram_store.tools"}),
        )
        .await;
        assert_eq!(made["id"], "st", "{made}");
        // no web: `served` runs at once, before the boot returns
        let (notes, r) = boot_and_serve(&k, &[root], None).await;
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(r, Ok(()));
        let web = send(
            &k,
            "kernel",
            json!({"type": "reflect", "tree": "ids", "handler_modules": ["web.tools"]}),
        )
        .await;
        assert_eq!(web["tree"], json!([]), "no web agent exists: {web}");
    }

    /// #1323: `--port` on a folder whose `web` record was skipped with the agent above it does
    /// not say the folder has no such record.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_port_with_a_skipped_web_record_is_not_told_as_no_record() {
        let tmp = std::env::temp_dir().join(format!("fc-skipped-web-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let state = tmp.join(".fantastic");
        for (dir, text) in [
            ("", "id: kernel_state\nhandler_module: kernel_state.tools\nmemory_store_id: kernel_memory\n"),
            ("agents/kernel_memory", "id: kernel_memory\nhandler_module: ram_store.tools\n"),
            ("agents/old", "id: old\nhandler_module: gone.tools\n"),
            ("agents/old/agents/web", "id: web\nhandler_module: web.tools\n"),
        ] {
            std::fs::create_dir_all(state.join(dir)).unwrap();
            std::fs::write(state.join(dir).join("agent.yaml"), text).unwrap();
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        let started = fantastic_host::cps::done(move |r: Result<Arc<Host>, String>| async move {
            let _ = tx.send(r.map(|_| ()));
        });
        let served = fantastic_host::cps::done(|_| async {});
        let paths = Paths::of(state, tmp.clone());
        boot_all(&paths, &[], Some(free_port()), None, false, started, served).await;
        let why = tokio::time::timeout(std::time::Duration::from_secs(60), rx)
            .await
            .expect("started (hang guard)")
            .expect("started once")
            .expect_err("no web runs to set the port on");
        assert!(!why.contains("has no `web` record"), "{why}");
        assert!(why.contains("skipped"), "{why}");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// A bundle whose `boot` refuses.
    struct NoBoot;

    fantastic_kernel::stand_in_verbs!(no_boot_verbs { Boot "boot" {} });

    #[async_trait::async_trait]
    impl fantastic_kernel::bundle::Handler for NoBoot {
        type Call = no_boot_verbs::Call;

        fn name(&self) -> &str {
            "no_boot"
        }

        fn man(&self) -> &'static str {
            "A test stand-in whose `boot` is refused."
        }

        fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
            no_boot_verbs::VERBS
        }

        fn record(&self) -> &'static fantastic_kernel::RecordDecl {
            fantastic_kernel::fixture_record!()
        }

        async fn handle(
            &self,
            _id: &AgentId,
            call: Self::Call,
            _kernel: &Arc<Kernel>,
        ) -> Result<Option<Value>, fantastic_kernel::bundle::BundleError> {
            Ok(match call {
                no_boot_verbs::Call::Boot(_) => Some(json!({"error": "nothing to boot from"})),
                no_boot_verbs::Call::Reflect(_) => None,
            })
        }
    }

    fn no_boot_extra(reg: &mut BundleRegistry) {
        reg.register("no_boot.tools", NoBoot);
    }

    /// A state folder holding `records` (path under it, text), and its [`Paths`].
    fn recorded(tag: &str, records: &[(&str, String)]) -> Paths {
        let tmp = std::env::temp_dir().join(format!("fc-boot-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let state = tmp.join(".fantastic");
        for (at, text) in records {
            let at = state.join(at);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, text).unwrap();
        }
        Paths::of(state, tmp)
    }

    const ROOT_REC: &str =
        "id: kernel_state\nhandler_module: kernel_state.tools\nmemory_store_id: kernel_memory\n";
    const STORE_REC: &str = "id: kernel_memory\nhandler_module: ram_store.tools\n";

    type Served = Result<Option<String>, String>;

    /// [`boot_all`] with no flag: what `started` got, and where what `served` got comes.
    async fn boot_folder(
        paths: &Paths,
        extras: &[crate::Extra],
        canvas: bool,
    ) -> (
        Result<Arc<Host>, String>,
        tokio::sync::oneshot::Receiver<Served>,
    ) {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let started = fantastic_host::cps::done(move |r: Result<Arc<Host>, String>| async move {
            let _ = tx.send(r);
        });
        let (tx, served_rx) = tokio::sync::oneshot::channel();
        let served = fantastic_host::cps::done(
            move |r: Result<Option<crate::kern::web::Urls>, String>| async move {
                let _ = tx.send(r.map(|u| u.map(|u| u.canvas)));
            },
        );
        boot_all(paths, extras, None, None, canvas, started, served).await;
        let r = tokio::time::timeout(Duration::from_secs(60), rx)
            .await
            .expect("started (hang guard)")
            .expect("started once");
        (r, served_rx)
    }

    /// One agent whose boot is refused is a note, and the ones after it still boot.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_agent_that_refuses_to_boot_does_not_stop_the_boot() {
        let k = bootstrap::bootstrap(
            registry_with(std::path::Path::new("."), &[no_boot_extra]),
            BootstrapOptions::in_memory(),
        )
        .expect("boots")
        .kernel;
        let root = k.root().expect("root").id.0.clone();
        for id in ["bad1", "bad2"] {
            fantastic_kernel::test_support::register(
                &k,
                fantastic_kernel::Agent::new(
                    AgentId::from(id),
                    Some("no_boot.tools".to_string()),
                    Some(AgentId::from(root.as_str())),
                    serde_json::Map::new(),
                    std::path::PathBuf::new(),
                    false,
                ),
            );
        }
        let (notes, r) = boot_and_serve(&k, &[root], None).await;
        assert_eq!(
            notes,
            [
                "bad1: boot failed: nothing to boot from",
                "bad2: boot failed: nothing to boot from"
            ]
        );
        assert_eq!(r, Ok(()), "no web in the tree: nothing to follow");
    }

    /// The web host's port is another process's: the kernel starts all the same, and `served`
    /// says why there is no page, with the canvas asked for or not (#1443: the one who asked
    /// decides what a run with no page does).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_web_that_cannot_listen_is_told_and_the_kernel_runs_on() {
        let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = taken.local_addr().unwrap().port();
        for canvas in [true, false] {
            // the web host table is keyed by agent id
            let web = format!("web_taken_{canvas}");
            let paths = recorded(
                &web,
                &[
                    ("agent.yaml", ROOT_REC.to_string()),
                    ("agents/kernel_memory/agent.yaml", STORE_REC.to_string()),
                    (
                        format!("agents/{web}/agent.yaml").as_str(),
                        format!("id: {web}\nhandler_module: web.tools\nport: {port}\n"),
                    ),
                ],
            );
            let (host, served) = boot_folder(&paths, &[], canvas).await;
            let host = host.expect("the kernel is up");
            let served = tokio::time::timeout(Duration::from_secs(60), served)
                .await
                .expect("served (hang guard)")
                .expect("served once");
            let e = served.expect_err("no page");
            assert!(e.starts_with(&format!("{web}: boot failed: ")), "{e}");
            stop(&host.kernel, fantastic_kernel::kernel::INTERACTIVE_QUIET).await;
            let _ = std::fs::remove_dir_all(&paths.work);
        }
    }

    /// A folder the kernel cannot start on is refused with the reason, and nothing is served.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_folder_that_cannot_start_says_why_and_serves_nothing() {
        let root = || ("agent.yaml", ROOT_REC.to_string());
        let store = || ("agents/kernel_memory/agent.yaml", STORE_REC.to_string());
        for (tag, records, says) in [
            ("no-store", vec![root()], "kernel_memory"),
            (
                "bad-fields",
                vec![
                    root(),
                    store(),
                    (
                        crate::boot::seed::PRODUCT_ROOT_FIELDS,
                        "- a list\n".to_string(),
                    ),
                ],
                crate::boot::seed::PRODUCT_ROOT_FIELDS,
            ),
            (
                "refused-fields",
                vec![
                    root(),
                    store(),
                    (
                        crate::boot::seed::PRODUCT_ROOT_FIELDS,
                        "position_creates: [3]\n".to_string(),
                    ),
                ],
                "could not set the root's fields: ",
            ),
        ] {
            let paths = recorded(tag, &records);
            let (host, served) = boot_folder(&paths, &[], false).await;
            let e = host.err().unwrap_or_else(|| panic!("{tag}: it started"));
            assert!(e.contains(says), "{tag}: {e}");
            assert!(served.await.is_err(), "{tag}: `served` never ran");
            let _ = std::fs::remove_dir_all(&paths.work);
        }
    }

    /// #469: a CLI host kernel makes a `ws_bridge` and `forward` reaches an agent on the
    /// other kernel (memory transport). Before the registry held `ws_bridge.tools`,
    /// `boot` and `forward` were refused: "cannot be imported in this runtime".
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_cli_kernel_bridges_to_another_kernel_through_ws_bridge() {
        let (ka, kb) = (host_kernel("host-a"), host_kernel("host-b"));
        let root_a = ka.root().expect("root").id.0.clone();
        let root_b = kb.root().expect("root").id.0.clone();
        let tag = format!("brg469_{}", std::process::id());
        let (a_id, b_id) = (format!("{tag}_a"), format!("{tag}_b"));
        // the agent on the far side; the serving leg holds its line on it
        let made = send(
            &kb,
            "kernel",
            json!({"type": "create_agent", "parent_id": root_b, "id": "far",
                   "handler_module": "ram_store.tools"}),
        )
        .await;
        assert_eq!(made["id"], "far", "{made}");
        fantastic_bridge::inject_pair(&AgentId::from(a_id.as_str()), &AgentId::from(b_id.as_str()));
        let made = send(
            &ka,
            "kernel",
            json!({"type": "create_agent", "parent_id": root_a, "id": a_id,
                   "handler_module": "ws_bridge.tools", "transport": "memory", "peer_id": "B"}),
        )
        .await;
        assert_eq!(made["id"], json!(a_id), "{made}");
        let made = send(
            &kb,
            "kernel",
            json!({"type": "create_agent", "parent_id": root_b, "id": b_id,
                   "handler_module": "ws_bridge.tools", "transport": "memory", "peer_id": "A",
                   "can": {"far": {"call": ["*"]}}}),
        )
        .await;
        assert_eq!(made["id"], json!(b_id), "{made}");
        for (k, id) in [(&ka, &a_id), (&kb, &b_id)] {
            let r = send(k, id, json!({"type": "boot"})).await;
            assert!(
                r["booted"] == json!(true) || r["already"] == json!(true),
                "{r}"
            );
        }
        let r = send(
            &ka,
            &a_id,
            json!({"type": "forward", "target": "far", "payload": {"type": "reflect"}}),
        )
        .await;
        assert_eq!(r["id"], "far", "forward reached the far agent: {r}");
    }

    #[test]
    #[cfg(all(
        feature = "vllm",
        feature = "anthropic",
        feature = "ollama",
        feature = "responses"
    ))]
    fn the_default_build_links_the_four_ai_backends() {
        let reg = registry_with(std::path::Path::new("."), &[]);
        for m in [
            "vllm_backend.tools",
            "anthropic_backend.tools",
            "ollama_backend.tools",
            "responses_backend.tools",
        ] {
            assert!(reg.get(m).is_some(), "{m} must be in the default build");
        }
    }

    /// #507: a `scheduler.tools` agent made through `create_agent` answers its verbs
    /// (before the registry held it: "No module named 'scheduler'").
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_scheduler_agent_answers_schedule_and_unschedule() {
        // a schedule persists through the root loader: a disk kernel whose store is
        // the file_bridge on `.fantastic`
        let dir = std::env::temp_dir().join(format!("fc-sched507-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let k = bootstrap::bootstrap(
            registry_with(&dir, &[]),
            BootstrapOptions::one_shot(dir.join(".fantastic"), &dir),
        )
        .expect("boots")
        .kernel;
        let root = k.root().expect("root").id.0.clone();
        let store = send(
            &k,
            "kernel",
            json!({"type": "create_agent", "parent_id": root, "id": "store",
                   "handler_module": "file_bridge.tools", "root": ".fantastic",
                   "allow": ["."]}),
        )
        .await;
        assert_eq!(store["id"], "store", "{store}");
        let named = send(
            &k,
            "kernel",
            json!({"type": "update_agent", "id": root, "store_id": "store"}),
        )
        .await;
        assert!(named.get("error").is_none(), "{named}");
        send(&k, "kernel", json!({"type": "boot"})).await;
        let made = send(
            &k,
            "kernel",
            json!({"type": "create_agent", "parent_id": root, "id": "sched507",
                   "handler_module": "scheduler.tools"}),
        )
        .await;
        assert_eq!(made["id"], "sched507", "{made}");
        let r = send(
            &k,
            "sched507",
            json!({"type": "schedule", "target": "kernel", "payload": {"type": "reflect"}, "interval_seconds": 3600}),
        )
        .await;
        let sid = r["schedule_id"]
            .as_str()
            .unwrap_or_else(|| panic!("schedule replied: {r}"))
            .to_string();
        let r = send(
            &k,
            "sched507",
            json!({"type": "unschedule", "schedule_id": sid}),
        )
        .await;
        assert_eq!(r["removed"], json!(true), "{r}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A bundle whose `hang` call never answers: an in-flight call at the stop.
    struct StopHang;

    const HANG: &str = "stop_hang.tools";

    static ENTERED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    fantastic_kernel::stand_in_verbs!(hang_verbs { Hang "hang" {} });

    #[async_trait::async_trait]
    impl fantastic_kernel::bundle::Handler for StopHang {
        type Call = hang_verbs::Call;

        fn name(&self) -> &str {
            "stop_hang"
        }

        fn man(&self) -> &'static str {
            "A test stand-in whose `hang` never answers."
        }

        fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
            hang_verbs::VERBS
        }

        fn record(&self) -> &'static fantastic_kernel::RecordDecl {
            fantastic_kernel::fixture_record!()
        }

        async fn handle(
            &self,
            _id: &AgentId,
            call: Self::Call,
            _kernel: &Arc<Kernel>,
        ) -> Result<Option<Value>, fantastic_kernel::bundle::BundleError> {
            if let hang_verbs::Call::Hang(_) = call {
                ENTERED.store(true, std::sync::atomic::Ordering::SeqCst);
                std::future::pending::<()>().await;
            }
            Ok(None)
        }
    }

    fn hang_extra(reg: &mut BundleRegistry) {
        reg.register(HANG, StopHang);
    }

    /// A temp project with the lock held.
    fn locked_dir(name: &str) -> std::path::PathBuf {
        let tmp = std::env::temp_dir().join(format!("fc-stop-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join(".fantastic")).expect("dirs");
        fantastic_kernel::lock::acquire(&tmp.join(".fantastic")).expect("lock");
        tmp
    }

    fn assert_released(tmp: &std::path::Path) {
        assert!(
            !tmp.join(".fantastic/lock.yaml").exists(),
            "the lock file is gone"
        );
        assert!(
            fantastic_kernel::lock::held(&tmp.join(".fantastic"))
                .unwrap()
                .is_none(),
            "the lock is released"
        );
    }

    #[test]
    fn stop_grace_is_the_kernels_whole_stop_budget() {
        assert_eq!(STOP_GRACE, Duration::from_secs(120));
    }

    /// #1153: a second signal HURRIES the stop (it does not cut it): the call in flight is
    /// cancelled and settled, and its dead letter is still flushed.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_second_signal_hurries_a_stop_with_a_call_in_flight_and_it_ends_clean() {
        let tmp = std::env::temp_dir().join(format!("fc-stop-clean-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).expect("dir");
        let k = bootstrap::bootstrap(
            registry_with(std::path::Path::new("."), &[hang_extra]),
            BootstrapOptions::in_memory(),
        )
        .expect("boots")
        .kernel;
        let root = k.root().expect("root").id.clone();
        let made = send(&k, "kernel", json!({"type": "create_agent", "parent_id": root, "id": "hang562", "handler_module": HANG})).await;
        assert_eq!(made["id"], "hang562", "{made}");
        let k2 = k.clone();
        tokio::spawn(async move {
            fantastic_kernel::test_support::send_settled(
                &k2,
                vec![Item::new("hang562", json!({"type": "hang"}))],
            )
            .await;
        });
        for _ in 0..250 {
            if ENTERED.load(std::sync::atomic::Ordering::SeqCst) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            ENTERED.load(std::sync::atomic::Ordering::SeqCst),
            "the call is in flight"
        );
        // the stop waits for the call (the full quiesce limit); a second signal, here 1.5 s
        // in, ends the wait, and what remains is cancelled and settled
        let t0 = std::time::Instant::now();
        let out = stop_bounded(
            &k,
            k.shutdown(),
            tokio::time::sleep(Duration::from_millis(1500)),
            STOP_GRACE,
            &tmp.join(".fantastic"),
        )
        .await;
        let dt = t0.elapsed();
        assert_eq!(out, Stopped::Clean);
        assert!(
            dt >= Duration::from_millis(1400),
            "the call was waited for, not cancelled at once: {dt:?}"
        );
        assert!(dt < STOP_GRACE, "inside the grace: {dt:?}");
        let led = send(&k, "kernel", json!({"type": "ledger"})).await;
        let rows = led["executions"]
            .as_array()
            .unwrap_or_else(|| panic!("ledger: {led}"));
        let row = rows
            .iter()
            .find(|r| r["target"] == "hang562" && r["status"] == "cancelled")
            .unwrap_or_else(|| panic!("a cancelled hang562 execution: {led}"));
        assert_ne!(
            row["acked"],
            json!(true),
            "the dead letter is unacked: {row}"
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn a_hang_past_the_grace_is_cut_with_the_lock_released() {
        let tmp = locked_dir("cut");
        let t0 = std::time::Instant::now();
        let out = stop_bounded(
            &Kernel::new(),
            std::future::pending(),
            std::future::pending(),
            Duration::from_millis(300),
            &tmp.join(".fantastic"),
        )
        .await;
        let dt = t0.elapsed();
        assert_eq!(out, Stopped::Cut);
        assert!(
            dt >= Duration::from_millis(300) && dt < Duration::from_secs(2),
            "{dt:?}"
        );
        assert_released(&tmp);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// #1153: a second signal hurries, it never cuts: a stop it cannot hurry (a real hang)
    /// is cut at the grace, not at the signal.
    #[tokio::test]
    async fn a_second_signal_does_not_cut_the_stop() {
        let tmp = locked_dir("second");
        let k = Kernel::new();
        let t0 = std::time::Instant::now();
        let out = stop_bounded(
            &k,
            std::future::pending(),
            std::future::ready(()),
            Duration::from_millis(300),
            &tmp.join(".fantastic"),
        )
        .await;
        assert_eq!(out, Stopped::Cut);
        assert!(
            t0.elapsed() >= Duration::from_millis(300),
            "cut at the grace, not at the signal"
        );
        assert_released(&tmp);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    // Every key in the resource file of each crate behind the stock bundles names a
    // node of one of the verb or record schemas declared with it (#760).
    #[test]
    fn every_schema_text_reaches_a_schema() {
        use fantastic_kernel::declared;
        let reg = registry_with(std::path::Path::new("."), &[]);
        let bundles: Vec<_> = reg.catalog().map(|(_, b)| b.clone()).collect();
        let unused = fantastic_kernel::verbs::unused_texts(
            bundles
                .iter()
                .flat_map(|b| b.verbs().iter())
                // a file view's own verbs (a record's dynamic verbs, #1125)
                .chain(fantastic_file::VIEW_VERBS.iter())
                // the MCP tools, declared like verbs
                .chain([
                    &fantastic_web_mcp::verbs::REFLECT_TOOL,
                    &fantastic_web_mcp::verbs::SEND_TOOL,
                ])
                .chain(declared::kernel::VERBS)
                .chain(declared::common::VERBS),
            bundles
                .iter()
                .map(|b| b.record())
                .chain([&declared::record::RECORD, &declared::bare_record::RECORD])
                // the ai_core records its agents' readers take their defaults from
                .chain([
                    &fantastic_ai::record::ai::RECORD,
                    &fantastic_ai::record::image_caps::RECORD,
                    &fantastic_ai::record::clock::RECORD,
                ]),
        );
        assert!(
            unused.is_empty(),
            "resource keys no schema uses: {unused:?}"
        );
    }
}

/// `--port` / `--host` land on the `web` record before its listener boots ([`web_patch`],
/// [`set_web_fields`]): ONE call, whose settle runs the continuation (#920: nothing waits);
/// a value already held is not written again; a refused write is a note. `--host` writes the
/// listener's `bind`, and its identity `host` only for a concrete address: a wildcard
/// publish keeps the loopback identity the guard judges by.
#[cfg(test)]
mod web_fields_tests {
    use super::*;
    use crate::kern::web::canvas_tree_tests::harness;

    fn field_of(h: &Host, id: &str, key: &str) -> Option<Value> {
        h.kernel
            .resolve_target(id)
            .and_then(|a| a.record().meta.get(key).cloned())
    }

    /// The fields `port` / `bind` ask for, written; the note the write's settle hands on.
    async fn write(h: &Host, id: &str, port: Option<u16>, bind: Option<&str>) -> Option<String> {
        let id = AgentId::from(id);
        let patch = web_patch(&h.kernel, &id, port, bind);
        let (tx, rx) = tokio::sync::oneshot::channel();
        set_web_fields(
            &h.kernel,
            &id,
            patch,
            fantastic_host::cps::done(move |note: Option<String>| async move {
                let _ = tx.send(note);
            }),
        )
        .await;
        tokio::time::timeout(std::time::Duration::from_secs(30), rx)
            .await
            .expect("settled (hang guard)")
            .expect("once")
    }

    fn with_web(name: &str) -> (std::path::PathBuf, Host) {
        let dir = std::env::temp_dir().join(format!("fc-web-fields-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let h = harness(&dir);
        (dir, h)
    }

    async fn make(h: &Host) {
        fantastic_host::cps::op(
            h,
            "kernel",
            json!({"type": "create_agent", "parent_id": "kernel", "id": "web",
                "handler_module": fantastic_core::HANDLER_MODULE, "port": 8088}),
        )
        .await;
    }

    #[tokio::test]
    async fn a_port_and_a_lan_host_land_once_and_a_held_one_is_not_written_again() {
        let (dir, h) = with_web("lan");
        make(&h).await;
        assert_eq!(
            write(&h, "web", Some(9001), Some("192.168.1.5")).await,
            None
        );
        assert_eq!(field_of(&h, "web", "port"), Some(json!(9001)));
        assert_eq!(field_of(&h, "web", "bind"), Some(json!("192.168.1.5")));
        assert_eq!(field_of(&h, "web", "host"), Some(json!("192.168.1.5")));
        // the same flags again: all held, so nothing is asked
        assert!(web_patch(
            &h.kernel,
            &AgentId::from("web"),
            Some(9001),
            Some("192.168.1.5")
        )
        .is_empty());
        // nothing to write: the continuation runs at once, with no note
        assert_eq!(
            write(&h, "web", Some(9001), Some("192.168.1.5")).await,
            None
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_wildcard_bind_leaves_the_guard_identity_unset() {
        let (dir, h) = with_web("wild");
        make(&h).await;
        assert_eq!(write(&h, "web", None, Some("0.0.0.0")).await, None);
        assert_eq!(field_of(&h, "web", "bind"), Some(json!("0.0.0.0")));
        assert_eq!(field_of(&h, "web", "host"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_wildcard_over_a_lan_bind_resets_the_guard_identity_to_loopback() {
        let (dir, h) = with_web("reset");
        make(&h).await;
        // `--host 192.168.1.5` records both the listener and the guard's identity
        assert_eq!(write(&h, "web", None, Some("192.168.1.5")).await, None);
        assert_eq!(field_of(&h, "web", "host"), Some(json!("192.168.1.5")));
        // `--host 0.0.0.0` then moves the listener only: the identity must not stay on the LAN
        // address (the guard would refuse the `localhost:<port>` the canvas URL names)
        assert_eq!(write(&h, "web", None, Some("0.0.0.0")).await, None);
        assert_eq!(field_of(&h, "web", "bind"), Some(json!("0.0.0.0")));
        assert_eq!(field_of(&h, "web", "host"), Some(json!("127.0.0.1")));
        // and a wildcard again over the loopback identity asks for nothing
        assert!(web_patch(&h.kernel, &AgentId::from("web"), None, Some("0.0.0.0")).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_refused_write_is_a_note_and_the_boot_goes_on() {
        let (dir, h) = with_web("refused");
        // no such agent: the update is refused, and the refusal is said, with the values
        let note = write(&h, "nobody", None, Some("0.0.0.0"))
            .await
            .expect("a note");
        assert!(
            note.starts_with("nobody: --port/--host {\"bind\":\"0.0.0.0\"} not set: "),
            "{note}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// THE CALLS (#795): `then` runs with the settle, or — exactly once — with the launch's
/// refusal; nothing waits for it.
#[cfg(test)]
mod call_tests {
    use super::*;
    use crate::kern::web::canvas_tree_tests::harness;
    use fantastic_host::cps;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("fc-host-calls-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[tokio::test]
    async fn the_continuation_gets_the_settle_of_the_call() {
        let dir = scratch("settle");
        let h = harness(&dir);
        let ran = Arc::new(AtomicUsize::new(0));
        let n = Arc::clone(&ran);
        let out = cps::run(|d| {
            h.operator_then(
                "kernel",
                json!({"type": "reflect", "tree": "none"}),
                move |o| async move {
                    n.fetch_add(1, Ordering::SeqCst);
                    d(o).await;
                },
            )
        })
        .await;
        assert_eq!(
            out.status,
            fantastic_kernel::Status::Completed,
            "{:?}",
            out.result
        );
        assert!(out.result.get("error").is_none(), "{:?}", out.result);
        assert_eq!(ran.load(Ordering::SeqCst), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_launch_refusal_reaches_the_same_continuation_once() {
        let dir = scratch("refused");
        let h = harness(&dir);
        let ran = Arc::new(AtomicUsize::new(0));
        let n = Arc::clone(&ran);
        let out = cps::run(|d| {
            h.operator_then("nobody", json!({"type": "reflect"}), move |o| async move {
                n.fetch_add(1, Ordering::SeqCst);
                d(o).await;
            })
        })
        .await;
        assert!(
            fantastic_kernel::is_refused(&out.result),
            "{:?}",
            out.result
        );
        assert_eq!(ran.load(Ordering::SeqCst), 1, "the continuation ran once");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn an_asker_call_with_no_asker_is_refused_at_launch_and_the_continuation_still_runs() {
        let dir = scratch("asker");
        let h = harness(&dir);
        let out = cps::asker_op(
            &h,
            &None,
            "kernel",
            json!({"type": "reflect", "tree": "none"}),
        )
        .await;
        assert!(
            fantastic_kernel::is_refused(&out.result),
            "{:?}",
            out.result
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_secret_call_marks_its_value_in_the_rows() {
        let dir = scratch("secret");
        let h = harness(&dir);
        let out = cps::run(|d| {
            h.operator_secret_then(
                "kernel",
                json!({"type": "reflect", "tree": "none", "probe": "s3cr3t"}),
                &["probe"],
                move |o| async move { d(o).await },
            )
        })
        .await;
        // the verb refuses the unknown argument; the value is in no row either way
        assert!(
            fantastic_kernel::is_refused(&out.result),
            "{:?}",
            out.result
        );
        let rows = serde_json::to_string(&h.kernel.rows.all()).unwrap();
        assert!(!rows.contains("s3cr3t"), "a marked value shows in no row");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
