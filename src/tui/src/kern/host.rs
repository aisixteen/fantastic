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
//! the work in the continuation that runs with the settle (#795, `kern/cps`). A call
//! made inside a bundle's handler is that agent's ([`Host::agent_then`]) or its
//! asker's ([`Host::asker_then`]). THE ONE EXCEPTION is the kernel's own lifecycle: the
//! boot's fields set before the listeners boot (`set_web_field`, the root's fields) go
//! through `Kernel::lifecycle_call` (Q2, the lifecycle boundary): calls like any, whose
//! settle the shell's boot — a sequence it runs in order, no agent — knows before it
//! goes on.

use std::sync::Arc;
use std::time::Duration;

/// The whole budget of a signal stop: the kernel's quiet window
/// (`QUIET_TIMEOUT`, 10 s) plus 5 s for what runs after it (cancel, the last
/// rows flushed, the teardown walk). A clean stop finishes inside it; only a
/// real hang is cut at it (#562). No page writes records, so nothing stops
/// before the drain.
pub(crate) const STOP_GRACE: Duration = Duration::from_secs(15);

use fantastic_kernel::{
    bootstrap::{self, BootstrapOptions},
    AgentId, BundleRegistry, Item, Kernel, Outcome,
};
use serde_json::{json, Value};

use crate::env::{ClientCfg, Paths};
use crate::kern::cps::Done;
use crate::kern::model::{AgentId as MyId, KernelErr, Record, Row, RowsAfter, Task, TreeNode};

/// The ledger cap: calls kept before the kernel prunes its store (owner 2026-10-09).
pub const LEDGER_CAP: usize = 100_000;


/// The kernel, plus who this terminal is when it speaks. Cheap to clone: a flow's
/// continuations each hold one.
#[derive(Clone)]
pub struct Host {
    pub kernel: Arc<Kernel>,
    pub cfg: ClientCfg,
    /// The root's id as the kernel reports it — `core` on rust, and DISCOVERED
    /// rather than assumed, because the same shell should not lie on a runtime
    /// whose root is named something else.
    pub root: MyId,
}

/// One agent's rows being read ([`Host::rows`]): the pages merged so far, and where
/// the next read goes on from.
struct RowsRead {
    host: Host,
    agent: String,
    after: RowsAfter,
    store: String,
    by: std::collections::BTreeMap<i64, Value>,
    loaded: Option<bool>,
    next: RowsAfter,
}

/// What [`Host::rows`] delivers: the rows, whether an AI agent holds its history, and
/// the cursor the next read of the agent goes on from.
pub type RowsGot = (Vec<Row>, Option<bool>, RowsAfter);

impl RowsRead {
    /// The agent's own `rows` from `cursor`; its settle merges the page and asks for the
    /// next one, or reads the store.
    fn page(self, cursor: Option<i64>, done: Done<RowsGot>) -> futures_util::future::BoxFuture<'static, ()> {
        Box::pin(async move {
            let mut q = json!({"type": "rows"});
            if let Some(a) = cursor {
                q["after"] = json!(a);
            }
            let host = self.host.clone();
            let agent = self.agent.clone();
            host.operator_then(&agent, q, move |out| async move {
                let mut st = self;
                let page = out.result;
                st.loaded = page.get("loaded").and_then(Value::as_bool).or(st.loaded);
                if st.loaded == Some(false) {
                    // it holds no history: its next read takes all it holds then
                    st.next.own = None;
                }
                for mut r in page["rows"].as_array().cloned().unwrap_or_default() {
                    if r.get("agent").is_none() {
                        r["agent"] = json!(st.agent);
                    }
                    if let Some(id) = r.get("id").and_then(Value::as_i64) {
                        // the page's order is the agent's: its last row is where the next read goes on
                        st.next.own = Some(id);
                        st.by.insert(id, r);
                    }
                }
                match page.get("next").and_then(Value::as_i64) {
                    Some(n) if Some(n) != cursor => RowsRead::page(st, Some(n), done).await,
                    _ => RowsRead::store(st, done).await,
                }
            })
            .await;
        })
    }

    /// The kernel's execution rows about the agent: the store's, then the RAM ones.
    fn store(self, done: Done<RowsGot>) -> futures_util::future::BoxFuture<'static, ()> {
        Box::pin(async move {
            let mut q = json!({"type": "read", "match": {"agent": self.agent}});
            if let Some(a) = self.after.exec {
                q["after"] = json!(a);
            }
            let host = self.host.clone();
            let store = self.store.clone();
            host.operator_then(&store, q, move |out| async move {
                let mut st = self;
                let exec = out.result;
                let ram = st.host.kernel.rows.all().into_iter().map(Value::Object);
                for r in exec["rows"].as_array().cloned().unwrap_or_default().into_iter().chain(ram) {
                    if r.get("agent").and_then(Value::as_str) != Some(st.agent.as_str()) {
                        continue;
                    }
                    if let Some(id) = r.get("id").and_then(Value::as_i64) {
                        if st.after.exec.is_some_and(|a| id <= a) {
                            continue;
                        }
                        st.next.exec = st.next.exec.max(Some(id));
                        st.by.insert(id, r);
                    }
                }
                let rows = st.by.into_values().filter_map(|v| serde_json::from_value(v).ok()).collect();
                done((rows, st.loaded, st.next)).await;
            })
            .await;
        })
    }
}

/// Every bundle this shell's roster can name. Deliberately short: the set of
/// agents is the user's to grow, and registering a bundle nobody declared only
/// widens what a stray record could become. `extras` (an embedding binary's
/// own bundles, #248; `main_with`'s for the `fantastic` binary) run AFTER the stock set.
fn registry_with(state: &std::path::Path, extras: &[crate::Extra]) -> BundleRegistry {
    let mut reg = BundleRegistry::new();
    // THE ROOT. Its handler is the durable-state loader; see the module header.
    reg.register(fantastic_core::HANDLER_MODULE, fantastic_core::KernelStateBundle::default());
    // The one disk surface. Clamped to its declared root; a path outside is
    // refused rather than normalised.
    reg.register("file_bridge.tools", fantastic_file::FileBundle::default());
    // THE TWO MEMORY STORES (owner 2026-10-09): the KERNEL'S execution rows
    // (call / settle / task / ack / flush) in RAM — the root's `kernel_memory`,
    // a ram_store, so a keystroke never touches disk — and every AI agent's
    // conversation in ONE shared SQLite file (`memory`) that survives the process.
    reg.register(fantastic_ram_store::HANDLER_MODULE, fantastic_ram_store::RamStoreBundle::default());
    // THE SCHEDULER (#507): `scheduler.tools` runs a call on an interval, as itself.
    reg.register(fantastic_scheduler::HANDLER_MODULE, fantastic_scheduler::SchedulerBundle);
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
    reg.register(fantastic_bridge::WS_HANDLER_MODULE, fantastic_bridge::WsBridgeBundle);
    reg.register(fantastic_bridge::RELAY_HANDLER_MODULE, fantastic_bridge::RelayConnectorBundle);
    // THE HUMAN, as an agent. This is the id the terminal acts as, so every act
    // carries a ledger row naming a person instead of an operator injection.
    reg.register(fantastic_user::HANDLER_MODULE, fantastic_user::UserBundle);
    // THE MCP LEG — a bundle from outside the kernel tree; its record is the
    // blueprint's (`web/mcp`).
    reg.register(fantastic_web_mcp::HANDLER_MODULE, fantastic_web_mcp::WebMcpBundle);
    // THE USER'S HOME (`home`): the saved set-ups, keys and stored fantastic
    // locations in the user's home. Its directory and "here" (this fantastic's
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
    reg.register(fantastic_canvas_page::HANDLER_MODULE, fantastic_canvas_page::CanvasPageBundle);
    reg.register(fantastic_web_ws::HANDLER_MODULE, fantastic_web_ws::WebWsBundle);
    // THE SIDEBAR (#871): the left column, a container of its children — the kernel list
    // (`kern/kernels`) above the agent list (`kern/agents`), each with its own views.
    reg.register(fantastic_sidebar::HANDLER_MODULE, fantastic_sidebar::SidebarBundle);
    reg.register(fantastic_kernels::HANDLER_MODULE, fantastic_kernels::KernelsBundle);
    reg.register(fantastic_agents::HANDLER_MODULE, fantastic_agents::AgentsBundle);
    // THE CANVAS, host side: its node `canvas_root` — creates and deletes its
    // the cells' backends and spawns AI cells from the user's
    // saved set-ups (`kern/backend`).
    reg.register(crate::kern::backend::HANDLER_MODULE, crate::kern::backend::BackendBundle);
    // KEYS: the credential store (`kern/keys`) — every provider key, by ref.
    reg.register(fantastic_credential_store::HANDLER_MODULE, fantastic_credential_store::CredentialStoreBundle::default());
    // Apple's on-device model: linked by `--features foundation-models`.
    #[cfg(feature = "foundation-models")]
    reg.register(
        fantastic_foundation_models_backend::HANDLER_MODULE,
        fantastic_foundation_models_backend::FoundationModelsBackendBundle::system(),
    );
    // PYTHON CODE AS AN AGENT (`py_agent.tools`): the agent's own record names its
    // program (`command`, `verbs`, `renderer`, `folder`).
    reg.register(fantastic_py_agent::HANDLER_MODULE, fantastic_py_agent::PyAgentBundle);
    reg.register(fantastic_mcp_client::HANDLER_MODULE, fantastic_mcp_client::McpClientBundle::default());
    // The AI agent apart from any provider (`ai_chat.tools`): it completes through
    // the provider agent its record names (`provider_id`). Always linked.
    reg.register(fantastic_ai_core::chat_bundle::HANDLER_MODULE, fantastic_ai_core::chat_bundle::AiChatBundle);
    // The vLLM backend: linked by default (feature `vllm`).
    #[cfg(feature = "vllm")]
    reg.register(fantastic_vllm_backend::HANDLER_MODULE, fantastic_vllm_backend::VllmBundle);
    // The Anthropic Messages backend: linked by default (feature `anthropic`).
    #[cfg(feature = "anthropic")]
    reg.register(fantastic_anthropic_backend::HANDLER_MODULE, fantastic_anthropic_backend::AnthropicBundle);
    // The Ollama backend: linked by default (feature `ollama`).
    #[cfg(feature = "ollama")]
    reg.register(fantastic_ollama_backend::HANDLER_MODULE, fantastic_ollama_backend::OllamaBackendBundle);
    // The OpenAI-compatible backend: linked by default (feature `openai`).
    #[cfg(feature = "openai")]
    reg.register(fantastic_openai_backend::HANDLER_MODULE, fantastic_openai_backend::OpenAiBackendBundle);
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

/// Set `web`'s record field `key` (named `flag` in a note) before its listener boots.
/// A value the record already holds is left alone; a refused one is a note, and
/// the boot goes on with the recorded value.
async fn set_web_field(kernel: &Arc<Kernel>, id: &AgentId, key: &str, flag: &str, value: Value, notes: &mut Vec<String>) {
    let had = kernel.resolve_target(id.as_str()).and_then(|a| a.record().meta.get(key).cloned());
    if had.as_ref() == Some(&value) {
        return;
    }
    let mut update = json!({"type": "update_agent", "id": id.0});
    update[key] = value.clone();
    // THE SHELL'S BOOT (Q2, the lifecycle boundary): the listener boots on the value set here
    let r = kernel.lifecycle_call(Item::new(AgentId::from("kernel"), update)).await.result;
    if let Some(err) = r.get("error").and_then(Value::as_str) {
        notes.push(format!("{id}: {flag} {value} not set: {err}"));
    }
}

/// `--host ADDR` on `web`: the listener's `bind` is ADDR. The guard's identity (`host`) is
/// ADDR too, unless ADDR is a wildcard, which a browser cannot dial: the record keeps its
/// loopback identity, so `localhost:<port>` is the address the guard admits (see `web.rs`).
/// A wildcard over a recorded concrete `host` (an earlier LAN bind) resets it to loopback,
/// so the guard never judges by an address the listener no longer names.
async fn set_web_bind(kernel: &Arc<Kernel>, id: &AgentId, addr: &str, notes: &mut Vec<String>) {
    set_web_field(kernel, id, "bind", "--host", json!(addr), notes).await;
    if !crate::kern::web::is_wildcard(addr) {
        set_web_field(kernel, id, "host", "--host", json!(addr), notes).await;
    } else if kernel.resolve_target(id.as_str()).is_some_and(|a| a.record().meta.contains_key("host")) {
        set_web_field(kernel, id, "host", "--host", json!("127.0.0.1"), notes).await;
    }
}

/// The web host the root names (`web_id`), when it is in the tree.
pub(crate) fn web_id(kernel: &Kernel) -> Option<String> {
    let id = kernel.root()?.record().meta.get("web_id")?.as_str()?.to_string();
    kernel.exists(&id).then_some(id)
}

/// The agents a sidebar draws (`parts`, on every record that names them): booted first.
fn parts_of(kernel: &Kernel) -> Vec<String> {
    kernel
        .agent_ids()
        .into_iter()
        .filter_map(|id| kernel.resolve_target(id.as_str()))
        .flat_map(|a| a.record().meta.get("parts").and_then(Value::as_array).cloned().unwrap_or_default())
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect()
}

/// The order the shell boots the tree in: the sidebar's parts first, the agent and kernel
/// lists (their boot taps the kernel's state stream, so a chat's status said at its own boot
/// — `paused` from its store — is one they see), then everyone else in registration order.
pub(crate) fn boot_order(kernel: &Kernel) -> Vec<AgentId> {
    let parts = parts_of(kernel);
    let (mut first, rest): (Vec<AgentId>, Vec<AgentId>) = kernel.agent_ids().into_iter().partition(|id| parts.contains(&id.0));
    first.extend(rest);
    first
}

/// Boot every agent the kernel's start did not (`done`), in [`boot_order`]. A recorded
/// `web` host boots too, in every mode: it is the one HTTP/WS listener, and every agent with
/// a route reuses it. `web_port`/`web_bind` (`--port`/`--host`) are set on it before
/// it listens; a `web` with neither the flag nor a recorded port is asked for port `0`: it binds
/// the port the OS gives and records it itself before its boot settles, which this awaits as any call. A tree with no `web` record binds no port. A failure is a note, and the boot
/// goes on.
async fn boot_the_rest(kernel: &Arc<Kernel>, done: &[String], web_port: Option<u16>, web_bind: Option<&str>) -> Vec<String> {
    let mut notes = Vec::new();
    // the web host the root names (`web_id`)
    let web = web_id(kernel);
    for id in boot_order(kernel) {
        if done.contains(&id.0) {
            continue;
        }
        let declares_boot = kernel.advertises(&id, "boot").await;
        if web.as_deref() == Some(id.as_str()) {
            // No `--port` and none recorded (a `web` seeded without one): the web binds port 0
            // itself and writes the port it got to its own record, before its boot settles;
            // later runs reuse it.
            let recorded = kernel.resolve_target(id.as_str())
                .is_some_and(|a| a.record().meta.get("port").and_then(Value::as_u64).is_some_and(|p| p > 0));
            let picked = match (web_port, recorded) {
                (None, false) => Some(0),
                _ => web_port,
            };
            if let Some(p) = picked {
                set_web_field(kernel, &id, "port", "--port", json!(p), &mut notes).await;
            }
            if let Some(addr) = web_bind {
                set_web_bind(kernel, &id, addr, &mut notes).await;
            }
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
        // the web host boots as a CALL whose settle comes once it serves and has recorded the
        // port it bound (a lifecycle announce answers at once, before the listener binds)
        let out = if web.as_deref() == Some(id.as_str()) {
            kernel.lifecycle_call(Item::new(id.clone(), json!({"type": "boot"}))).await
        } else {
            let Some(out) = kernel.announce(&agent, json!({"type": "boot"})).await else {
                continue;
            };
            out
        };
        let reply = out.result;
        if let Some(err) = reply.get("error").and_then(Value::as_str) {
            notes.push(format!("{id}: boot failed: {err}"));
        }
    }
    notes
}

impl Host {
    /// Boot over `paths.store` (the state) and `paths.work`, with the stock bundles plus `extras`. Acquires the directory
    /// lock, so a second shell in the same directory fails here rather than corrupting the
    /// store.
    ///
    /// `web_port`: `--port` — a recorded `web` on another port is set to it
    /// BEFORE its listener boots (nothing runs here yet, so it is the user's to
    /// overwrite). `web_bind`: `--host`, set on the record the same way.
    pub async fn boot(
        paths: &Paths,
        extras: &[crate::Extra],
        web_port: Option<u16>,
        web_bind: Option<String>,
    ) -> Result<Self, KernelErr> {
        let booted = bootstrap::bootstrap(
            registry_with(&paths.store, extras),
            BootstrapOptions::daemon(&paths.store, &paths.work),
        )
        .map_err(|e| KernelErr::Boot(format!("{e}")))?;
        let kernel = Arc::clone(&booted.kernel);
        // THE LEDGER CAP (owner 2026-10-09): 100 000 calls; past it the kernel
        // prunes its store to 90% — oldest settled first, unnamed before named,
        // never in-flight work or unacked dead letters. In-proc, the cap is
        // this shell's to set (the headless kernel binary parses `--ledger-cap`).
        kernel.set_ledger_cap(Some(LEDGER_CAP));
        let root = kernel
            .root()
            .map(|r| r.id.0.clone())
            .ok_or_else(|| KernelErr::Boot("the kernel booted with no root".into()))?;

        // The blueprint's root fields, each only while the root lacks it.
        let mut patch = serde_json::Map::new();
        {
            let r = kernel.root().expect("root checked above");
            let meta = r.record().meta;
            for (k, v) in crate::boot::seed::root_fields().map_err(KernelErr::Boot)? {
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
        if !patch.is_empty() {
            let mut p = json!({"type": "update_agent", "id": root});
            for (k, v) in patch {
                p[k] = v;
            }
            // THE SHELL'S BOOT (Q2, the lifecycle boundary): the start below reads these
            let r = kernel.lifecycle_call(Item::new(AgentId::from("kernel"), p)).await.result;
            if let Some(e) = r.get("error").and_then(Value::as_str) {
                return Err(KernelErr::Boot(format!("could not set the root's fields: {e}")));
            }
        }

        // THE KERNEL'S START: root, then its memory store, then the flusher.
        let started = kernel.start(false).await;
        if started.get("started") != Some(&json!(true)) {
            let why = started.get("error").and_then(Value::as_str).unwrap_or("kernel_start refused");
            let hint = started.get("hint").and_then(Value::as_str).map(|h| format!(" — {h}")).unwrap_or_default();
            return Err(KernelErr::Boot(format!("{why}{hint}")));
        }
        let done: Vec<String> = serde_json::from_value(started["booted"].clone()).unwrap_or_default();

        // Everyone else: the agent and kernel lists, then the rest in registration order. A failure is logged and
        // skipped: one bundle refusing must not take the shell down with it.
        let mut notes = boot_the_rest(&kernel, &done, web_port, web_bind.as_deref()).await;

        let host = Self {
            kernel,
            cfg: ClientCfg::here(),
            root,
        };
        // THE PROJECT'S SYSTEM BLOCK: `prompt.md` in the state folder, its file
        // written when missing, read by every AI through its view (`kern/prompt`).
        // What the steps below call (#795) says its trouble when the call settles:
        // boot waits for none of it.
        if let Err(e) = crate::kern::prompt::ensure(&host).await {
            notes.push(e);
        }
        // THE PROJECT'S `.mcp.json`: written by the `mcp` leg's boot, through its
        // bridge (`kern/mcp_config`) — its write error, if any
        crate::kern::mcp_config::check(&host, crate::kern::cps::done(|r: Result<(), String>| async move {
            if let Err(e) = r {
                tracing::warn!("{e}");
            }
        }))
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
        // Every credential store's backend, as the user's key mode says (none until chosen).
        crate::kern::keys::ensure_stores(&host, crate::kern::cps::done(|r: Result<(), String>| async move {
            if let Err(e) = r {
                tracing::warn!("{e}");
            }
        }))
        .await;
        Ok(host)
    }

    /// The KERNEL'S store — the one the root names in `memory_store_id` (a
    /// ram_store): its execution rows live there, for this run only.
    pub fn kernel_store(&self) -> Result<String, String> {
        self.kernel
            .root()
            .and_then(|r| r.record().meta.get("memory_store_id")?.as_str().map(str::to_string))
            .ok_or_else(|| "the root names no `memory_store_id`".to_string())
    }

    /// The call an agent's ratatui view makes when this shell shows it (`subscribe`): the
    /// agent's own `watch` of its rows, for the chat. Asked of the kernel's gated `renderer`
    /// verb as the operator, like the page does; `then` runs once with `None` when the agent
    /// ships no view, the view does not parse, or it subscribes to nothing.
    pub async fn subscribe_then<F, Fut>(&self, agent: &str, then: F)
    where
        F: FnOnce(Option<fantastic_ratatui::Call>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let root = self.root.clone();
        self.operator_then(&root, json!({"type": "renderer", "id": agent}), move |out| async move {
            let call = Host::read(out)
                .ok()
                .and_then(|r| r.get("ratatui").and_then(Value::as_str).and_then(|s| fantastic_ratatui::parse(s).ok()))
                .and_then(|v| v.subscribe);
            then(call).await;
        })
        .await;
    }

    // ── acting ───────────────────────────────────────────────────────────

    /// THE OPERATOR'S CALL (#795; the shell is the operator, ungated): the ack comes at
    /// once and `then` runs EXACTLY ONCE — with the settle, or at once with the launch's
    /// refusal. Nothing waits for it. For the shell's own code only: inside a bundle's
    /// handler the sender stays that agent, so code there says whose call it makes with
    /// [`Host::agent_then`] (the agent's own) or [`Host::asker_then`] (its asker's).
    pub async fn operator_then<F, Fut>(&self, target: &str, payload: Value, then: F)
    where
        F: FnOnce(Outcome) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let item = Item::new(AgentId::from(target), payload);
        fantastic_kernel::send::as_operator(self.kernel.call_then(item, then)).await;
    }

    /// [`Host::operator_then`] with SECRET MARKS (`secret`, paths into `payload`): the
    /// values reach the target's handler and show as `[secret]` in every row,
    /// event and mirror.
    pub async fn operator_secret_then<F, Fut>(&self, target: &str, payload: Value, secret: &[&str], then: F)
    where
        F: FnOnce(Outcome) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let item = Item::new(AgentId::from(target), payload).with_secret(secret.iter().map(|m| (*m).to_string()));
        fantastic_kernel::send::as_operator(self.kernel.call_then(item, then)).await;
    }

    /// THE CALL OF THE AGENT WHOSE CODE RUNS HERE: inside a bundle's handler (or a
    /// continuation run under the handler's captured identity, `Inherited::scope`) that
    /// agent's own call, checked against its own lines like every call made there. With
    /// no origin scope at all (a bare spawn) it is nobody's, and refused as
    /// [`Kernel::call`] refuses it: lost identity is never the operator. `then` runs
    /// exactly once, as for [`Host::operator_then`].
    pub async fn agent_then<F, Fut>(&self, target: &str, payload: Value, then: F)
    where
        F: FnOnce(Outcome) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let item = Item::new(AgentId::from(target), payload);
        self.kernel.call_then(item, then).await;
    }

    /// THE ASKER'S CALL, for a handler acting for whoever asked for the running verb
    /// (`asker` is [`fantastic_kernel::Asker::current`], taken when the verb began):
    /// checked as that asker (the operator when the asker is the operator). With no
    /// asker at all the launch is refused: `then` runs at once with the refusal.
    pub async fn asker_then<F, Fut>(&self, asker: &Option<fantastic_kernel::Asker>, target: &str, payload: Value, then: F)
    where
        F: FnOnce(Outcome) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let item = Item::new(AgentId::from(target), payload);
        match asker {
            Some(a) => self.kernel.call_for_then(a, item, then).await,
            None => then(Outcome::refused(fantastic_kernel::unknown_agent(target))).await,
        }
    }

    /// An outcome as this shell reads it: the reply, or the refusal as data.
    pub fn read(out: Outcome) -> Result<Value, KernelErr> {
        if let Some(obj) = out.result.as_object() {
            if obj.get("error").and_then(Value::as_str).is_some() {
                let r = serde_json::from_value(out.result.clone())
                    .map_err(|e| KernelErr::Decode(e.to_string()))?;
                return Err(KernelErr::Refused(Box::new(r)));
            }
        }
        Ok(out.result)
    }

    // ── reading ──────────────────────────────────────────────────────────

    /// One agent's rows, oldest id first, and — for an AI agent — whether it
    /// holds its history (`rows` says `loaded`). Its OWN rows are what the agent
    /// holds in memory, its loaded head (its `rows` verb: a view of the agent,
    /// never the store, so the transcript cannot drift from it); then the
    /// kernel's execution rows ABOUT it — flushed ones read back from the store
    /// under the operator's own key, the rest still in RAM.
    /// `after`: where the caller's last read ended ([`RowsAfter`]: the agent's own rows by
    /// position, the execution rows by id); `None` = all. `done` gets the cursor the next
    /// read goes on from.
    ///
    /// A CHAIN OF CONTINUATIONS (#795): each page's call goes out when the page before
    /// it settled, the store's `read` after the last page, and `done` gets the rows
    /// from the last settle. Nothing waits.
    pub async fn rows(&self, agent: &str, after: Option<RowsAfter>, done: Done<RowsGot>) {
        let after = after.unwrap_or_default();
        let Ok(store) = self.kernel_store() else {
            return done((Vec::new(), None, after)).await;
        };
        // an agent whose view subscribes holds its own rows (the chat); the root's does not
        // (it keeps the project's rows through the kernel store)
        let (host, who) = (self.clone(), agent.to_string());
        self.subscribe_then(agent, move |call| async move {
            let st = RowsRead { host, agent: who, after, store, by: Default::default(), loaded: None, next: after };
            if call.is_some() {
                RowsRead::page(st, after.own, done).await;
            } else {
                RowsRead::store(st, done).await;
            }
        })
        .await;
    }

    /// What is running right now.
    pub fn tasks(&self) -> Vec<Task> {
        self.kernel
            .tasks
            .rows()
            .into_iter()
            .filter_map(|v| serde_json::from_value(v).ok())
            .collect()
    }

    /// The persistence bridge: the agent the root's `store_id` names (the blueprint's
    /// file_bridge over the state folder), if any.
    #[must_use]
    pub fn store_id(&self) -> Option<String> {
        self.kernel.root()?.record().meta.get("store_id").and_then(Value::as_str).map(str::to_string)
    }

    /// The whole tree, built from the kernel's own agent index. `handler_module`
    /// is what selects a panel, and it is right here on the record — there is no
    /// reflect round-trip to make.
    pub fn tree(&self) -> Option<TreeNode> {
        let root = self.kernel.root()?;
        Some(self.node(&root))
    }

    fn node(&self, agent: &Arc<fantastic_kernel::Agent>) -> TreeNode {
        let mut children: Vec<TreeNode> = agent
            .child_ids()
            .into_iter()
            .filter_map(|id| self.kernel.resolve_target(id.as_str()).map(|e| self.node(&e)))
            .collect();
        // Deterministic order, so the tree pane never reshuffles under the cursor.
        children.sort_by(|a, b| a.id.cmp(&b.id));
        TreeNode {
            id: agent.id.0.clone(),
            parent_id: agent.parent_id.as_ref().map(|p| p.0.clone()),
            handler_module: agent.handler_module.clone(),
            display_name: None,
            description: None,
            children,
        }
    }

    /// Every agent's record, for the grant maps a pane shows.
    pub fn records(&self) -> Vec<Record> {
        let mut out: Vec<Record> = self
            .kernel
            .agent_ids()
            .into_iter()
            .filter_map(|aid| self.kernel.resolve_target(aid.as_str()))
            .filter_map(|a| {
                let mut m = a.record().meta.clone();
                m.insert("id".into(), json!(a.id.0));
                if let Some(h) = &a.handler_module {
                    m.insert("handler_module".into(), json!(h));
                }
                if let Some(p) = &a.parent_id {
                    m.insert("parent_id".into(), json!(p.0));
                }
                serde_json::from_value(Value::Object(m)).ok()
            })
            .collect();
        out.sort_by(|a: &Record, b: &Record| a.id.cmp(&b.id));
        out
    }

    /// TRUE when the records have nowhere durable to go. `find_store` looks for
    /// a file surface rooted at `.fantastic`; without one every record stays in
    /// RAM, and the statusline must say so rather than implying the tree survives
    /// a restart.
    pub fn volatile(&self) -> bool {
        fantastic_kernel::persistence::find_store(&self.kernel).is_none()
    }
}

/// Shut down IN THE KERNEL'S ORDER, on the runtime that booted it:
/// `Kernel::shutdown` (drain, each agent's `shutdown` verb, cancel what
/// remains, the last execution rows flushed into the memory store, the
/// records written, the teardown walk), and only then the lock release.
/// Releasing the lock first used to lose the last execution. The one stop: every mode,
/// every refused boot and an embedder end in it.
pub async fn stop(kernel: &Arc<Kernel>) {
    // The kernel lands every record and every message itself
    // (`flush_pending`) before its teardown walk; the lock goes last.
    kernel.shutdown().await;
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

/// THE ONE BOOT, every mode's and an embedder's: [`Host::boot`] (the stock bundles plus
/// `extras`), then, when `canvas` asks for it, the canvas ([`crate::kern::web::ensure`], its
/// URLs returned). Every line is in the records; nothing writes one here. With `web_port`/`web_bind` and no canvas, the folder must hold a
/// `web` record to set them on; none is refused. A refusal after the kernel is up stops it
/// ([`stop`]) and returns the reason. Opens no socket, never seeds.
pub async fn boot_all(
    paths: &Paths,
    extras: &[crate::Extra],
    web_port: Option<u16>,
    web_bind: Option<String>,
    canvas: bool,
) -> Result<(Arc<Host>, Option<crate::kern::web::Urls>), String> {
    let asked = web_port.is_some() || web_bind.is_some();
    let bind = web_bind.clone();
    let host = Arc::new(Host::boot(paths, extras, web_port, web_bind).await.map_err(|e| format!("{e}"))?);
    let has_web = web_id(&host.kernel).is_some();
    if asked && !canvas && !has_web {
        stop(&host.kernel).await;
        return Err("--port/--host: the folder has no `web` record to set them on".into());
    }
    let urls = if canvas {
        match crate::kern::web::ensure(&host, web_port, bind.as_deref()).await {
            Ok(u) => Some(u),
            Err(e) => {
                stop(&host.kernel).await;
                return Err(e);
            }
        }
    } else {
        None
    };
    Ok((host, urls))
}

/// How a bounded stop ended. Clean: the kernel's clean stop finished. Cut: it
/// hung past the grace, or a second stop signal came.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stopped {
    Clean,
    Cut,
}

/// Run the clean stop, but never past `grace` and never past a second signal.
/// A cut releases the lock and removes the run file, so the caller only exits.
pub(crate) async fn stop_bounded(
    clean: impl std::future::Future<Output = ()>,
    second: impl std::future::Future<Output = ()>,
    grace: Duration,
    state: &std::path::Path,
) -> Stopped {
    tokio::select! {
        biased;
        _ = clean => return Stopped::Clean,
        _ = second => tracing::warn!("stop: a second signal — exiting now"),
        _ = tokio::time::sleep(grace) => tracing::warn!("stop: the clean stop did not finish within {grace:?} — cut"),
    }
    if let Err(e) = bootstrap::shutdown(state) {
        tracing::warn!("stop: {e}")
    }
    crate::kern::web::remove_run_file(state);
    Stopped::Cut
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lists_boot_before_a_chat_registered_ahead_of_them() {
        // the disk walk's order on a restart: `canvas_root`'s chat sorts before `sidebar`
        let kernel = Kernel::new();
        for (id, hm, parent) in [
            ("kernel_state", "kernel_state.tools", None),
            ("canvas_root", "canvas.tools", Some("kernel_state")),
            ("c1", "vllm_backend.tools", Some("canvas_root")),
            ("sidebar", fantastic_sidebar::HANDLER_MODULE, Some("kernel_state")),
            ("kernels", fantastic_kernels::HANDLER_MODULE, Some("sidebar")),
            ("agents", fantastic_agents::HANDLER_MODULE, Some("sidebar")),
            ("user", "user.tools", Some("kernel_state")),
        ] {
            // the sidebar names its parts; nothing is picked by its handler
            let meta = if id == "sidebar" { serde_json::Map::from_iter([("parts".to_string(), json!(["kernels", "agents"]))]) } else { Default::default() };
            fantastic_kernel::test_support::register(&kernel, fantastic_kernel::Agent::new(
                AgentId::from(id),
                Some(hm.to_string()),
                parent.map(AgentId::from),
                meta,
                std::path::PathBuf::new(),
                false,
            ));
        }
        let order: Vec<String> = boot_order(&kernel).into_iter().map(|a| a.0).collect();
        assert_eq!(order, ["kernels", "agents", "kernel_state", "canvas_root", "c1", "sidebar", "user"]);
    }

    /// The web host is the one the root names, and only while it is in the tree.
    #[test]
    fn the_web_host_is_the_one_the_root_names() {
        let kernel = Kernel::new();
        let root_with = |meta: serde_json::Map<String, Value>| {
            fantastic_kernel::Agent::new(AgentId::from("kernel_state"), Some("kernel_state.tools".into()), None, meta, std::path::PathBuf::new(), false)
        };
        let root = root_with(serde_json::Map::from_iter([("web_id".to_string(), json!("front"))]));
        fantastic_kernel::test_support::register(&kernel, std::sync::Arc::clone(&root));
        kernel.set_root(root);
        assert_eq!(web_id(&kernel), None, "named but not in the tree");
        for (id, hm) in [("front", "web.tools"), ("web", "web.tools")] {
            fantastic_kernel::test_support::register(&kernel, fantastic_kernel::Agent::new(
                AgentId::from(id), Some(hm.to_string()), Some(AgentId::from("kernel_state")), Default::default(), std::path::PathBuf::new(), false,
            ));
        }
        assert_eq!(web_id(&kernel).as_deref(), Some("front"), "the named one, not any web host");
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
            "exec_bridge.tools",
            "user.tools",
            "web_mcp.tools",
            "web.tools",
            "canvas_page.tools",
            "web_ws.tools",
            "ws_bridge.tools",
            "relay_connector.tools",
        ] {
            assert!(reg.get(m).is_some(), "{m} must be registered");
        }
        // Nothing that was never asked for. A bundle registered here is a bundle a
        // stray record could become.
        for m in [
            "web_rest.tools",
            "web_ui.tools",
            "static_loader.tools",
            "ui.tools",
        ] {
            assert!(reg.get(m).is_none(), "{m} was never asked for");
        }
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
            "canvas.tools",
            "canvas_page.tools",
            "credential_store.tools",
            "exec_bridge.tools",
            "file_bridge.tools",
            "kernel_state.tools",
            "mcp_client.tools",
            "py_agent.tools",
            "ram_store.tools",
            "relay_connector.tools",
            "scheduler.tools",
            "sidebar.tools",
            "kernels.tools",
            "agents.tools",
            "sqlite_store.tools",
            "user.tools",
            "user_store.tools",
            "web.tools",
            "web_mcp.tools",
            "web_ws.tools",
            "ws_bridge.tools",
        ];
        #[cfg(feature = "foundation-models")]
        want.push(fantastic_foundation_models_backend::HANDLER_MODULE);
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
        assert!(reg.get(fantastic_core::HANDLER_MODULE).is_some(), "the stock set stays");
        assert_eq!(reg.catalog().count(), stock.catalog().count() + 1, "one bundle more, listed");
    }

    /// `main_with` sets the process's extras; the registry built from `crate::extras()` —
    /// what the modes pass `Host::boot` — runs them. (The only test that sets them: the first set wins.)
    #[test]
    fn the_extras_main_with_sets_reach_the_host_registry() {
        crate::set_extras(&[probe_extra]);
        assert_eq!(crate::extras().len(), 1);
        assert!(registry_with(std::path::Path::new("."), crate::extras()).get(PROBE).is_some(), "the registry built from the process extras has it");
    }

    /// A record on disk naming the extra's handler module HYDRATES with the extra,
    /// and is weak-skipped without it.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_extra_bundle_hydrates_its_record() {
        let dir = std::env::temp_dir().join(format!("fc-extra-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let rec = dir.join(".fantastic").join("agents").join("probe").join("agent.yaml");
        std::fs::create_dir_all(rec.parent().unwrap()).unwrap();
        std::fs::write(&rec, fantastic_kernel::yaml_io::dump(&json!({"id": "probe", "handler_module": PROBE}))).unwrap();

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
        let k = bootstrap::bootstrap(registry_with(std::path::Path::new("."), &[]), BootstrapOptions::in_memory())
            .expect("boots")
            .kernel;
        let root = k.root().expect("root").id.clone();
        let mut m = serde_json::Map::new();
        m.insert("guid".into(), json!(guid));
        fantastic_kernel::test_support::update(&k, &root, m);
        k
    }

    async fn send(k: &Arc<Kernel>, to: &str, payload: Value) -> Value {
        fantastic_kernel::test_support::send_settled(k, vec![Item::new(AgentId::from(to), payload)]).await.remove(0).result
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
            if tokio::net::TcpStream::connect(("127.0.0.1", port)).await.is_err() {
                return true;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        false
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
        // the root names it: the shell's one web host
        let named = send(k, "kernel", json!({"type": "update_agent", "id": root, "web_id": id})).await;
        assert!(named.get("error").is_none(), "{named}");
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
        let notes = boot_the_rest(&k, &[root], None, None).await;
        assert!(notes.is_empty(), "{notes:?}");
        assert!(accepts(p).await, "the recorded web must listen");
        send(&k, "web560a", json!({"type": "stop"})).await;
    }

    /// A `web` with no recorded port and no `--port` binds port 0 itself and writes the port it
    /// got to its own record, before its boot settles: when the boot returns, the record holds
    /// the port it listens on.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_web_with_no_port_binds_one_itself_and_records_it_before_its_boot_settles() {
        let k = host_kernel("g935c");
        let root = k.root().expect("root").id.0.clone();
        make_web(&k, "web935c", &root, free_port()).await;
        // a record that holds no port: the stopped web is told 0, as a seeded one carries none
        let zero = send(&k, "kernel", json!({"type": "update_agent", "id": "web935c", "port": 0})).await;
        assert!(zero.get("error").is_none(), "{zero}");
        let notes = boot_the_rest(&k, &[root], None, None).await;
        assert!(notes.is_empty(), "{notes:?}");
        let got = k.resolve_target("web935c").expect("web").record().meta["port"].as_u64().expect("a port");
        assert!(got > 0, "the record holds the port web bound, not 0");
        assert!(accepts(got as u16).await, "the web listens on the port it reported");
        send(&k, "web935c", json!({"type": "stop"})).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn canvas_still_sets_the_port_before_the_web_listens() {
        let k = host_kernel("g560b");
        let root = k.root().expect("root").id.0.clone();
        let (a, b) = (free_port(), free_port());
        make_web(&k, "web560b", &root, a).await;
        assert!(closes(a).await, "stopped before the boot");
        let notes = boot_the_rest(&k, &[root], Some(b), None).await;
        assert!(notes.is_empty(), "{notes:?}");
        let got = k.resolve_target("web560b")
            .expect("web")
            .record()
            .meta["port"]
            .clone();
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
        let notes = boot_the_rest(&k, &[root], None, None).await;
        assert!(notes.is_empty(), "{notes:?}");
        let web = send(&k, "kernel", json!({"type": "reflect", "tree": "ids", "handler_modules": ["web.tools"]})).await;
        assert_eq!(web["tree"], json!([]), "no web agent exists: {web}");
    }

    /// A ratatui view that subscribes with the shell's row inbox: what the chat ships.
    const SUBSCRIBING: &str = r#"{"layout": {"direction": "Vertical", "constraints": [{"Fill": 1}]}, "blocks": [{"id": "r", "widget": "list", "read": {"verb": "rows"}, "items": "rows", "item": [{"path": "role"}]}], "subscribe": {"verb": "watch", "args": {"watcher": "$watcher"}}}"#;

    /// A bundle that answers only `ping`, registered under any handler name.
    struct Stub(&'static str);

    fantastic_kernel::stand_in_verbs!(stub_verbs { Ping "ping" {} });

    #[async_trait::async_trait]
    impl fantastic_kernel::bundle::Handler for Stub {
        type Call = stub_verbs::Call;

        fn name(&self) -> &str {
            self.0
        }

        fn man(&self) -> &'static str {
            "A test stand-in that answers only ping."
        }

        fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
            stub_verbs::VERBS
        }

        fn record(&self) -> &'static fantastic_kernel::RecordDecl {
            fantastic_kernel::fixture_record!()
        }

        /// The chat's stand-in ships a view that subscribes; any other ships none.
        fn ratatui(&self, _record: &serde_json::Map<String, Value>) -> Option<String> {
            (self.0 == "ai_chat.tools").then(|| SUBSCRIBING.to_string())
        }

        async fn handle(
            &self,
            _id: &AgentId,
            call: Self::Call,
            _k: &Arc<Kernel>,
        ) -> Result<Option<Value>, fantastic_kernel::bundle::BundleError> {
            Ok(match call {
                stub_verbs::Call::Ping(_) => Some(json!({"pong": true})),
                stub_verbs::Call::Reflect(_) => None,
            })
        }
    }

    /// The kernel's `renderer` verb gives the call of the agents whose ratatui view subscribes (the chat, and the roles
    /// over it) with the call the view names: no agent whose view does not, not a record that
    /// merely names a store, not the root.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn renderer_answers_the_subscribe_of_the_agents_whose_view_subscribes_only() {
        let dir = std::env::temp_dir().join(format!("fc-host-{}-ai-agents", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut kernel = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
            state_dir: dir.join(".fantastic"),
            work_dir: dir.to_path_buf(),
        });
        kernel.bundles.register(fantastic_core::HANDLER_MODULE, fantastic_core::KernelStateBundle::default());
        for m in ["ai_chat.tools", "vllm_backend.tools", "py_agent.tools"] {
            kernel.bundles.register(m, Stub(m));
        }
        kernel.bundles.register_meta_yaml("chat_role", "base: ai_chat.tools\nsentence: s\n").unwrap();
        kernel.bundles.register_meta_yaml("py_role", "base: py_agent.tools\nsentence: s\n").unwrap();
        let kernel = Arc::new(kernel);
        let root = fantastic_kernel::Agent::new(
            AgentId::from("kernel"),
            Some(fantastic_core::HANDLER_MODULE.to_string()),
            None,
            serde_json::Map::new(),
            dir.join(".fantastic"),
            false,
        );
        fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
        kernel.set_root(root);
        for (id, handler, with_store) in
            [
            ("chat", "ai_chat.tools", false),
            ("vllm", "vllm_backend.tools", true),
            ("py", "py_agent.tools", true),
            ("chat2", "chat_role", false),
            ("py2", "py_role", false),
        ]
        {
            let mut payload = json!({"type": "create_agent", "parent_id": "kernel", "id": id, "handler_module": handler});
            if with_store {
                payload["memory_store_id"] = json!("m");
            }
            let made = send(&kernel, "kernel", payload).await;
            assert_eq!(made["id"], id, "{made}");
        }
        let host = Host { kernel, cfg: crate::env::ClientCfg::here(), root: "kernel".to_string() };
        // each agent's answer from the gated `renderer` verb, through the continuation
        let mut subs: Vec<(String, Option<fantastic_ratatui::Call>)> = Vec::new();
        for id in ["chat", "vllm", "py", "chat2", "py2", "kernel"] {
            let (tx, rx) = std::sync::mpsc::channel();
            host.subscribe_then(id, move |call| async move {
                let _ = tx.send(call);
            })
            .await;
            subs.push((id.to_string(), rx.recv_timeout(std::time::Duration::from_secs(10)).expect("the renderer verb settles")));
        }
        let ids: Vec<&str> = subs.iter().filter(|(_, c)| c.is_some()).map(|(id, _)| id.as_str()).collect();
        assert_eq!(ids, vec!["chat", "chat2"]);
        let chat = subs[0].1.as_ref().unwrap();
        assert_eq!(chat.verb, "watch");
        assert_eq!(chat.args["watcher"], "$watcher");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A bundle that answers `rows` with one row, registered under any handler name.
    struct RowsStub(&'static str);

    fantastic_kernel::stand_in_verbs!(rows_verbs { Rows "rows" { after: Option<i64> } });

    #[async_trait::async_trait]
    impl fantastic_kernel::bundle::Handler for RowsStub {
        type Call = rows_verbs::Call;

        fn name(&self) -> &str {
            self.0
        }

        fn man(&self) -> &'static str {
            "A test stand-in that holds one row."
        }

        fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
            rows_verbs::VERBS
        }

        fn record(&self) -> &'static fantastic_kernel::RecordDecl {
            fantastic_kernel::fixture_record!()
        }

        /// The chat's stand-in ships a view that subscribes; any other ships none.
        fn ratatui(&self, _record: &serde_json::Map<String, Value>) -> Option<String> {
            (self.0 == "ai_chat.tools").then(|| SUBSCRIBING.to_string())
        }

        async fn handle(
            &self,
            _id: &AgentId,
            call: Self::Call,
            _k: &Arc<Kernel>,
        ) -> Result<Option<Value>, fantastic_kernel::bundle::BundleError> {
            Ok(match call {
                rows_verbs::Call::Rows(_) => Some(json!({"rows": [{"id": 900001, "role": "user", "content": "hi"}]})),
                rows_verbs::Call::Reflect(_) => None,
            })
        }
    }

    /// `rows` reads the agent's own rows when its ratatui view subscribes: a role over
    /// `ai_chat.tools` does, a role over any other bundle does not.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn rows_holds_the_agent_rows_of_an_agent_whose_view_subscribes_only() {
        let dir = std::env::temp_dir().join(format!("fc-host-{}-role-rows", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut kernel = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
            state_dir: dir.join(".fantastic"),
            work_dir: dir.to_path_buf(),
        });
        kernel.bundles.register(fantastic_core::HANDLER_MODULE, fantastic_core::KernelStateBundle::default());
        for m in ["ai_chat.tools", "plain_rows.tools"] {
            kernel.bundles.register(m, RowsStub(m));
        }
        kernel.bundles.register_meta_yaml("chat_role", "base: ai_chat.tools\nsentence: s\n").unwrap();
        kernel.bundles.register_meta_yaml("plain_role", "base: plain_rows.tools\nsentence: s\n").unwrap();
        let kernel = Arc::new(kernel);
        let mut meta = serde_json::Map::new();
        meta.insert("memory_store_id".into(), json!("no_store"));
        let root = fantastic_kernel::Agent::new(
            AgentId::from("kernel"),
            Some(fantastic_core::HANDLER_MODULE.to_string()),
            None,
            meta,
            dir.join(".fantastic"),
            false,
        );
        fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
        kernel.set_root(root);
        for (id, handler) in [("w", "chat_role"), ("p", "plain_role")] {
            let made = send(
                &kernel,
                "kernel",
                json!({"type": "create_agent", "parent_id": "kernel", "id": id, "handler_module": handler}),
            )
            .await;
            assert_eq!(made["id"], id, "{made}");
        }
        let host = Host { kernel, cfg: crate::env::ClientCfg::here(), root: "kernel".to_string() };
        let (w, _, _) = crate::kern::cps::run(|d| host.rows("w", None, d)).await;
        assert!(w.iter().any(|r| r.id == 900001), "{w:?}");
        let (p, _, _) = crate::kern::cps::run(|d| host.rows("p", None, d)).await;
        assert!(p.iter().all(|r| r.id != 900001), "{p:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What [`HeadStub`] holds, in the order it took the rows.
    static HEAD: std::sync::Mutex<Vec<i64>> = std::sync::Mutex::new(Vec::new());

    /// An AI agent's `rows` as the chat answers it: the rows it holds, `after` a
    /// POSITION (the rows after the one with that id; an id it does not hold, none).
    struct HeadStub;

    #[async_trait::async_trait]
    impl fantastic_kernel::bundle::Handler for HeadStub {
        type Call = rows_verbs::Call;

        fn name(&self) -> &str {
            "ai_chat.tools"
        }

        fn man(&self) -> &'static str {
            "A test stand-in that holds the rows HEAD lists."
        }

        fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
            rows_verbs::VERBS
        }

        fn record(&self) -> &'static fantastic_kernel::RecordDecl {
            fantastic_kernel::fixture_record!()
        }

        fn ratatui(&self, _record: &serde_json::Map<String, Value>) -> Option<String> {
            Some(SUBSCRIBING.to_string())
        }

        async fn handle(
            &self,
            _id: &AgentId,
            call: Self::Call,
            _k: &Arc<Kernel>,
        ) -> Result<Option<Value>, fantastic_kernel::bundle::BundleError> {
            Ok(match call {
                rows_verbs::Call::Rows(a) => {
                    let head = HEAD.lock().expect("head").clone();
                    let from = match a.after {
                        Some(x) => head.iter().position(|i| *i == x).map_or(head.len(), |p| p + 1),
                        None => 0,
                    };
                    let rows: Vec<Value> = head[from..].iter().map(|i| json!({"id": i, "role": "user", "content": "m"})).collect();
                    Some(json!({"rows": rows, "next": null, "loaded": true}))
                }
                rows_verbs::Call::Reflect(_) => None,
            })
        }
    }

    /// AN ANSWER THAT LANDS AFTER THE ACK IS READ (#795): a re-read goes on from the
    /// last of the agent's OWN rows, by position, never from the newest id of any row —
    /// the kernel's call and settle rows about the agent carry ids the agent does not
    /// hold, and a row the agent took later can carry a lower id (minted at pass start).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_reread_goes_on_from_the_agents_own_last_row_not_the_newest_id() {
        let dir = std::env::temp_dir().join(format!("fc-host-{}-own-cursor", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut kernel = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
            state_dir: dir.join(".fantastic"),
            work_dir: dir.to_path_buf(),
        });
        kernel.bundles.register(fantastic_core::HANDLER_MODULE, fantastic_core::KernelStateBundle::default());
        kernel.bundles.register("ai_chat.tools", HeadStub);
        let kernel = Arc::new(kernel);
        let mut meta = serde_json::Map::new();
        meta.insert("memory_store_id".into(), json!("no_store"));
        let root = fantastic_kernel::Agent::new(
            AgentId::from("kernel"),
            Some(fantastic_core::HANDLER_MODULE.to_string()),
            None,
            meta,
            dir.join(".fantastic"),
            false,
        );
        fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
        kernel.set_root(root);
        let made = send(&kernel, "kernel", json!({"type": "create_agent", "parent_id": "kernel", "id": "w", "handler_module": "ai_chat.tools"})).await;
        assert_eq!(made["id"], "w", "{made}");
        let host = Host { kernel, cfg: crate::env::ClientCfg::here(), root: "kernel".to_string() };

        // the human's message, held before the answer (ids far below every kernel id)
        *HEAD.lock().unwrap() = vec![5];
        let (rows, _, next) = crate::kern::cps::run(|d| host.rows("w", None, d)).await;
        assert!(rows.iter().any(|r| r.id == 5), "{rows:?}");
        assert_eq!(next.own, Some(5), "the own cursor is the last row the agent holds: {next:?}");

        // the answer lands later, with a LOWER id (minted at pass start)
        HEAD.lock().unwrap().push(3);
        let (rows, _, next) = crate::kern::cps::run(|d| host.rows("w", Some(next), d)).await;
        assert!(rows.iter().any(|r| r.id == 3), "the answer is read: {rows:?}");
        assert!(rows.iter().all(|r| r.id != 5), "the message is not read again: {rows:?}");
        assert_eq!(next.own, Some(3), "{next:?}");

        // nothing new: the cursor stays where it was (the newest id, 5, would read 3 again)
        let (rows, _, again) = crate::kern::cps::run(|d| host.rows("w", Some(next), d)).await;
        assert!(rows.iter().all(|r| r.id != 3 && r.id != 5), "{rows:?}");
        assert_eq!(again.own, Some(3), "{again:?}");
        let _ = std::fs::remove_dir_all(&dir);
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
            assert!(r["booted"] == json!(true) || r["already"] == json!(true), "{r}");
        }
        let r = send(&ka, &a_id, json!({"type": "forward", "target": "far", "payload": {"type": "reflect"}})).await;
        assert_eq!(r["id"], "far", "forward reached the far agent: {r}");
    }

    #[test]
    #[cfg(all(feature = "vllm", feature = "anthropic", feature = "ollama", feature = "responses"))]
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
        let named = send(&k, "kernel", json!({"type": "update_agent", "id": root, "store_id": "store"})).await;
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
        let sid = r["schedule_id"].as_str().unwrap_or_else(|| panic!("schedule replied: {r}")).to_string();
        let r = send(&k, "sched507", json!({"type": "unschedule", "schedule_id": sid})).await;
        assert_eq!(r["removed"], json!(true), "{r}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_refusal_reads_back_as_a_refusal_not_a_reply() {
        let out = Outcome::refused(json!({
            "error": "user -> exec: not permitted",
            "reason": "unauthorized",
            "side": "egress",
            "hint": "name exec in a can line",
        }));
        match Host::read(out) {
            Err(KernelErr::Refused(r)) => {
                assert_eq!(r.side.as_deref(), Some("egress"));
                assert!(r.line().contains("name exec in a can line"));
            }
            other => panic!("a refusal must not read as a reply: {other:?}"),
        }
    }

    #[test]
    fn an_ordinary_reply_reads_through_verbatim() {
        let mut out = Outcome::refused(json!({"lines": [], "total": 0}));
        out.result = json!({"lines": [], "total": 0});
        assert_eq!(Host::read(out).unwrap(), json!({"lines": [], "total": 0}));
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

    /// A temp project with the lock held and a run file written.
    fn locked_dir(name: &str) -> std::path::PathBuf {
        let tmp = std::env::temp_dir().join(format!("fc-stop-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join(".fantastic/cli")).expect("dirs");
        fantastic_kernel::lock::acquire(&tmp.join(".fantastic")).expect("lock");
        std::fs::write(tmp.join(".fantastic").join(crate::kern::web::RUN_FILE), "pid: 1\n").expect("run file");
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
        assert!(
            !tmp.join(".fantastic").join(crate::kern::web::RUN_FILE).exists(),
            "the run file is gone"
        );
    }

    #[test]
    fn stop_grace_is_the_quiet_window_plus_the_teardown() {
        assert_eq!(STOP_GRACE, Duration::from_secs(15));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_stop_with_a_call_in_flight_finishes_clean_inside_the_grace() {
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
            fantastic_kernel::test_support::send_settled(&k2, vec![Item::new("hang562", json!({"type": "hang"}))])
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
        let t0 = std::time::Instant::now();
        let out = stop_bounded(
            k.shutdown(),
            std::future::pending(),
            STOP_GRACE,
            &tmp.join(".fantastic"),
        )
        .await;
        let dt = t0.elapsed();
        assert_eq!(out, Stopped::Clean);
        assert!(
            dt >= Duration::from_secs(9),
            "the quiet window was waited: {dt:?}"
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
    async fn a_hang_past_the_grace_is_cut_with_the_lock_and_run_file_gone() {
        let tmp = locked_dir("cut");
        let t0 = std::time::Instant::now();
        let out = stop_bounded(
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

    #[tokio::test]
    async fn a_second_signal_cuts_at_once() {
        let tmp = locked_dir("second");
        let t0 = std::time::Instant::now();
        let out = stop_bounded(
            std::future::pending(),
            tokio::time::sleep(Duration::from_millis(100)),
            STOP_GRACE,
            &tmp.join(".fantastic"),
        )
        .await;
        assert_eq!(out, Stopped::Cut);
        assert!(t0.elapsed() < Duration::from_secs(2));
        assert_released(&tmp);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}

/// `set_web_field`: a `--port` / `--host` lands on the `web` record before its listener
/// boots, once; a value already held is left alone; a refused update is a note.
#[cfg(test)]
mod set_web_field_tests {
    use super::*;
    use crate::kern::web::canvas_tree_tests::harness;

    fn field_of(h: &Host, id: &str, key: &str) -> Option<Value> {
        h.kernel.resolve_target(id).and_then(|a| a.record().meta.get(key).cloned())
    }

    #[tokio::test]
    async fn a_host_is_set_on_the_web_record_and_a_held_one_is_left_alone() {
        let dir = std::env::temp_dir().join(format!("fc-set-web-field-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let h = harness(&dir);
        crate::kern::cps::op(&h,
            "kernel",
            json!({"type": "create_agent", "parent_id": "kernel", "id": "web",
                "handler_module": fantastic_core::HANDLER_MODULE, "port": 8088}),
        )
        .await;
        let web = AgentId::from("web");
        let mut notes = Vec::new();
        // absent: the bind is written, and nothing is noted
        set_web_field(&h.kernel, &web, "host", "--host", json!("0.0.0.0"), &mut notes).await;
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(field_of(&h, "web", "host"), Some(json!("0.0.0.0")));
        // the same bind again: already held, so nothing changes and nothing is noted
        set_web_field(&h.kernel, &web, "host", "--host", json!("0.0.0.0"), &mut notes).await;
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(field_of(&h, "web", "host"), Some(json!("0.0.0.0")));
        // a different bind overwrites it (the record is the user's to change before boot)
        set_web_field(&h.kernel, &web, "host", "--host", json!("127.0.0.1"), &mut notes).await;
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(field_of(&h, "web", "host"), Some(json!("127.0.0.1")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_refused_host_is_a_note_and_the_boot_goes_on() {
        let dir = std::env::temp_dir().join(format!("fc-set-web-refused-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let h = harness(&dir);
        let mut notes = Vec::new();
        // no such agent: the update is refused, and the refusal is said, with the value
        set_web_field(&h.kernel, &AgentId::from("nobody"), "host", "--host", json!("0.0.0.0"), &mut notes).await;
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].starts_with("nobody: --host \"0.0.0.0\" not set: "), "{notes:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// `--host` on `web` writes the listener's `bind`, and its identity `host` only for a
/// concrete address: a wildcard publish keeps the loopback identity the guard judges by.
#[cfg(test)]
mod set_web_bind_tests {
    use super::*;
    use crate::kern::web::canvas_tree_tests::harness;

    fn field_of(h: &Host, id: &str, key: &str) -> Option<Value> {
        h.kernel.resolve_target(id).and_then(|a| a.record().meta.get(key).cloned())
    }

    #[tokio::test]
    async fn a_wildcard_bind_leaves_the_guard_identity_unset_and_a_lan_bind_sets_both() {
        let dir = std::env::temp_dir().join(format!("fc-set-web-bind-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let h = harness(&dir);
        crate::kern::cps::op(&h,
            "kernel",
            json!({"type": "create_agent", "parent_id": "kernel", "id": "web",
                "handler_module": fantastic_core::HANDLER_MODULE, "port": 8088}),
        )
        .await;
        let web = AgentId::from("web");
        let mut notes = Vec::new();
        set_web_bind(&h.kernel, &web, "0.0.0.0", &mut notes).await;
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(field_of(&h, "web", "bind"), Some(json!("0.0.0.0")));
        assert_eq!(field_of(&h, "web", "host"), None);
        // a LAN address is both the listener and the identity
        set_web_bind(&h.kernel, &web, "192.168.1.5", &mut notes).await;
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(field_of(&h, "web", "bind"), Some(json!("192.168.1.5")));
        assert_eq!(field_of(&h, "web", "host"), Some(json!("192.168.1.5")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_wildcard_over_a_lan_bind_resets_the_guard_identity_to_loopback() {
        let dir = std::env::temp_dir().join(format!("fc-set-web-bind-reset-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let h = harness(&dir);
        crate::kern::cps::op(&h,
            "kernel",
            json!({"type": "create_agent", "parent_id": "kernel", "id": "web",
                "handler_module": fantastic_core::HANDLER_MODULE, "port": 8088}),
        )
        .await;
        let web = AgentId::from("web");
        let mut notes = Vec::new();
        // `--host 192.168.1.5` records both the listener and the guard's identity
        set_web_bind(&h.kernel, &web, "192.168.1.5", &mut notes).await;
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(field_of(&h, "web", "host"), Some(json!("192.168.1.5")));
        // `--host 0.0.0.0` then moves the listener only: the identity must not stay on the LAN
        // address (the guard would refuse the `localhost:<port>` the run file names)
        set_web_bind(&h.kernel, &web, "0.0.0.0", &mut notes).await;
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(field_of(&h, "web", "bind"), Some(json!("0.0.0.0")));
        assert_eq!(field_of(&h, "web", "host"), Some(json!("127.0.0.1")));
        // and a wildcard again over the loopback identity changes nothing
        set_web_bind(&h.kernel, &web, "0.0.0.0", &mut notes).await;
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(field_of(&h, "web", "host"), Some(json!("127.0.0.1")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// THE CALLS (#795): `then` runs with the settle, or — exactly once — with the launch's
/// refusal; nothing waits for it.
#[cfg(test)]
mod call_tests {
    use super::*;
    use crate::kern::cps;
    use crate::kern::web::canvas_tree_tests::harness;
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
        let out = cps::run(|d| h.operator_then("kernel", json!({"type": "reflect", "tree": "none"}), move |o| async move {
            n.fetch_add(1, Ordering::SeqCst);
            d(o).await;
        }))
        .await;
        assert_eq!(out.status, fantastic_kernel::Status::Completed, "{:?}", out.result);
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
        let out = cps::run(|d| h.operator_then("nobody", json!({"type": "reflect"}), move |o| async move {
            n.fetch_add(1, Ordering::SeqCst);
            d(o).await;
        }))
        .await;
        assert!(fantastic_kernel::is_refused(&out.result), "{:?}", out.result);
        assert_eq!(ran.load(Ordering::SeqCst), 1, "the continuation ran once");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn an_asker_call_with_no_asker_is_refused_at_launch_and_the_continuation_still_runs() {
        let dir = scratch("asker");
        let h = harness(&dir);
        let out = cps::asker_op(&h, &None, "kernel", json!({"type": "reflect", "tree": "none"})).await;
        assert!(fantastic_kernel::is_refused(&out.result), "{:?}", out.result);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_secret_call_marks_its_value_in_the_rows() {
        let dir = scratch("secret");
        let h = harness(&dir);
        let out = cps::run(|d| h.operator_secret_then("kernel", json!({"type": "reflect", "tree": "none", "probe": "s3cr3t"}), &["probe"], move |o| async move { d(o).await })).await;
        // the verb refuses the unknown argument; the value is in no row either way
        assert!(fantastic_kernel::is_refused(&out.result), "{:?}", out.result);
        let rows = serde_json::to_string(&h.kernel.rows.all()).unwrap();
        assert!(!rows.contains("s3cr3t"), "a marked value shows in no row");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
