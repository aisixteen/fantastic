//! Shared kernel context — flat agent index, inbox queues, bundle
//! registry, root pointer.
//!
//! The [`Kernel`] is `Arc`-cloneable and `Send + Sync` so handler
//! closures can capture it without contention. Concurrent paths use
//! lock-free `DashMap`s for the agent + inbox lookups; the root
//! pointer is an `ArcSwap` so swaps during boot are observable
//! atomically by every reader.

use crate::agent::{Agent, AgentId};
use crate::bundle::BundleRegistry;
use crate::errors::{KernelError, KernelResult};
use crate::state::KernelState;
use crate::storage::StorageMode;
use crate::tasks::TaskTable;
use arc_swap::ArcSwapOption;
use dashmap::DashMap;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use tokio::sync::Notify;

/// A record path under the kernel's state folder: `@state` or `@state/<rel>`.
pub const STATE_PLACEHOLDER: &str = "@state";
/// A record path under the agent's own folder: `@self` or `@self/<rel>`.
pub const SELF_PLACEHOLDER: &str = "@self";

/// A subscriber callback fired on every state event (`send` / `emit`
/// / `removed` / etc.). Synchronous, called inline — keep it cheap;
/// off-thread the work if it might block.
///
/// The second argument is the event payload's RAW BODY — its slot within
/// `payload` and the bytes ([`crate::outcome::Blob`]) — for a traffic event whose
/// payload carried bytes. A `serde_json::Value` cannot hold bytes, so the body
/// rides beside the event exactly as it rides beside an
/// [`crate::inbox::InboxItem`], and a WS tap re-encodes the whole event as a
/// binary frame. `None` for every event with no bytes.
pub type StateSubscriber = Arc<dyn Fn(&Value, Option<&crate::outcome::Blob>) + Send + Sync>;

/// The registry of state taps. Agent lifecycle + traffic telemetry only:
/// conversation rows are NOT on it — the kernel holds none; an AI agent announces
/// its own rows to its watchers (`watch`, gated by that agent).
/// Each tap with whether it reads EVERY event (`true`) or the lifecycle kinds
/// alone ([`LIFECYCLE_KINDS`], [`Kernel::add_lifecycle_subscriber`]).
pub(crate) type StateSubs = RwLock<Vec<(SubscriberToken, StateSubscriber, bool)>>;

/// The kinds of the tree's own changes: what a lifecycle tap reads.
const LIFECYCLE_KINDS: [&str; 3] = ["added", "updated", "removed"];

/// [`Kernel::publish_state_with_body`]'s body, against the bare registry.
///
/// `ts` is stamped HERE and LAST (`{**event, "ts": now}`), so
/// every event carries the moment it was published and no caller has to
/// remember to add one. No subscribers = no work at all.
pub(crate) fn publish_state_to(
    subs: &StateSubs,
    event: Value,
    body: Option<&crate::outcome::Blob>,
) {
    // The subscribers are copied out and the registry's lock released BEFORE any
    // is called: a subscriber may itself change the kernel (a grant edit publishes
    // `updated`), and a read guard held across that re-entry deadlocks the moment a
    // writer (`add_state_subscriber`) queues between the two reads.
    let subs: Vec<StateSubscriber> = {
        let subs = subs.read().expect("state subs poisoned");
        // Nothing inside the kernel's own ledger flush is published.
        if subs.is_empty() || crate::send::state_quiet() {
            return;
        }
        let lifecycle = event
            .get("kind")
            .and_then(Value::as_str)
            .is_some_and(|k| LIFECYCLE_KINDS.contains(&k));
        subs.iter()
            .filter(|(_token, _cb, every)| *every || lifecycle)
            .map(|(_token, cb, _every)| Arc::clone(cb))
            .collect()
    };
    if subs.is_empty() {
        return;
    }
    // the event is the publisher's own: `ts` goes straight into it
    let mut stamped = match event {
        Value::Object(m) => m,
        other => {
            for cb in &subs {
                call_state_subscriber(cb, &other, body);
            }
            return;
        }
    };
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64());
    stamped.insert("ts".to_string(), json!(ts));
    let stamped = Value::Object(stamped);
    for cb in &subs {
        call_state_subscriber(cb, &stamped, body);
    }
}

/// One subscriber call, ISOLATED: a callback has no `Result` to fail with, so
/// "raised" is a panic, caught here and logged to stderr, and the loop moves on
/// to the next subscriber. One broken tap never silences every other
/// subscriber for the rest of the process.
fn call_state_subscriber(cb: &StateSubscriber, event: &Value, body: Option<&crate::outcome::Blob>) {
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| cb(event, body)));
    if let Err(payload) = outcome {
        crate::elog!(
            "  [kernel] state subscriber raised: {}",
            crate::send::panic_message(&payload)
        );
    }
}

/// Opaque token returned by [`Kernel::add_state_subscriber`]; pass to
/// [`Kernel::remove_state_subscriber`] to detach.
///
/// The inner `u64` is `pub` so embedding consumers can round-trip the
/// value through a primitive type (e.g. a JSON string) across a
/// process boundary. Treat it as opaque from Rust callers — its
/// numeric value carries no meaning beyond "token issued by this
/// kernel".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SubscriberToken(pub u64);

/// Shared kernel context.
pub struct Kernel {
    /// Flat global id → Agent. The only routing table — a LOOKUP table, with
    /// no order of its own.
    pub(crate) agents: DashMap<AgentId, Arc<Agent>>,
    /// Registration order of [`Self::agents`], maintained by
    /// [`Self::register`] / [`Self::unregister`] and read through
    /// [`Self::agent_ids`].
    ///
    /// The shutdown sweep and the snapshot walk the registry in the order agents
    /// were registered. A `DashMap` has none, so this list keeps it; sorting by id
    /// at each reader would answer a different order.
    agent_order: RwLock<Vec<AgentId>>,
    /// Per-id inbox (agents + synthetic browser client ids).
    pub inboxes: DashMap<AgentId, crate::inbox::InboxSender>,
    /// Active state-event taps (telemetry, debugging). Keyed by token
    /// for clean detach.
    state_subscribers: Arc<StateSubs>,
    /// How many taps [`Self::state_subscribers`] holds that read EVERY event, read
    /// without its lock: an event nobody would receive is never built
    /// ([`Self::state_wanted`]).
    state_taps: std::sync::atomic::AtomicUsize,
    /// Monotonic counter for [`SubscriberToken`].
    next_subscriber: AtomicU64,
    /// Compile-time bundle registry — caller fills before bootstrap.
    pub bundles: BundleRegistry,
    /// The root agent (`id="kernel_state"` by convention). Set during bootstrap.
    pub root: ArcSwapOption<Agent>,
    /// State medium. [`StorageMode::Disk`] auto-flushes to
    /// `<workdir>/.fantastic/state.json` on every mutation;
    /// [`StorageMode::InMemory`] never touches the filesystem. See
    /// [`Self::save`] / [`Self::load`] for the on-demand API both
    /// modes share.
    pub storage: StorageMode,
    /// Graceful-shutdown signal. The root-only `kernel_stop` verb
    /// calls [`Self::request_shutdown`] AFTER returning its ack; the CLI
    /// daemon awaits [`Self::shutdown_requested`] alongside SIGINT/SIGTERM
    /// and runs the SAME drain + lock-release + `exit 0` path. Lets an
    /// in-kernel verb stop the process remotely (over web_rest / web_ws),
    /// not just via an OS signal.
    shutdown: Notify,
    /// DRAINING. Set by `shutdown_agents`; a NEW ROOT send is refused with
    /// `draining` while it holds, so nothing fresh enters a tree that is
    /// stopping — a send with a live parent task still passes, because that is
    /// work already in flight finishing itself.
    draining: std::sync::atomic::AtomicBool,
    /// The ROOT LOADER's record writer, once its `boot` installed one. Held so
    /// a one-shot can drain it synchronously before the process exits,.
    record_writer: std::sync::Mutex<Option<crate::persistence::PersistWriter>>,
    /// Has [`Self::shutdown`] already run? The SIGTERM handler and any atexit
    /// safety net must not double-walk the tree.
    shutdown_complete: std::sync::atomic::AtomicBool,
    /// A SECOND stop signal arrived: the stop's quiet wait for in-flight work ends at once and
    /// goes on to settle, checkpoint and release. See [`Self::hurry_shutdown`].
    hurried: std::sync::atomic::AtomicBool,
    /// The TASK TABLE — every in-flight dispatch, a tree through the send
    /// chain. The `ps` system verb reads it; `cancel` kills a task and its
    /// subtree. See [`crate::tasks`].
    pub tasks: TaskTable,

    /// THE EXECUTION LEDGER, process side — every execution still in RAM (in
    /// flight, or settled and not yet flushed), named (a caller's dedup contract)
    /// or unnamed (under its minted pid). Retention-ringed; the DURABLE half is
    /// the `call` + `settle` rows the kernel flushes into its memory store.
    pub ledger: crate::ledger::Ledger,
    /// THE EXECUTION ROWS — `call`, `settle`, `task`, `ack` rows the kernel minted
    /// and has NOT YET FLUSHED to its memory store, plus the ONE COUNTER every id
    /// comes from. The kernel keeps NO conversation.
    pub rows: crate::rows::RowStore,
    /// The kernel's memory store: which one (`kernel_start`), the flusher, the
    /// flush bookkeeping. See [`crate::executions`].
    pub(crate) exec: crate::executions::ExecState,
    /// The executions whose handlers DEFERRED their settle ([`Self::defer`]),
    /// waiting for [`Self::settle_deferred`].
    pub(crate) defers: crate::send::DeferTable,
    /// Per-KERNEL state a bundle keeps ON the kernel's context, by key: two kernels in one process (tests, a
    /// multi-kernel host) never share it. See [`Self::extension`].
    extensions: DashMap<&'static str, Arc<dyn std::any::Any + Send + Sync>>,
    /// CONNECTED PEER KERNELS — guid → the LIVE routes to it (a set per guid: the
    /// tabs of one identity are one principal).
    /// An agent on another kernel is addressed `<guid>|<agent id>`; when that guid
    /// is here, `send` hands the call to its routes and the first reply is the
    /// call's ordinary outcome. A TRANSPORT registers the peer it is connected to
    /// and unregisters it when the connection ends. See [`crate::peers`].
    pub(crate) peers: crate::peers::PeerTable,
    /// This kernel's watches of PEER agents (`<guid>|<agent>`), per guid — they
    /// outlive a connection and are asked for again when the guid reconnects.
    /// See [`crate::peers`].
    pub(crate) peer_watches: crate::peers::PeerWatchTable,
    /// The on-disk children-container dir name — `<agent>/<children_dir>/<child>`
    /// for EVERY agent of this tree. The root record declares it (a
    /// self-describing layout sets e.g. `host_agents`); [`Self::load`] reads it,
    /// default `agents`.
    children_dir: RwLock<String>,
    /// The compiled grants (#851): Cedar's capped answers per agent, recompiled
    /// by [`Self::register`], [`Self::unregister`] and every `can` write. See
    /// [`crate::authz::compiled`].
    pub(crate) grants: crate::authz::compiled::Compiled,
}

/// One bound for every agent's `shutdown` dispatch.
/// The verbs [`Kernel::announce`] tells an agent: its lifecycle, nothing else.
const LIFECYCLE_VERBS: [&str; 2] = ["boot", "shutdown"];

/// THE WHOLE BUDGET OF A GRACEFUL STOP: sized so a stop fits a 120 s preemption notice (a cloud
/// provider's spot reclaim). The sum of the limits below, at their worst, is it:
/// [`QUIET_TIMEOUT`] (15 s: the drain, with the agents' `shutdown` verbs inside it) +
/// [`SETTLE_TIMEOUT`] (5 s) + the three FLUSH STEPS ([`FLUSH_STEP_TIMEOUT`], 30 s each: the
/// root's `flush_pending`, the last flush, the flusher's stop) + the WHOLE `on_shutdown` walk,
/// whose hooks share one limit ([`SHUTDOWN_VERB_TIMEOUT`], 5 s) + the host's checkpoint of its
/// stores after it (the same 5 s). A host that cuts a stop (the shells' `STOP_GRACE`) cuts at this.
pub const STOP_BUDGET: std::time::Duration = std::time::Duration::from_secs(120);

/// How long one FLUSH STEP of a stop may take, in seconds: the root's `flush_pending` (the
/// records), the last flush of the execution rows, and the stop of the flusher (its last
/// rows); the id bound's write on the hot path too. A step that is still running then is given
/// up on and named in the log, so a stop ends in a known time even when a store call is stuck.
pub const FLUSH_STEP_TIMEOUT: f64 = 30.0;
/// How long each other step of a stop may take, in seconds: an agent's `shutdown` verb, the
/// `on_shutdown` walk as a whole (each hook gets what is left of it; one that starts after it
/// ran out still runs until it first waits), and a host's checkpoint of its stores.
pub const SHUTDOWN_VERB_TIMEOUT: f64 = 5.0;
/// How long in-flight work may take to finish, from the start of the drain, before what
/// remains is cancelled: the quiesce limit of a headless or server stop, what the 120 s
/// budget leaves once every later step is given its limit.
pub const QUIET_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);
/// The quiesce limit of an INTERACTIVE quit (a person at the TUI, the app's quit, its folder
/// switch): running calls get this long to finish, then the stop hurries ([`Kernel::hurry_shutdown`]:
/// what remains is cancelled and settled, and the rows are flushed). Headless and server stops
/// keep the full [`QUIET_TIMEOUT`] of the 120 s budget.
pub const INTERACTIVE_QUIET: std::time::Duration = std::time::Duration::from_secs(10);
/// How long a cancelled batch may take to record its ending.
const SETTLE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

impl Default for Kernel {
    fn default() -> Self {
        Self::new()
    }
}

impl Kernel {
    /// Empty kernel — no agents, no root, [`StorageMode::InMemory`]. The `Disk` mode is opt-in via
    /// [`Self::with_storage`]; the no-arg ctor keeps the existing
    /// per-test default (these tests never persist).
    pub fn new() -> Self {
        Self::with_storage(StorageMode::InMemory)
    }

    /// Empty kernel with a specific [`StorageMode`]. Used by
    /// [`crate::bootstrap::bootstrap`] to pick `Disk` or `InMemory`
    /// based on caller options.
    pub fn with_storage(storage: StorageMode) -> Self {
        let state_subscribers: Arc<StateSubs> = Arc::new(RwLock::new(Vec::new()));
        Self {
            agents: DashMap::new(),
            agent_order: RwLock::new(Vec::new()),
            inboxes: DashMap::new(),
            state_subscribers,
            state_taps: std::sync::atomic::AtomicUsize::new(0),
            next_subscriber: AtomicU64::new(1),
            bundles: BundleRegistry::new(),
            root: ArcSwapOption::const_empty(),
            storage,
            shutdown: Notify::new(),
            draining: std::sync::atomic::AtomicBool::new(false),
            record_writer: std::sync::Mutex::new(None),
            shutdown_complete: std::sync::atomic::AtomicBool::new(false),
            hurried: std::sync::atomic::AtomicBool::new(false),
            tasks: TaskTable::new(),
            ledger: crate::ledger::Ledger::default(),
            rows: crate::rows::RowStore::new(),
            exec: crate::executions::ExecState::default(),
            defers: crate::send::DeferTable::default(),
            extensions: DashMap::new(),
            peers: std::sync::Mutex::new(std::collections::BTreeMap::new()),
            peer_watches: std::sync::Mutex::new(std::collections::BTreeMap::new()),
            children_dir: RwLock::new(crate::declared::record::children_dir(
                &serde_json::Map::new(),
            )),
            grants: crate::authz::compiled::Compiled::new(),
        }
    }

    /// The children-container dir name of this tree.
    #[must_use]
    pub fn children_dir_name(&self) -> String {
        self.children_dir
            .read()
            .expect("children_dir poisoned")
            .clone()
    }

    /// Where `agent`'s children live:
    /// `<root_path>/<ctx.children_dir>`.
    #[must_use]
    pub fn children_dir_of(&self, agent: &Agent) -> PathBuf {
        agent.root_path.join(self.children_dir_name())
    }

    /// The bundle state kept ON this kernel under `key`, created on first use.
    /// One kernel's value is never another kernel's, even in one process.
    ///
    /// # Panics
    /// When `key` was first created with a different type — a programming error.
    pub fn extension<T: Default + Send + Sync + 'static>(&self, key: &'static str) -> Arc<T> {
        let any = self
            .extensions
            .entry(key)
            .or_insert_with(|| Arc::new(T::default()) as Arc<dyn std::any::Any + Send + Sync>)
            .clone();
        any.downcast::<T>()
            .unwrap_or_else(|_| panic!("kernel extension {key:?} holds another type"))
    }

    /// Patch an agent's meta: the meta
    /// is merged, and the `updated` state event (the CHANGED KEYS) is what drives
    /// a loader to re-persist the record. No disk write here. `None` when no such
    /// agent.
    ///
    /// KERNEL BOOKKEEPING ONLY (crate-private): no check runs. A patch carrying
    /// `can` writes nothing and answers `None`: lines change only through
    /// [`Self::edit_can`]. A bundle changes its own fields with `update_agent`
    /// sent as itself.
    pub(crate) fn update(
        &self,
        id: &AgentId,
        patch: serde_json::Map<String, Value>,
    ) -> Option<crate::agent::AgentRecord> {
        if patch.contains_key("can") {
            return None;
        }
        let agent = self.agents.get(id).map(|e| Arc::clone(&e))?;
        let changed: Vec<Value> = patch.keys().map(|k| Value::String(k.clone())).collect();
        let rec = agent.update_meta(patch);
        let mut ev = serde_json::Map::new();
        ev.insert("agent_id".to_string(), Value::String(id.0.clone()));
        ev.insert("kind".to_string(), Value::String("updated".to_string()));
        ev.insert("changed".to_string(), Value::Array(changed));
        self.publish_state(Value::Object(ev));
        Some(rec)
    }

    /// Edit agent `id`'s `can` as the operator (the shell, the cold boot, the
    /// kernel's own bookkeeping): `edit` gets the `can` map (empty when absent) and
    /// the record, and answers whether it changed it (or refuses). It runs as ONE
    /// step under the record's lock, and the write and the recompile of the
    /// grants are one step under the grants writer lock
    /// ([`Kernel::grants_write_can`]), so `edit` must not reach the gate. The
    /// write-time checks run on the edited `can`:
    /// its legal shape ([`crate::lifecycle::bad_can`]), the common record's shape
    /// and the bundle's `validate_meta`. A change publishes `updated` with
    /// `changed: ["can"]`, which drives the root loader's persist, and the lines
    /// below `id` that are no longer live go ([`crate::authz::glue::prune_below`]).
    /// An agent's own write of a `can` is `update_agent` (`send::kernel_verbs`),
    /// never this.
    ///
    /// `Err` when there is no such agent or a check refuses.
    pub(crate) fn edit_can(
        &self,
        id: &AgentId,
        edit: impl FnOnce(
            &mut serde_json::Map<String, Value>,
            &serde_json::Map<String, Value>,
        ) -> Result<bool, String>,
    ) -> Result<bool, String> {
        let text = |r: &Value| crate::refusal::error_text(r).unwrap_or_default();
        let Some(agent) = self.agents.get(id).map(|e| Arc::clone(&e)) else {
            return Err(crate::refusal::text("kernel.no_such_agent", &[]));
        };
        let handler = agent.handler_module.clone();
        // the same write-time checks update_agent makes, on the edited `can`
        let judge = |can: &serde_json::Map<String, Value>,
                     meta: &serde_json::Map<String, Value>|
         -> Result<(), String> {
            let mut patch = serde_json::Map::new();
            patch.insert("can".to_string(), Value::Object(can.clone()));
            if let Some(why) = crate::lifecycle::bad_can(&patch) {
                return Err(why);
            }
            if let Err(refused) = crate::declared::bare_record::check("edit_can", &patch) {
                return Err(text(&refused));
            }
            if let Some(hm) = handler.as_deref() {
                if let Some(bundle) = self.bundles.get(hm) {
                    if let Some(why) = bundle.validate_meta(&patch, meta) {
                        return Err(why.to_string());
                    }
                }
            }
            Ok(())
        };
        // the write and the recompile are one step under the grants writer
        // lock (#1066)
        let changed = self.grants_write_can(id, || {
            let r = agent.edit_can(|can, meta| {
                if !edit(can, meta)? {
                    return Ok(false);
                }
                judge(can, meta)?;
                Ok(true)
            });
            let changed = r == Ok(true);
            (r, changed)
        })?;
        if changed {
            let mut ev = serde_json::Map::new();
            ev.insert("agent_id".to_string(), Value::String(id.0.clone()));
            ev.insert("kind".to_string(), Value::String("updated".to_string()));
            ev.insert("changed".to_string(), json!(["can"]));
            self.publish_state(Value::Object(ev));
            crate::authz::glue::prune_below(self, id);
        }
        Ok(changed)
    }

    /// THE COUNTER COMES BACK WITH THE GUID: the root record's reserved bound
    /// (`next_id`) is where this run starts, and this run's first block is
    /// reserved in memory. Never edits a record (save → load → save is
    /// identical); `kernel_start` writes the bound, and a started kernel persists
    /// every later block.
    pub fn restore_counter(&self, root_meta: &serde_json::Map<String, Value>) {
        let nid = root_meta
            .get("next_id")
            .filter(|v| !v.is_boolean())
            .and_then(Value::as_i64);
        self.rows.restore_counter(nid);
    }

    /// Signal the daemon serve loop to begin a graceful shutdown. Called
    /// by the root-only `kernel_stop` verb AFTER it has produced its
    /// ack reply, so the reply flushes over the web surface before the
    /// process exits. Idempotent — extra calls collapse to one shutdown
    /// (the serve loop awaits this once, then unwinds straight-line).
    pub fn request_shutdown(&self) {
        self.shutdown.notify_one();
    }

    /// Resolves once [`Self::request_shutdown`] has been called. The CLI
    /// daemon awaits this in its `tokio::select!` next to SIGINT/SIGTERM;
    /// when it fires, the daemon drains agents, releases `lock.yaml`, and
    /// returns `ExitCode::SUCCESS`.
    pub async fn shutdown_requested(&self) {
        self.shutdown.notified().await;
    }

    /// A second stop signal: the stop no longer waits for in-flight work to finish. What is
    /// still running is cancelled and settled as usual, then rows are flushed and the stores
    /// checkpointed. Idempotent.
    pub fn hurry_shutdown(&self) {
        self.hurried
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// Is the kernel draining? New ROOT sends are refused while it is.
    #[must_use]
    pub fn draining(&self) -> bool {
        self.draining.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Remember the record writer the root loader's `boot` installed.
    pub fn set_record_writer(&self, w: crate::persistence::PersistWriter) {
        *self.record_writer.lock().expect("writer poisoned") = Some(w);
    }

    /// Forget it (the writer stopped).
    pub fn clear_record_writer(&self) {
        *self.record_writer.lock().expect("writer poisoned") = None;
    }

    /// Queue a record for the root loader's writer with NO state event — the
    /// id-block reservation inside the silent ledger flush. A no-op
    /// when no loader has booted.
    pub(crate) fn mark_record_dirty(&self, id: &AgentId) {
        let w = self.record_writer.lock().expect("writer poisoned").clone();
        if let Some(w) = w {
            w.mark_dirty(self, id);
        }
    }

    /// Whether `id`'s last record write did not land; `true` when no loader has booted
    /// (nothing says it landed).
    pub(crate) fn record_write_failed(&self, id: &AgentId) -> bool {
        let w = self.record_writer.lock().expect("writer poisoned").clone();
        w.is_none_or(|w| w.failed(id))
    }

    /// The `next_id` the last LANDED write of `id`'s record carried, at least (#1153):
    /// what the disk holds, not the meta in RAM. `None` when none landed, or no record
    /// writer runs.
    pub(crate) fn record_landed_next_id(&self, id: &AgentId) -> Option<i64> {
        let w = self.record_writer.lock().expect("writer poisoned").clone();
        w.and_then(|w| w.landed_next_id(id))
    }

    /// Wake the record writer when a record's last write did not land: it is queued, and
    /// nothing else wakes the writer before the next change.
    pub(crate) fn retry_records(&self) {
        let w = self.record_writer.lock().expect("writer poisoned").clone();
        if let Some(w) = w {
            w.retry_failed();
        }
    }

    /// Drain the record writer's dirty set NOW. A no-op
    /// when no loader has booted (nothing is queued and nothing would land). A
    /// write that did not land is said in the log and stays queued for the next drain.
    pub async fn flush_records(self: &Arc<Self>) {
        let w = self.record_writer.lock().expect("writer poisoned").clone();
        if let Some(w) = w {
            if let Err(e) = w.flush(self).await {
                crate::elog!("  [kernel] {e}");
            }
        }
    }

    /// GRACEFUL TREE-WIDE PROCESS SHUTDOWN.
    ///
    /// [`Self::shutdown_agents`] (drain, the `shutdown` verb, quiet), then the
    /// ROOT bundle's `flush_pending` — awaited BEFORE the teardown walk, so the
    /// persister can write its last window while its provider child is still
    /// alive — then the DEPTH-FIRST `on_shutdown` walk that frees OS resources
    /// (PTYs, subprocesses, sockets) without touching records or disk. The tree
    /// survives, so the next boot rehydrates cleanly.
    ///
    /// IDEMPOTENT: a second call does nothing.
    pub async fn shutdown(self: &Arc<Self>) {
        self.shutdown_within(QUIET_TIMEOUT).await;
    }

    /// [`Self::shutdown`], with running calls given `quiet` (from the start of the drain) to
    /// finish before the stop hurries: [`INTERACTIVE_QUIET`] for a person waiting at a quit.
    /// Every later step is the same.
    pub async fn shutdown_within(self: &Arc<Self>, quiet: std::time::Duration) {
        if self
            .shutdown_complete
            .swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            return;
        }
        let Some(root) = self.root() else { return };
        self.drain_within(quiet).await;
        if let Some(bundle) = root
            .handler_module
            .as_deref()
            .and_then(|hm| self.bundles.get(hm))
        {
            // Its writes are the kernel's own traffic (the hook runs in the shutdown
            // context): written while draining, the store would
            // answer "draining" and the last records would never land.
            match Self::bounded(crate::send::with_shutdown(
                bundle.flush_pending(&root.id, self),
            ))
            .await
            {
                Some(Err(e)) => crate::elog!("  [shutdown] flush_pending raised: {e}"),
                Some(Ok(_)) => {}
                None => crate::elog!(
                    "  [shutdown] flush_pending did not finish in {FLUSH_STEP_TIMEOUT} s: given up"
                ),
            }
        }
        if self.started() {
            // THE LAST EXECUTION ROWS, while the store is still alive: everything
            // settled by the drain (done, or cancelled into the dead letters)
            // lands.
            if Self::bounded(crate::send::with_shutdown(self.flush_executions()))
                .await
                .is_none()
            {
                crate::elog!("  [shutdown] the last flush did not finish in {FLUSH_STEP_TIMEOUT} s: given up");
            }
            if Self::bounded(self.stop_flusher()).await.is_none() {
                crate::elog!(
                    "  [shutdown] the flusher did not stop in {FLUSH_STEP_TIMEOUT} s: given up"
                );
            }
        }
        let walk =
            tokio::time::Instant::now() + std::time::Duration::from_secs_f64(SHUTDOWN_VERB_TIMEOUT);
        self.shutdown_walk(&root, walk).await;
    }

    /// Does this agent's bundle DECLARE `verb`: a read of the bundle's
    /// declared verbs that dispatches nothing.
    ///
    /// Read STATICALLY from [`crate::bundle::Bundle::verbs`] — the same
    /// declarations `reflect` renders — never through `send`: a dispatch would mint a
    /// message id and write a call row, a task row, a ledger execution and a
    /// watcher echo for a question that is only a table lookup.
    ///
    /// False for a bare agent and for a handler_module no registry holds.
    pub async fn advertises(self: &Arc<Self>, id: &AgentId, verb: &str) -> bool {
        let Some(agent) = self.agents.get(id).map(|e| Arc::clone(&e)) else {
            return false;
        };
        let Some(bundle) = agent
            .handler_module
            .as_deref()
            .and_then(|hm| self.bundles.get(hm))
        else {
            return false;
        };
        bundle.verbs().iter().any(|v| v.name == verb)
            || bundle
                .dynamic_verbs(&agent, self)
                .iter()
                .any(|v| v.name == verb)
    }

    /// Write agent `id`'s fields `patch` with an ordinary `update_agent` send from
    /// the current origin: in an agent's own handler that is the agent itself, so
    /// this is the one path for a bundle's own writes (self-writes are uniform: its
    /// ordinary fields only, exactly as an `update_agent` call it makes). The write
    /// is a CALL (#795): `then` gets its reply, a refusal included (the launch's at
    /// once), as a message to the writer; nothing waits for it.
    pub async fn write_own<F, Fut>(
        self: &Arc<Self>,
        id: &AgentId,
        patch: Map<String, Value>,
        then: F,
    ) where
        F: FnOnce(Value) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let mut payload = Map::new();
        payload.insert("type".to_string(), json!("update_agent"));
        payload.insert("id".to_string(), json!(id.as_str()));
        payload.extend(patch);
        let item = crate::outcome::Item::new(AgentId::from("kernel"), Value::Object(payload));
        self.call_then(item, move |out| then(out.result)).await;
    }

    /// Tell one LOADED agent a lifecycle verb (`boot`, `shutdown`) as kernel
    /// bookkeeping, ONLY when its bundle declares it: `None` when it does not
    /// (nothing to tell), and `None` for any other verb — no other verb runs as an
    /// agent from here.
    ///
    /// ONCE LOADED, A BUNDLE IS AN AGENT LIKE ANY OTHER: its handler runs with the
    /// agent ITSELF as its origin, never the operator and never its creator — the
    /// boot inside `create_agent`, the boots at `kernel_start` (the root and its
    /// store included), and after a restart are one path, so
    /// a hook has the same authority whenever it runs: the agent's own lines.
    pub async fn announce(
        self: &Arc<Self>,
        agent: &Arc<Agent>,
        payload: Value,
    ) -> Option<crate::outcome::Outcome> {
        let verb = payload
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !LIFECYCLE_VERBS.contains(&verb) {
            return None;
        }
        if !self.advertises(&agent.id, verb).await {
            return None;
        }
        Some(
            self.bookkeeping_as(agent, payload, None, Some(agent.id.clone()))
                .await,
        )
    }

    /// A flush `step`, given [`FLUSH_STEP_TIMEOUT`] seconds: its output, or `None` when it did not finish.
    pub(crate) async fn bounded<T>(step: impl std::future::Future<Output = T>) -> Option<T> {
        tokio::time::timeout(std::time::Duration::from_secs_f64(FLUSH_STEP_TIMEOUT), step)
            .await
            .ok()
    }

    /// KERNEL BOOKKEEPING on the live agent `target` on behalf of `owner`: no
    /// gate, no call row, and the handler's origin is `owner` — so a store keys
    /// the work to `owner`'s rows. The delete cascade uses it to clear a deleted
    /// agent's rows from its memory store, which no agent is granted a verb for.
    /// `None` when `target` is not a live agent.
    pub async fn bookkeeping_for(
        self: &Arc<Self>,
        target: &AgentId,
        owner: &AgentId,
        payload: Value,
    ) -> Option<crate::outcome::Outcome> {
        let agent = self.agents.get(target).map(|e| Arc::clone(&e))?;
        Some(
            self.bookkeeping_as(&agent, payload, None, Some(owner.clone()))
                .await,
        )
    }

    /// DEPTH-FIRST `on_shutdown`, children before their parent. A hook that
    /// errors is printed and the walk continues — teardown is not refusable.
    fn shutdown_walk<'a>(
        self: &'a Arc<Self>,
        agent: &'a Arc<Agent>,
        deadline: tokio::time::Instant,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            for cid in agent.child_ids() {
                if let Some(child) = self.agents.get(&cid).map(|e| Arc::clone(&e)) {
                    self.shutdown_walk(&child, deadline).await;
                }
            }
            let Some(hm) = agent.handler_module.as_deref() else {
                return;
            };
            let Some(bundle) = self.bundles.get(hm) else {
                // The bundle is looked up to find its hook, and the log SAYS when it
                // cannot be: an agent whose bundle this runtime
                // lacks is named in the log, not skipped silently.
                crate::elog!(
                    "  [shutdown] {} import {} raised: {}",
                    agent.id.0,
                    fantastic_bundle::quote_str(hm),
                    crate::send::no_module_named(hm)
                );
                return;
            };
            // The text is "hook raised", not "on_shutdown
            // raised".
            // THE WALK SHARES ONE LIMIT: a hung hook leaves the later ones what is left of
            // it, so the stop stays inside STOP_BUDGET (a hook is always polled once)
            match tokio::time::timeout_at(deadline, bundle.on_shutdown(&agent.id, self)).await {
                Ok(Err(e)) => crate::elog!("  [shutdown] {} hook raised: {e}", agent.id.0),
                Ok(Ok(())) => {}
                Err(_) => crate::elog!(
                    "  [shutdown] {} hook did not finish inside the walk's {SHUTDOWN_VERB_TIMEOUT} s: given up",
                    agent.id.0
                ),
            }
        })
    }

    /// THE AGENT HALF OF A GRACEFUL STOP — also the `shutdown_agents` kernel
    /// verb.
    ///
    /// 1. DRAIN: new roots are refused; sends with a live parent task still pass.
    /// 2. `shutdown` VERB: every live agent is told, all at once, bounded. For
    ///    an AI it is a message ("the kernel is stopping; persist what matters");
    ///    its tools work, because the kernel keeps serving.
    /// 3. QUIET: wait for the task table to empty (keepalive loops excepted),
    ///    bounded; the rest is cancelled through the normal `cancel_task` path,
    ///    so `on_cancel` hooks run and subtrees die with their roots.
    ///
    /// Idempotent: a second call answers the same shape and shuts nothing new.
    /// The kernel keeps serving afterwards — reads, `ledger`, the flusher —
    /// until the process exits.
    ///
    /// WHO GETS TOLD is `advertises("shutdown")`: does this agent's
    /// bundle DECLARE the verb. The declaration lives in
    /// the bundle's own reflect map, so the read is [`Self::advertises`]: the
    /// handler is called DIRECTLY, with no message id, no call row, no task
    /// table entry, no ledger execution and no watcher fanout.
    ///
    /// Going through `send` would write one `call`/`reflect` row per agent per
    /// shutdown — plus, through `apply_reflect_flags`, an `internal` roster row
    /// on every node of the tree, which a direct call avoids.
    pub async fn shutdown_agents(self: &Arc<Self>) -> Value {
        self.drain_within(QUIET_TIMEOUT).await
    }

    /// [`Self::shutdown_agents`] with the quiesce limit `quiet`.
    pub(crate) async fn drain_within(self: &Arc<Self>, quiet: std::time::Duration) -> Value {
        let deadline = tokio::time::Instant::now() + quiet;
        self.draining
            .store(true, std::sync::atomic::Ordering::SeqCst);
        // Not every agent: a bundle that merely ACCEPTS the verb as a lifecycle
        // no-op is not asking to be told, and a face that treats it as a
        // teardown must never be told by the stop it is carrying (the web
        // listener).
        let all: Vec<AgentId> = self.agent_ids();
        let mut targets: Vec<AgentId> = Vec::new();
        for id in &all {
            if self.advertises(id, "shutdown").await {
                targets.push(id.clone());
            }
        }
        let mut shut: Vec<String> = Vec::new();
        if !targets.is_empty() {
            // KERNEL BOOKKEEPING: each agent's handler is run directly
            // ([`Self::bookkeeping`]) — no gate, so every advertising agent is told
            // at any depth, whoever's dispatch carries the stop — all at once,
            // each bounded, and EXEMPT FROM THE DRAIN GATE: this IS the shutdown.
            let tell = |id: &AgentId| {
                let agent = self.agents.get(id).map(|e| Arc::clone(&e));
                async move {
                    let Some(agent) = agent else {
                        return crate::outcome::Status::Failed;
                    };
                    let told = self.bookkeeping(&agent, json!({"type": "shutdown"}), None);
                    match tokio::time::timeout(
                        std::time::Duration::from_secs_f64(SHUTDOWN_VERB_TIMEOUT),
                        told,
                    )
                    .await
                    {
                        Ok(o) => o.status,
                        Err(_) => crate::outcome::Status::TimedOut,
                    }
                }
            };
            let outs = crate::send::with_shutdown(futures_util::future::join_all(
                targets.iter().map(tell),
            ))
            .await;
            for (id, status) in targets.iter().zip(outs) {
                if status == crate::outcome::Status::Completed {
                    shut.push(id.0.clone());
                }
            }
        }
        // The dispatch running THIS verb is in the table too; it is not
        // pending work — nor is the chain carrying it (over a wire, the leg's
        // `inbound_call` is its root: cancelling it cancels this verb's own reply).
        let mine = self.tasks.carriers(crate::tasks::current_task());
        // QUIET WAITS ON DISPATCHES, AND ON WHAT THEIR SETTLES STILL DO (between two steps
        // of a chain no dispatch is open) — a forked service loop never settles. Nothing is
        // cancelled while it waits: the limit runs from the start of the drain.
        while tokio::time::Instant::now() < deadline
            && !self.hurried.load(std::sync::atomic::Ordering::SeqCst)
            && (!self.tasks.pending_dispatches(&mine).is_empty() || self.tasks.finishing(&mine))
        {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let mut cancelled: Vec<Value> = Vec::new();
        for tid in self.tasks.pending(&mine) {
            // ROOTS ONLY: the subtree dies with its root, so cancelling a child
            // here would race the parent's own teardown. A call whose parent has
            // ended has no root to die with.
            if !self.tasks.is_root(&tid) && !self.tasks.is_orphan_dispatch(&tid) {
                continue;
            }
            let out = self.cancel_task(&tid).await;
            if let Some(killed) = out.get("killed").and_then(Value::as_array) {
                cancelled.extend(killed.iter().cloned());
            }
        }
        // EVERY CALL SETTLES before this returns. A killed dispatch's batch records
        // its `cancelled` outcome (and its settle row) a few turns after the abort;
        // the stop that follows flushes the last rows, so it must not start before
        // those endings exist. Bounded: a batch that never settles is not waited
        // on forever. AND EVERY SETTLE IS HANDED ON: its continuation (a chat storing the
        // reply its call got) runs before the last flush too.
        let deadline = tokio::time::Instant::now() + SETTLE_TIMEOUT;
        while tokio::time::Instant::now() < deadline
            && (self.tasks.finishing(&mine)
                || self
                    .ledger
                    .unsettled()
                    .iter()
                    .any(|eid| !self.tasks.contains(&crate::tasks::TaskId(*eid))))
        {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        json!({"drained": true, "shut": shut, "cancelled": cancelled})
    }

    /// Register an agent in the flat index. NO INBOX.
    ///
    /// An agent does not get a queue merely by existing: a minted queue nobody
    /// reads would let `watch` mirror into it forever. [`Self::ensure_inbox`] IS
    /// the reader registration, and every caller of it drains what it gets.
    pub(crate) fn register(&self, agent: Arc<Agent>) {
        // Re-registering an id keeps its place.
        {
            let mut order = self.agent_order.write().expect("agent order poisoned");
            if !order.contains(&agent.id) {
                order.push(agent.id.clone());
            }
        }
        crate::lifecycle::undelete(self, &agent.id);
        self.grants_register(&agent);
    }

    /// The renderer of agent `id`: its bundle's, for its record ([`crate::Handler::renderer`]);
    /// `None` when its bundle has none or `id` is no agent here. The `renderer` kernel
    /// verb answers it to a caller holding a line on `id`. A py_agent's renderer is a
    /// file read: call it off the async runtime.
    #[must_use]
    pub fn renderer_of(&self, id: &str) -> Option<String> {
        let rec = self.resolve_target(id)?.record();
        let hm = rec.handler_module.clone()?;
        self.bundles.get(&hm)?.renderer(&rec.meta)
    }

    /// The ratatui view of agent `id`: its bundle's, for its record ([`crate::Handler::ratatui`]);
    /// when its bundle ships none, the record's own `view.ratatui` (the view as JSON data
    /// on the record); `None` when neither exists or `id` is no agent here. The `renderer`
    /// kernel verb answers it beside the renderer, under the same line.
    #[must_use]
    pub fn ratatui_of(&self, id: &str) -> Option<String> {
        let rec = self.resolve_target(id)?.record();
        let shipped = rec
            .handler_module
            .as_ref()
            .and_then(|hm| self.bundles.get(hm)?.ratatui(&rec.meta));
        shipped.or_else(|| serde_json::to_string(rec.meta.get("view")?.get("ratatui")?).ok())
    }

    /// Resolve a `send`-style operand end to end: `"kernel"` names the root;
    /// otherwise a literal id. `None` when it names no live agent. The ONE place
    /// `send`'s target (text or binary item), `create_agent`'s `parent_id` and
    /// the gate's operand resolution all go through, so they cannot drift on
    /// what "the same id" resolves to.
    #[must_use]
    pub fn resolve_target(&self, raw_id: &str) -> Option<Arc<Agent>> {
        if raw_id == "kernel" {
            return self.root();
        }
        self.agents
            .get(&AgentId::from(raw_id))
            .map(|e| Arc::clone(&e))
    }

    /// Register `id` as a READER and hand back its queue.
    ///
    /// This call IS the registration: a queue exists iff someone called this to
    /// get one, and every caller that does drains it (the WS proxy for a
    /// synthetic browser client, exec_bridge for a relay proxy, a test asserting
    /// on traffic). Idempotent, so a reader may call it defensively before every
    /// read — a second call reads the SAME queue, never a fresh one.
    pub fn ensure_inbox(&self, id: &AgentId) -> crate::inbox::InboxReceiver {
        use dashmap::mapref::entry::Entry;
        match self.inboxes.entry(id.clone()) {
            // another read half on the live queue; a queue whose readers are
            // all gone (closed, checked under the queue's own lock) is no
            // inbox: a fresh one
            Entry::Occupied(mut e) => match e.get().receiver() {
                Some(rx) => rx,
                None => {
                    let (tx, rx) = crate::inbox::inbox();
                    e.insert(tx);
                    rx
                }
            },
            Entry::Vacant(e) => {
                let (tx, rx) = crate::inbox::inbox();
                e.insert(tx);
                rx
            }
        }
    }

    /// Drop `id`'s inbox — the reader is gone (a browser disconnected, a relay
    /// proxy was released). Idempotent.
    pub fn remove_inbox(&self, id: &AgentId) {
        if let Some((_, tx)) = self.inboxes.remove(id) {
            tx.close();
        }
    }

    /// Every registered id, in REGISTRATION ORDER.
    ///
    /// The one ordered view of [`Self::agents`]. Readers that answer a caller
    /// (the shutdown sweep, the snapshot) go through here; a
    /// reader that only needs membership or a lookup uses `agents` directly.
    pub fn agent_ids(&self) -> Vec<AgentId> {
        self.agent_order
            .read()
            .expect("agent order poisoned")
            .clone()
    }

    /// True when an agent with this id is in the tree.
    #[must_use]
    pub fn exists(&self, id: &str) -> bool {
        self.agents.contains_key(&AgentId::from(id))
    }

    /// Unregister an agent + drop its inbox. Caller has already run
    /// the bundle's `on_delete` hook + rmtreed the dir.
    pub(crate) fn unregister(&self, id: &AgentId) {
        self.remove_inbox(id);
        let gone = self.agents.remove(id);
        self.agent_order
            .write()
            .expect("agent order poisoned")
            .retain(|a| a != id);
        if let Some((_, a)) = gone {
            self.grants_unregister(&a);
        }
        // A deleted agent watches no more: each agent it watched drops it and tells
        // that a watcher left, as for an `unwatch`.
        let watched: Vec<Arc<Agent>> = self
            .agents
            .iter()
            .filter(|e| e.watchers().iter().any(|w| w.id == *id))
            .map(|e| Arc::clone(&e))
            .collect();
        for a in watched {
            a.remove_watcher(id);
        }
    }

    /// Cheap clone of the current root pointer (`None` until
    /// bootstrap completes).
    pub fn root(&self) -> Option<Arc<Agent>> {
        self.root.load_full()
    }

    /// Swap the root pointer atomically. Bootstrap calls this once.
    pub fn set_root(&self, root: Arc<Agent>) {
        self.root.store(Some(root));
    }

    /// The state folder this kernel was booted with: exactly what boot was
    /// given (nothing derived, absolutized or checked).
    ///
    /// # Errors
    /// An in-memory kernel has no state folder.
    pub fn state_dir(&self) -> Result<PathBuf, String> {
        match &self.storage {
            StorageMode::Disk { state_dir, .. } => Ok(state_dir.clone()),
            StorageMode::InMemory => Err(crate::refusal::text("kernel.no_state_folder", &[])),
        }
    }

    /// The work folder this kernel was booted with: exactly what boot was
    /// given. The base of every non-state disk path.
    ///
    /// # Errors
    /// An in-memory kernel has no work folder.
    pub fn work_dir(&self) -> Result<PathBuf, String> {
        match &self.storage {
            StorageMode::Disk { work_dir, .. } => Ok(work_dir.clone()),
            StorageMode::InMemory => Err(crate::refusal::text("kernel.no_work_folder", &[])),
        }
    }

    /// THE ONE RULE for a record path `raw` (a `root`, a `cwd`, a store `path`):
    /// the base folder and the path relative to it. `@state[/rel]` is under
    /// the state folder, `@self[/rel]` under the agent's own folder `own`,
    /// anything else (`""` and absolute paths included) under the work
    /// folder, with `raw` as written. The caller clamps `rel` inside `base`.
    ///
    /// # Errors
    /// No folder for the base (in-memory kernel, or `@self` with no `own`).
    pub fn record_root(&self, raw: &str, own: &Path) -> Result<(PathBuf, String), String> {
        fn under<'a>(raw: &'a str, token: &str) -> Option<&'a str> {
            let rest = raw.strip_prefix(token)?;
            if rest.is_empty() {
                Some(".")
            } else {
                rest.strip_prefix('/')
            }
        }
        if let Some(rel) = under(raw, STATE_PLACEHOLDER) {
            return Ok((self.state_dir()?, rel.to_string()));
        }
        if let Some(rel) = under(raw, SELF_PLACEHOLDER) {
            if own.as_os_str().is_empty() {
                return Err(crate::refusal::text("kernel.self_no_folder", &[]));
            }
            return Ok((own.to_path_buf(), rel.to_string()));
        }
        Ok((self.work_dir()?, raw.to_string()))
    }

    /// Push a state event to every subscriber. Keep callbacks short —
    /// they run on the dispatching task.
    ///
    /// `ts` is stamped HERE and LAST (`{**event, "ts": now}`), so
    /// every event carries the moment it was published and no caller has to
    /// remember to add one. No subscribers = no work at all.
    pub fn publish_state(&self, event: Value) {
        self.publish_state_with_body(event, None);
    }

    /// Would a state event that is no lifecycle change (traffic, a row, a drain)
    /// published now reach anyone: a tap that reads every event is registered and
    /// this is not the kernel's own silent flush. A hot path builds its event only
    /// when it would — no subscribers, no work at all.
    pub(crate) fn state_wanted(&self) -> bool {
        self.state_taps.load(Ordering::Acquire) > 0 && !crate::send::state_quiet()
    }

    /// [`Self::publish_state`] for a traffic event whose payload carried bytes:
    /// the raw body travels beside the event so a tap can rebuild the binary
    /// frame.
    pub fn publish_state_with_body(&self, event: Value, body: Option<&crate::outcome::Blob>) {
        publish_state_to(&self.state_subscribers, event, body);
    }

    /// Register a state-event tap. Returns a token the caller can
    /// pass to [`Self::remove_state_subscriber`] to detach.
    pub fn add_state_subscriber(&self, cb: StateSubscriber) -> SubscriberToken {
        self.subscribe_state(cb, true)
    }

    /// A tap of the tree's own changes alone: the `added`, `updated` and `removed`
    /// events ([`LIFECYCLE_KINDS`]). The root loader's record writer reads nothing
    /// else, so traffic is never built for it.
    pub fn add_lifecycle_subscriber(&self, cb: StateSubscriber) -> SubscriberToken {
        self.subscribe_state(cb, false)
    }

    fn subscribe_state(&self, cb: StateSubscriber, every: bool) -> SubscriberToken {
        let token = SubscriberToken(self.next_subscriber.fetch_add(1, Ordering::SeqCst));
        let mut subs = self.state_subscribers.write().expect("state subs poisoned");
        subs.push((token, cb, every));
        self.state_taps
            .store(subs.iter().filter(|s| s.2).count(), Ordering::Release);
        token
    }

    /// AN AGENT PUBLISHES WHAT IT FOLLOWS: a state tap for agent `me`. Each state event
    /// `pick` names a change of is queued (the kernel is not touched from inside its own
    /// publish); a task then makes each change, in order, into the event `me` emits on its
    /// own inbox (`publish` may answer none). [`Self::remove_state_subscriber`] with the
    /// returned token drops the tap and its queue, and the task ends; so does the kernel
    /// going away.
    pub fn publish_changes<C, P, F>(
        self: &Arc<Self>,
        me: AgentId,
        pick: P,
        mut publish: F,
    ) -> SubscriberToken
    where
        C: Send + 'static,
        P: Fn(&Value) -> Option<C> + Send + Sync + 'static,
        F: FnMut(&Arc<Kernel>, C) -> Option<Value> + Send + 'static,
    {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<C>();
        let token = self.add_state_subscriber(Arc::new(move |ev: &Value, _body| {
            if let Some(c) = pick(ev) {
                let _ = tx.send(c);
            }
        }));
        let weak = Arc::downgrade(self);
        // The task is `me`'s: it emits on its own inbox as itself (sender and
        // origin `me`), never as the operator.
        let who = me.clone();
        let work = async move {
            while let Some(c) = rx.recv().await {
                let Some(k) = weak.upgrade() else { return };
                if let Some(ev) = publish(&k, c) {
                    k.emit(&me, ev).await;
                }
            }
        };
        tokio::spawn(crate::send::CURRENT_ORIGIN.scope(
            Some(who.clone()),
            crate::send::CURRENT_SENDER.scope(Some(who), work),
        ));
        token
    }

    /// Detach a previously-registered subscriber. No-op if `token`
    /// isn't (or no longer is) registered.
    pub fn remove_state_subscriber(&self, token: SubscriberToken) {
        let mut subs = self.state_subscribers.write().expect("state subs poisoned");
        subs.retain(|(t, _, _)| *t != token);
        self.state_taps
            .store(subs.iter().filter(|s| s.2).count(), Ordering::Release);
    }

    // ── save / load — the foundation primitive both storage modes share ──

    /// Snapshot the live kernel state as a [`KernelState`] value.
    /// Both [`StorageMode::Disk`] and [`StorageMode::InMemory`]
    /// kernels produce equal output for equal in-memory state — the
    /// medium difference is irrelevant here.
    ///
    /// Pure read; the records are SORTED BY ID, so [`Self::save_json`] is byte-deterministic for
    /// equal kernel state. Ephemeral agents are skipped (they're per-process
    /// composition, never round-trip through a snapshot).
    pub fn save(&self) -> KernelState {
        // TRANSITIVELY. Dropping only the ephemeral agent ITSELF left its
        // children behind as orphans — records whose `parent_id` names an agent
        // that is not in the document — and `load()` rejects exactly that. So
        // `save()` emitted a snapshot its own loader refused.
        let ephemeral: std::collections::HashSet<AgentId> = self
            .agents
            .iter()
            .filter(|e| e.value().ephemeral)
            .map(|e| e.key().clone())
            .collect();
        let dropped = {
            let mut dropped = ephemeral.clone();
            // Walk down until nothing new is reached: a child of a dropped agent
            // is dropped, and so is ITS child.
            loop {
                let mut grew = false;
                for e in self.agents.iter() {
                    let a = e.value();
                    if dropped.contains(e.key()) {
                        continue;
                    }
                    let orphaned = a.parent_id.as_ref().is_some_and(|p| dropped.contains(p));
                    if orphaned {
                        dropped.insert(e.key().clone());
                        grew = true;
                    }
                }
                if !grew {
                    break dropped;
                }
            }
        };
        let mut agents: Vec<_> = self
            .agent_ids()
            .into_iter()
            .filter(|id| !dropped.contains(id))
            .filter_map(|id| self.agents.get(&id).map(|e| e.value().record()))
            .collect();
        // Sorted by id.
        agents.sort_by(|a, b| a.id.cmp(&b.id));
        KernelState { agents }
    }

    /// [`Self::save`] serialized to JSON. Used by [`Self::maybe_flush`]
    /// (Disk auto-sync) and by the embedding API.
    /// Output is byte-deterministic for equal kernel states.
    pub fn save_json(&self) -> String {
        serde_json::to_string(&self.save()).expect("KernelState is JSON-serializable")
    }

    /// Replace this kernel's agent tree with `state`. Drops every
    /// currently-registered agent (including their inboxes), then
    /// rebuilds from the snapshot.
    ///
    /// Does NOT fire `boot` hooks — matches the existing
    /// bootstrap's own semantics. The bootstrap caller
    /// dispatches `{type:"boot"}` to whichever agents need it
    /// (typically the web agent, or a bundle that boots paired agents,
    /// etc.). For brain-kernel-style snapshot reload, the consumer
    /// can iterate `kernel.agents` post-load and fire boot themselves
    /// if needed.
    ///
    /// Weak-load: agents whose `handler_module` isn't in this
    /// kernel's [`BundleRegistry`] are logged + skipped along with
    /// their entire subtree (a parent's missing bundle implies all
    /// its descendants are unreachable). The record is dropped from
    /// the loaded set; subsequent [`Self::save`] won't see it.
    ///
    /// Errors:
    /// - [`KernelError::InvalidSnapshot`] if the snapshot has no root, or if any
    ///   record's `parent_id` doesn't point at a record in the
    ///   snapshot.
    ///
    /// TESTS ONLY (`test-support`): the tree it builds carries every record's `can`
    /// unchecked, so no shipped crate replaces the tree through it; the kernel's
    /// own bring-up loads through [`crate::bootstrap`].
    #[cfg(any(test, feature = "test-support"))]
    pub fn load(&self, state: KernelState) -> KernelResult<()> {
        let records: Vec<Map<String, Value>> = state
            .agents
            .iter()
            .filter_map(|r| crate::jsonsafe::record_value(r).as_object().cloned())
            .collect();
        self.load_records(records)
    }

    /// [`Self::load`] for the RAW records a document holds:
    /// [`validate_records`] FIRST (a bad document is a
    /// no-op, the live tree untouched), then the children-dir name off the root
    /// record, then the tree rebuilt.
    ///
    /// Every line is checked live under its holder's parent once the tree is
    /// built ([`crate::authz::glue::check_live`]); a dead line, or one naming no
    /// record, refuses the load. Crate-private: only the kernel's own bring-up
    /// ([`crate::bootstrap`]) and the tests' `load` call it.
    pub(crate) fn load_records(&self, mut records: Vec<Map<String, Value>>) -> KernelResult<()> {
        // the texts of a record are read as at a write, before anything judges it
        for r in &mut records {
            let own = match r.get("handler_module").and_then(Value::as_str) {
                None => Some(&crate::declared::bare_record::RECORD),
                Some(hm) => self.bundles.get(hm).map(|b| b.record()),
            };
            let common = &crate::declared::record::RECORD;
            if let Some(read) = own.and_then(|own| crate::verbs::read_record(r, common, own)) {
                *r = read;
            }
        }
        validate_records(&records)?;
        let mut agents: Vec<crate::agent::AgentRecord> = Vec::with_capacity(records.len());
        for r in records {
            let mut rec: crate::agent::AgentRecord = serde_json::from_value(Value::Object(r))
                .map_err(|e| KernelError::InvalidSnapshot(e.to_string()))?;
            // the bundle's fields under the record's own, as at `create_agent`
            // (`crate::inherit`): a record names its kind and what it changes;
            // its `can` is its own, never a bundle default
            if let Some(hm) = rec.handler_module.clone() {
                crate::inherit::apply_loaded(&self.bundles, &hm, &mut rec.meta);
            }
            agents.push(rec);
        }
        let state = KernelState { agents };
        // The root record declares this tree's children-dir name (default
        // "agents") — set BEFORE the build, since every agent derives its
        // address from it.
        if let Some(root) = state.agents.iter().find(|r| r.parent_id.is_none()) {
            *self.children_dir.write().expect("children_dir poisoned") =
                crate::declared::record::children_dir(&root.meta);
        }

        // Drop the current tree. Inboxes close as their senders are
        // dropped from the DashMap (subscribers see the channel
        // closing and clean up). The compiled grants go with the tree.
        self.grants_clear();
        self.agent_order
            .write()
            .expect("agent order poisoned")
            .clear();
        for e in self.inboxes.iter() {
            e.value().close();
        }
        self.inboxes.clear();
        self.root.store(None);

        // Compute the per-agent on-disk root_path. Disk mode roots at the
        // storage mode's state dir (the state folder boot was given);
        // children nest under `agents/<id>/`. InMemory mode uses an empty
        // PathBuf (never read).
        let disk_root: Option<PathBuf> = self.storage.state_dir().map(Path::to_path_buf);

        // Two-pass: build all Agent structs first (parent_id strings
        // only), then wire parent/child Arc references. The
        // weak-load skip happens in the first pass — a record whose
        // handler_module isn't registered is dropped, along with any
        // descendant whose ancestor chain hits the dropped record.
        let mut by_id: std::collections::HashMap<String, Arc<Agent>> =
            std::collections::HashMap::new();
        let mut skip_ids: std::collections::HashSet<String> = std::collections::HashSet::new();

        // Topologically order: roots first, then BFS by ancestor depth.
        // Simpler approach: iterate; if a record's parent_id is a
        // skipped id, skip this one too. Repeat until no progress.
        // For sane snapshots (≤ a few thousand records) the cost is
        // O(N * depth), negligible.
        let mut pending: Vec<&crate::agent::AgentRecord> = state.agents.iter().collect();
        // Sort so parents always precede children when parent_id is
        // None or refers to an earlier record. Simple stable sort by
        // (parent_depth, id) — implemented by a multi-pass walk.
        let mut made_progress = true;
        while made_progress && !pending.is_empty() {
            made_progress = false;
            let mut next: Vec<&crate::agent::AgentRecord> = Vec::new();
            for rec in pending.drain(..) {
                let parent_id = rec.parent_id.clone();
                if let Some(pid) = parent_id.as_ref() {
                    if skip_ids.contains(pid) {
                        // Cascade skip — parent was dropped (weak-load). SAID for each
                        // one: an agent missing from a run is never missing from its log.
                        crate::elog!(
                            "[kernel] skipping agent {}: the agent it is under, {pid}, was skipped",
                            rec.id,
                        );
                        skip_ids.insert(rec.id.clone());
                        made_progress = true;
                        continue;
                    }
                    if !by_id.contains_key(pid) {
                        // Parent not yet processed — re-queue.
                        next.push(rec);
                        continue;
                    }
                }

                // Weak-load: refuse this record if its handler_module
                // isn't registered. Root has no handler_module so
                // always loads.
                if let Some(hm) = rec.handler_module.as_deref() {
                    if let Some(b) = self.bundles.get(hm) {
                        // A field the record's bundle would refuse at a write (one it no
                        // longer has) loads as it is and does nothing: said here, by name
                        if let Err(r) = b.check_record("load", &rec.meta) {
                            crate::elog!(
                                "[kernel] agent {}: {}",
                                rec.id,
                                crate::refusal::error_text(&r).unwrap_or_default(),
                            );
                        }
                    } else {
                        crate::elog!(
                            "[kernel] skipping agent {}: bundle {} not installed in this runtime",
                            rec.id,
                            hm,
                        );
                        skip_ids.insert(rec.id.clone());
                        made_progress = true;
                        continue;
                    }
                }

                // Construct the root_path. Disk mode: agent path is
                // `<workdir>/.fantastic[/agents/<id>]*` walking up the
                // parent chain. InMemory mode: empty PathBuf.
                let root_path = match (&disk_root, rec.parent_id.as_ref()) {
                    // Disk root.
                    (Some(disk), None) => disk.clone(),
                    // Disk child — reuse parent's already-composed
                    // root_path so we get `<disk>/agents/<id1>/agents/<id2>/...`.
                    (Some(_), Some(pid)) => self
                        .children_dir_of(by_id.get(pid).expect("parent processed before child"))
                        .join(&rec.id),
                    // InMemory — root_path is never read; empty sentinel.
                    (None, _) => PathBuf::new(),
                };

                let agent = Agent::new(
                    AgentId::from(rec.id.as_str()),
                    rec.handler_module.clone(),
                    rec.parent_id.as_ref().map(|s| AgentId::from(s.as_str())),
                    rec.meta.clone(),
                    root_path,
                    false, // not ephemeral — ephemeral agents are never in a snapshot
                );
                self.register(Arc::clone(&agent));
                by_id.insert(rec.id.clone(), Arc::clone(&agent));

                // Wire parent → child Arc.
                if let Some(pid) = &rec.parent_id {
                    if let Some(parent_arc) = by_id.get(pid) {
                        parent_arc.add_child(Arc::clone(&agent));
                    }
                } else {
                    self.set_root(Arc::clone(&agent));
                }

                made_progress = true;
            }
            pending = next;
        }

        if !pending.is_empty() {
            // Cycle or orphan whose parent never appeared (shouldn't
            // happen — validation above caught this).
            return Err(KernelError::InvalidSnapshot(crate::refusal::text(
                "kernel.unresolved",
                &[("n", &pending.len().to_string())],
            )));
        }
        // THE LOAD CHECK (#918): every line of every record is live under its
        // parent (the cap), and names an agent of the document. A record that fails
        // refuses the load, naming the record and the line; the half-built tree goes.
        let known: std::collections::HashSet<String> =
            state.agents.iter().map(|r| r.id.clone()).collect();
        for a in by_id.values() {
            let can = a
                .meta
                .read()
                .expect("meta lock poisoned")
                .get("can")
                .cloned();
            let Some(can) = can else { continue };
            if let Err(why) = crate::authz::glue::check_live(
                self,
                a.id.as_str(),
                a.parent_id.as_ref(),
                &can,
                Some(&known),
            ) {
                self.grants_clear();
                self.agent_order
                    .write()
                    .expect("agent order poisoned")
                    .clear();
                for e in self.inboxes.iter() {
                    e.value().close();
                }
                self.inboxes.clear();
                self.root.store(None);
                return Err(KernelError::InvalidSnapshot(why));
            }
        }
        if let Some(root) = state.agents.iter().find(|r| r.parent_id.is_none()) {
            self.restore_counter(&root.meta);
        }

        Ok(())
    }

    /// JSON-string form of [`Self::load`]. Parses then loads. Tests only, as
    /// [`Self::load`].
    #[cfg(any(test, feature = "test-support"))]
    pub fn load_json(&self, json: &str) -> KernelResult<()> {
        let state: KernelState = serde_json::from_str(json)
            .map_err(|e| KernelError::InvalidSnapshot(format!("parse: {e}")))?;
        self.load(state)
    }

    /// Synchronous read of every loaded agent's identity + in-flight handler
    /// count. A state watcher's own
    /// bootstrap reads it cut to what it covers
    /// ([`Self::state_watch_snapshot`]). No queue puts, no fanout.
    ///
    /// Each entry: `{agent_id, name, backlog}`. REGISTRATION ORDER, with each agent's real backlog.
    pub fn state_snapshot(&self) -> Vec<Value> {
        self.agent_ids()
            .into_iter()
            .filter_map(|id| self.agents.get(&id).map(|e| Arc::clone(&e)))
            .map(|a| {
                let name = a.name_or_id();
                json!({
                    "agent_id": a.id.0,
                    "name": name,
                    "backlog": a.in_flight(),
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests;

/// Validate a flat record list before anything is torn down; `Ok` names the one
/// root. Checks, in order: a falsy id, the id rule a create declares (`AGENT_ID_PATTERN`), the
/// reserved keys (sorted), a duplicate, not exactly one root, a parent outside
/// the set, and records unreachable from the root.
///
/// # Errors
/// [`KernelError::InvalidSnapshot`] carrying the snapshot error text.
pub fn validate_records(records: &[Map<String, Value>]) -> KernelResult<String> {
    use fantastic_bundle::{py_repr_value, quote_str};
    let bad = |m: String| Err(KernelError::InvalidSnapshot(m));
    let mut ids: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut roots: Vec<String> = Vec::new();
    for r in records {
        let Some(rid) = r
            .get("id")
            .filter(|v| v.as_str().is_some_and(|s| !s.is_empty()))
        else {
            return bad(crate::refusal::text("kernel.record_no_id", &[]));
        };
        // THE SAME ID RULE AS A CREATE: a record edited on disk to carry the
        // reserved `kernel`, a foreign `guid|agent`, or a path-walking id is
        // refused here, before the live tree is torn down.
        if let Err(refused) = crate::verbs::check_agent_id("load", "id", rid.as_str().unwrap_or(""))
        {
            return bad(format!(
                "record {}: {}",
                py_repr_value(rid),
                refused
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
            ));
        }
        let rid = rid
            .as_str()
            .expect("the id pattern passed a str")
            .to_string();
        if rid == crate::refusal::RESERVED_ID {
            return bad(crate::refusal::text(
                "kernel.reserved_id",
                &[("id", &quote_str(&rid))],
            ));
        }
        // RESERVED KEYS: constructor parameters, not meta.
        let mut reserved: Vec<&str> = crate::agent::RESERVED_RECORD_KEYS
            .iter()
            .copied()
            .filter(|k| r.contains_key(*k))
            .collect();
        if !reserved.is_empty() {
            reserved.sort_unstable();
            let listed: Vec<String> = reserved.iter().map(|k| quote_str(k)).collect();
            return bad(crate::refusal::text(
                "kernel.reserved_keys",
                &[("id", &quote_str(&rid)), ("keys", &listed.join(", "))],
            ));
        }
        if let Some(why) = crate::lifecycle::bad_can(r) {
            return bad(format!("record {}: {why}", quote_str(&rid)));
        }
        if !ids.insert(rid.clone()) {
            return bad(crate::refusal::text(
                "kernel.duplicate_id",
                &[("id", &quote_str(&rid))],
            ));
        }
        if r.get("parent_id").is_none_or(Value::is_null) {
            roots.push(rid);
        }
    }
    if roots.is_empty() {
        return bad(crate::refusal::text("kernel.snapshot_no_root", &[]));
    }
    if roots.len() > 1 {
        return bad(crate::refusal::text(
            "kernel.many_roots",
            &[("n", &roots.len().to_string())],
        ));
    }
    for r in records {
        if let Some(pid) = r.get("parent_id").filter(|p| !p.is_null()) {
            if !pid.as_str().is_some_and(|p| ids.contains(p)) {
                return bad(crate::refusal::text(
                    "kernel.parent_missing",
                    &[
                        ("id", &py_repr_value(r.get("id").unwrap_or(&Value::Null))),
                        ("parent", &py_repr_value(pid)),
                    ],
                ));
            }
        }
    }
    // REACHABILITY. A CYCLE (a -> b -> a) resolves on both ends and is
    // unreachable from the root; caught here, with the other pre-teardown checks.
    let mut kids: std::collections::HashMap<String, Vec<String>> = std::collections::HashMap::new();
    for r in records {
        if let Some(p) = r.get("parent_id").and_then(Value::as_str) {
            let id = r.get("id").and_then(Value::as_str).unwrap_or_default();
            kids.entry(p.to_string()).or_default().push(id.to_string());
        }
    }
    let mut reached: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut stack = vec![roots[0].clone()];
    while let Some(node) = stack.pop() {
        if !reached.insert(node.clone()) {
            continue;
        }
        if let Some(cs) = kids.get(&node) {
            stack.extend(cs.iter().cloned());
        }
    }
    let mut orphans: Vec<&String> = ids.iter().filter(|id| !reached.contains(*id)).collect();
    if !orphans.is_empty() {
        orphans.sort_unstable();
        let listed: Vec<String> = orphans.iter().map(|o| quote_str(o)).collect();
        return bad(crate::refusal::text(
            "kernel.unreachable",
            &[
                ("n", &orphans.len().to_string()),
                ("root", &quote_str(&roots[0])),
                ("ids", &listed.join(", ")),
            ],
        ));
    }
    Ok(roots[0].clone())
}
