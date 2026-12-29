//! Recurring-task scheduler as an agent.
//!
//! State (store-relative sidecars `agents/{id}/…`, persisted THROUGH the loader
//! via `load_blob`/`persist_blob` — nothing to wire; a write failfasts only when
//! the loader has no store, reads are empty until then):
//!
//! - `schedules.yaml` — a YAML sequence of `{id, target, payload, interval_seconds, created_at, next_run, run_count, paused, timeout?, at?, tz?, only_if?}`
//!   (`at` + `tz`: a daily wall-clock schedule; its `next_run` is the next `at` in `tz`, not `now + interval`)
//! - `schedule_events.yaml` — a YAML STREAM, one `---` document per `schedule_fired`
//!   event, ring-trimmed to `HISTORY_MAX`.
//!
//! Both are written by `fantastic_kernel::yaml_io::dump` — the one emitter
//! config the kernel's own files use (block style, indent 2, key order kept).
//!
//! The verbs are declared in `verbs.rs`; `reflect` and `docs` render them.
//!
//! NO IDLE WAKEUPS: the fire loop sleeps until the EARLIEST
//! due schedule, or — none due, or the scheduler paused — until something
//! changes: a schedule added, removed, paused or resumed, or the scheduler's own
//! record updated (`paused`). An idle scheduler wakes never.
//!
//! A SCHEDULE FIRES AS THE SCHEDULER. The tick loop is a task the scheduler's own
//! `boot` spawned, so every fire is the scheduler's send: the gate judges the
//! scheduler's own lines, and a fire to a verb that requires a client (an AI's `send`)
//! whose stored payload names none names the scheduler as its client (#920). Every caller the gate admits
//! sees, ticks, pauses, resumes and unschedules every schedule, and reads the
//! whole history.
//!
//! A tick collects every DUE schedule, bumps `run_count`/`next_run`, persists
//! FIRST (a crash inside the fire window cannot re-fire on reboot), then hands the
//! fires to a task of its own and goes on to its next tick: THE LOOP NEVER WAITS ON
//! A FIRE, so a slow target delays no other schedule. The fires run concurrently,
//! each its own send. `timeout` is the schedule's own per-fire bound in seconds;
//! absent = wait forever (the kernel never defaults it). One
//! `{type:"schedule_fired", ...}` per fire is recorded when that fire settles, on
//! the scheduler's OWN inbox only — the target gets the payload, which is the tick.
//!
//! A SCHEDULE DUE WHILE ITS LAST RUN STILL WORKS IS SKIPPED (team #447): while a tick's own
//! check or fire of a schedule has not settled, a later slot of that schedule moves
//! `next_run` on and sends nothing. What lands during a check (a pause, an unschedule, a
//! delete) is looked at again before the fire. A check that is refused or fails is recorded
//! as a `schedule_fired` event whose `error` says so.
//!
//! SO IS A SCHEDULE WHOSE LAST MESSAGE IS STILL UNREAD (#1441): the ack of a chat's `send` says
//! the message is stored, not read. While the target holds the same message of this scheduler
//! unread (a long step, a pause, a restart), a due slot sends nothing and runs no check. While
//! the target is still booting it cannot say, and the slot waits for its answer.
//! `tick_now` is a person's or an agent's own order and always fires.
//!
//! There is no `shutdown` VERB: the tick loop is a kernel task, stopped by deleting
//! the agent (`on_delete`) or by cancelling that task — the same two doors every
//! other bundle's background work has.

#![deny(missing_docs)]

use async_trait::async_trait;
use fantastic_bundle::py_repr_value;
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::yaml_io;
use fantastic_kernel::{AgentId, Item, Kernel, Status, SubscriberToken};
use futures_util::FutureExt;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::Notify;

/// `handler_module` key under which this bundle registers.
pub const HANDLER_MODULE: &str = "scheduler.tools";

pub mod record;
pub mod verbs;

/// What the bundle is for — its one short man text; how to call it is rendered from
/// its declared verbs (`docs`, `reflect`).
const MAN: &str = include_str!("res/man.txt");

/// Maximum history entries kept per scheduler (ring-trim threshold).
pub const HISTORY_MAX: usize = 500;

/// Per scheduler: what wakes its fire loop (a change), and the state tap that
/// pokes it when the scheduler's own record is updated.
type Wakes = HashMap<AgentId, (Arc<Notify>, Option<SubscriberToken>)>;

/// THE SCHEDULERS' STATE, kept on their kernel ([`Kernel::extension`]): one kernel's
/// schedulers never see another kernel's, even in one process.
#[derive(Default)]
struct Schedulers {
    /// What wakes each fire loop.
    wakes: Mutex<Wakes>,
    /// Each scheduler's live tick task. `boot` populates; `on_delete` (and an
    /// operator's `cancel` on the row) aborts.
    tasks: Mutex<HashMap<AgentId, fantastic_kernel::TaskId>>,
    /// Each scheduler's schedules in RAM. Every verb changes them BEFORE it
    /// persists, so the cache is what a failed write leaves behind; `delete_agent`
    /// evicts it.
    cache: Mutex<HashMap<AgentId, Vec<Value>>>,
    /// One change of the schedules at a time per scheduler (#1316). A change copies the
    /// list, edits the copy and puts it back, in RAM and in the file; two at the same
    /// moment would each put back a list without the other's change.
    changes: Mutex<HashMap<AgentId, Turn>>,
    /// One history append at a time per scheduler. An append reads the event file,
    /// adds one document and writes it back across awaits; two fires (a schedule's
    /// own and a `tick_now`) interleaving there would each write over the other's event.
    history: Mutex<HashMap<AgentId, Turn>>,
    /// Per scheduler, the schedules whose own check or fire (a tick's, never a `tick_now`'s)
    /// has not settled: such a schedule is skipped when it is due again. In RAM only: after
    /// a restart no call is in flight.
    in_flight: Mutex<HashMap<AgentId, HashSet<String>>>,
}

/// A TICK'S CALL IN FLIGHT: made by the tick that sends a schedule's check or fire, carried
/// to the settle of that check and of the fire it starts, and dropped there. While it lives
/// the schedule is in [`Schedulers::in_flight`].
struct InFlight {
    state: Arc<Schedulers>,
    agent: AgentId,
    schedule: String,
}

impl InFlight {
    fn of(kernel: &Kernel, agent: &AgentId, schedule: &str) -> Arc<Self> {
        let state = schedulers(kernel);
        guard(&state.in_flight)
            .entry(agent.clone())
            .or_default()
            .insert(schedule.to_string());
        Arc::new(Self {
            state,
            agent: agent.clone(),
            schedule: schedule.to_string(),
        })
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        let mut all = guard(&self.state.in_flight);
        if let Some(mine) = all.get_mut(&self.agent) {
            mine.remove(&self.schedule);
            if mine.is_empty() {
                all.remove(&self.agent);
            }
        }
    }
}

/// Has a tick's check or fire of `schedule` not settled yet?
fn in_flight(kernel: &Kernel, agent: &AgentId, schedule: &str) -> bool {
    guard(&schedulers(kernel).in_flight)
        .get(agent)
        .is_some_and(|s| s.contains(schedule))
}

/// How long until a target that is still booting is asked again ([`unread`]).
const ASK_AGAIN: f64 = 0.1;

/// Does the target of `sch` still hold, unread, the message this scheduler sent it for `sch`?
/// `None`: it is still booting and cannot say yet.
fn unread(kernel: &Kernel, agent: &AgentId, sch: &Value) -> Option<bool> {
    let Some(target) = kernel.resolve_target(&sched_target(sch)) else {
        return Some(false);
    };
    let Some(bundle) = target
        .handler_module
        .as_deref()
        .and_then(|module| kernel.bundles.get(module))
    else {
        return Some(false);
    };
    bundle.unread(&target.id, agent, &sch["payload"], kernel)
}

/// What is taken for one read-edit-write of a file, across its awaits.
type Turn = Arc<tokio::sync::Mutex<()>>;

fn guard<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Schedulers {
    fn wakes(&self) -> std::sync::MutexGuard<'_, Wakes> {
        guard(&self.wakes)
    }
    fn tasks(&self) -> std::sync::MutexGuard<'_, HashMap<AgentId, fantastic_kernel::TaskId>> {
        guard(&self.tasks)
    }
    fn cache(&self) -> std::sync::MutexGuard<'_, HashMap<AgentId, Vec<Value>>> {
        guard(&self.cache)
    }
    fn changes(&self) -> std::sync::MutexGuard<'_, HashMap<AgentId, Turn>> {
        guard(&self.changes)
    }
    fn history(&self) -> std::sync::MutexGuard<'_, HashMap<AgentId, Turn>> {
        guard(&self.history)
    }
}

/// The schedulers' state on `kernel`.
fn schedulers(kernel: &Kernel) -> Arc<Schedulers> {
    kernel.extension::<Schedulers>("scheduler.state")
}

fn wake_of(kernel: &Kernel, agent_id: &AgentId) -> Arc<Notify> {
    Arc::clone(
        &schedulers(kernel)
            .wakes()
            .entry(agent_id.clone())
            .or_insert_with(|| (Arc::new(Notify::new()), None))
            .0,
    )
}

/// Something the fire loop waits on changed: it recomputes when to wake.
fn poke(kernel: &Kernel, agent_id: &AgentId) {
    if let Some((n, _)) = schedulers(kernel).wakes().get(agent_id) {
        n.notify_one();
    }
}

// ── once-lock helpers ───────────────────────────────────────────────

/// Warnings go to stderr as the BARE formatted message, with no logging handler.
/// This is that writer, with a sink tests can swap in
/// to read the exact line back.
static LOG_SINK: OnceLockLogSink = OnceLockLogSink::new();

/// Emit one bare stderr line.
fn log_line(msg: String) {
    if let Some(buf) = LOG_SINK.lock().as_mut() {
        buf.push(msg);
        return;
    }
    fantastic_kernel::elog!("{msg}");
}

struct OnceLockLogSink(OnceLock<Mutex<Option<Vec<String>>>>);
impl OnceLockLogSink {
    const fn new() -> Self {
        Self(OnceLock::new())
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Vec<String>>> {
        self.0
            .get_or_init(|| Mutex::new(None))
            .lock()
            .expect("LOG_SINK poisoned")
    }
}

// ── bundle impl ─────────────────────────────────────────────────────

/// The scheduler bundle.
pub struct SchedulerBundle;

/// The agent's renderer (an ES module, `export function mount(ctx)`): the jobs, their next
/// run and last result; it re-reads on a run and on every change (`ctx.agent.on`).
const RENDERER: &str = include_str!("scheduler_renderer.js");

/// The scheduler's ratatui view (`scheduler_ratatui.json`): the jobs and their last runs.
const RATATUI: &str = include_str!("scheduler_ratatui.json");

#[async_trait]
impl Handler for SchedulerBundle {
    type Call = verbs::Call;

    fn name(&self) -> &str {
        "scheduler"
    }

    fn man(&self) -> &'static str {
        MAN
    }

    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        verbs::VERBS
    }

    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        &record::RECORD
    }

    /// The jobs drawn (`scheduler_renderer.js`).
    fn renderer(&self, _record: &serde_json::Map<String, Value>) -> Option<String> {
        Some(RENDERER.to_string())
    }

    /// The jobs and their last runs, drawn in a terminal (`scheduler_ratatui.json`).
    fn ratatui(&self, _record: &serde_json::Map<String, Value>) -> Option<String> {
        Some(RATATUI.to_string())
    }

    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        // `shutdown` is NOT a verb: the tick loop dies in `on_delete`, never behind
        // a verb.
        // WHAT CHANGED, PUBLISHED on the scheduler's own inbox (as `schedule_fired` is, per
        // run): a schedule made (`scheduled`), removed (`unscheduled`), paused or resumed
        // (`paused` / `resumed`) — its renderer re-reads `list` on these, never on a call's copy
        let (reply, changed) = match call {
            verbs::Call::Reflect(_) => (reflect_reply(agent_id, kernel), None),
            verbs::Call::Boot(_) => (boot_reply(agent_id, kernel).await, None),
            verbs::Call::Shutdown(_) => (Value::Null, None),
            verbs::Call::Schedule(a) => (
                schedule_reply(agent_id, a, kernel).await,
                Some(("scheduled", "schedule_id")),
            ),
            verbs::Call::Unschedule(a) => (
                unschedule_reply(agent_id, &a.schedule_id, kernel).await,
                Some(("unscheduled", "removed")),
            ),
            verbs::Call::List(_) => (list_reply(agent_id, kernel).await, None),
            verbs::Call::Pause(a) => (
                set_paused(agent_id, a.schedule_id, kernel, "pause", "paused", true).await,
                Some(("paused", "paused")),
            ),
            verbs::Call::Resume(a) => (
                set_paused(agent_id, a.schedule_id, kernel, "resume", "resumed", false).await,
                Some(("resumed", "resumed")),
            ),
            verbs::Call::TickNow(a) => {
                (tick_now_reply(agent_id, &a.schedule_id, kernel).await, None)
            }
            verbs::Call::History(a) => (history_reply(agent_id, a, kernel).await, None),
        };
        if let Some((kind, done)) = changed {
            // only a change that happened: an id was minted, or the flag the reply leads with is true
            let happened = match reply.get(done) {
                Some(Value::Bool(b)) => *b,
                Some(Value::String(s)) => !s.is_empty(),
                _ => false,
            };
            if happened && reply.get("error").is_none() {
                let mut ev = json!({"type": kind});
                for key in ["schedule_id", "scheduler_id"] {
                    if let Some(v) = reply.get(key) {
                        ev[key] = v.clone();
                    }
                }
                kernel.emit(agent_id, ev).await;
            }
        }
        Ok(Some(reply))
    }

    /// The tick loop and the SCHEDULE CACHE die with the agent.
    /// The cache is a module global keyed by agent id; evicting it here
    /// keeps an agent recreated under the same id in the same process from
    /// seeing its predecessor's schedules.
    async fn on_delete(&self, agent_id: &AgentId, kernel: &Arc<Kernel>) -> Result<(), BundleError> {
        // The cache goes with the agent: a re-created scheduler with the same id
        // never lists or fires the old schedules.
        let st = schedulers(kernel);
        st.cache().remove(agent_id);
        st.changes().remove(agent_id);
        st.history().remove(agent_id);
        guard(&st.in_flight).remove(agent_id);
        shutdown_tick(agent_id, kernel).await;
        let gone = st.wakes().remove(agent_id);
        if let Some((_, Some(token))) = gone {
            kernel.remove_state_subscriber(token);
        }
        Ok(())
    }
    /// Shutdown frees what delete frees — declared, never a fallback.
    async fn on_shutdown(
        &self,
        agent_id: &AgentId,
        kernel: &Arc<Kernel>,
    ) -> Result<(), BundleError> {
        self.on_delete(agent_id, kernel).await
    }
}

// ── meta helpers ────────────────────────────────────────────────────

fn meta_value(agent_id: &AgentId, kernel: &Kernel, key: &str) -> Option<Value> {
    let agent = kernel.resolve_target(agent_id.as_str())?;
    let meta = agent.record().meta;
    meta.get(key).cloned()
}

/// A record flag: `true` only when the record says `true`.
fn meta_truthy(agent_id: &AgentId, kernel: &Kernel, key: &str) -> bool {
    meta_value(agent_id, kernel, key).and_then(|v| v.as_bool()) == Some(true)
}

/// The scheduler's own field, written with [`Kernel::write_own`], the one path for
/// any own write (self-writes are uniform: its ordinary fields only): the `updated` state event names the
/// changed key — which is what the root loader's writer turns into the persist,
/// as for every other update.
async fn update_meta<F, Fut>(
    agent_id: &AgentId,
    kernel: &Arc<Kernel>,
    key: &str,
    value: Value,
    then: F,
) where
    F: FnOnce(Value) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let mut patch = serde_json::Map::new();
    patch.insert(key.to_string(), value);
    // a call (#795): `then` gets the reply; a refusal is said here too
    let (me, key) = (agent_id.clone(), key.to_string());
    kernel
        .write_own(agent_id, patch, move |r| async move {
            if fantastic_kernel::is_refused(&r) {
                fantastic_kernel::elog!("  [scheduler] {me}: {key} not written: {r}");
            }
            then(r).await;
        })
        .await;
}

// ── file-agent-routed persistence ───────────────────────────────────

// THE LOADER OWNS THE PATH. This bundle names only a FILENAME; the sidecar
// lands beside the agent's own agent.yaml in whatever store the kernel
// discovered. No provider is named here and no path is computed.
const SCHEDULES_BLOB: &str = "schedules.yaml";
const HISTORY_BLOB: &str = "schedule_events.yaml";

/// The root loader the sidecars persist through, or `None` when the root is not
/// a `kernel_state` (then a write fails loud and a read is empty).
fn loader(kernel: &Kernel) -> Option<Arc<fantastic_kernel::Agent>> {
    kernel
        .root()
        .filter(|r| r.handler_module.as_deref() == Some("kernel_state.tools"))
}

/// A persist failure as the loader reported it: `{error, reason?}`.
type PersistError = Value;

/// Read a sidecar THROUGH the loader. No file yet, no loader or no store ⇒ `None` (nothing
/// is saved and nothing can be). A READ THAT FAILS IS AN ERROR, never `None`: the file is
/// there and holds what was saved, so a caller must not write over it.
async fn file_read(
    agent_id: &AgentId,
    kernel: &Arc<Kernel>,
    name: &str,
) -> Result<Option<String>, PersistError> {
    let Some(root) = loader(kernel) else {
        return Ok(None);
    };
    if fantastic_kernel::persistence::find_store_for(kernel, &root).is_none() {
        return Ok(None);
    }
    // the loader's own blob channel, called as persistence bookkeeping (no gated send)
    let reply = fantastic_kernel::persistence::load_blob(kernel, &root, &agent_id.0, name)
        .await
        .map_err(|e| json!({"error": e.to_string()}))?;
    if reply.get("error").is_some_and(|e| !e.is_null()) {
        let mut e = json!({"error": reply["error"]});
        if let Some(reason) = reply.get("reason") {
            e["reason"] = reason.clone();
        }
        return Err(e);
    }
    Ok(reply
        .get("content")
        .and_then(Value::as_str)
        .map(str::to_string))
}

/// The shape of a failed write inside a verb:
/// `{error: "scheduler.<verb>: <loader error>", reason?}`.
fn persist_err(verb: &str, e: &PersistError) -> Value {
    let msg = e.get("error").and_then(Value::as_str).unwrap_or("");
    let mut out = json!({"error": format!("scheduler.{verb}: {msg}")});
    if let Some(reason) = e.get("reason").and_then(Value::as_str) {
        out["reason"] = json!(reason);
    }
    out
}

async fn file_write(
    agent_id: &AgentId,
    kernel: &Arc<Kernel>,
    name: &str,
    content: &str,
) -> Result<(), PersistError> {
    let Some(root) = loader(kernel) else {
        return Err(json!({"error": TEXTS.text("no_store")}));
    };
    let reply =
        fantastic_kernel::persistence::persist_blob(kernel, &root, &agent_id.0, name, content)
            .await
            .map_err(|e| json!({"error": e.to_string()}))?;
    if reply.get("error").and_then(Value::as_str).is_some() {
        let mut e = json!({"error": reply["error"]});
        if let Some(reason) = reply.get("reason") {
            e["reason"] = reason.clone();
        }
        return Err(e);
    }
    Ok(())
}

/// The schedules: the RAM cache, filled from the saved file by the first read that works.
/// A read that fails is the error and fills nothing, so no caller takes it for "no
/// schedules" and writes a list without the saved ones over the file.
async fn load_schedules(
    agent_id: &AgentId,
    kernel: &Arc<Kernel>,
) -> Result<Vec<Value>, PersistError> {
    if let Some(cached) = schedulers(kernel).cache().get(agent_id).cloned() {
        return Ok(cached);
    }
    let raw = file_read(agent_id, kernel, SCHEDULES_BLOB).await?;
    // A YAML sequence, anything else (absent, malformed, not a
    // list) reads as none.
    let parsed: Vec<Value> = match raw.map(|s| yaml_io::load(&s)) {
        Some(Ok(Value::Array(items))) => items,
        _ => Vec::new(),
    };
    // FIRST FILL WINS: a verb that loaded and wrote while this read was in flight
    // already holds the cache — the read must not replace it with the older list.
    Ok(schedulers(kernel)
        .cache()
        .entry(agent_id.clone())
        .or_insert(parsed)
        .clone())
}

/// THE TURN TO CHANGE THE SCHEDULES (#1316): held from before the list is loaded until it is
/// saved (or rolled back), never across a fire. `list` takes none.
async fn change_turn(agent_id: &AgentId, kernel: &Kernel) -> tokio::sync::OwnedMutexGuard<()> {
    let turn = Arc::clone(
        schedulers(kernel)
            .changes()
            .entry(agent_id.clone())
            .or_default(),
    );
    turn.lock_owned().await
}

/// Write the schedules out — RAM CACHE FIRST. The caller holds the [`change_turn`].
///
/// Loading hands back the cached LIST ITSELF and every verb mutates it in
/// place, so by the time the save runs the cache already holds the change: a failed
/// persist leaves it there (tick, unschedule, pause, resume keep the change), and
/// only `schedule`/`tick_now` — which roll back explicitly — do not. Warming the
/// cache on success alone would reverse that on every one of them.
///
/// The bytes are `yaml_io.dump(schedules)` — a block YAML sequence, the one
/// emitter config the kernel's own files use.
async fn save_schedules(
    agent_id: &AgentId,
    kernel: &Arc<Kernel>,
    schedules: &[Value],
) -> Result<(), PersistError> {
    schedulers(kernel)
        .cache()
        .insert(agent_id.clone(), schedules.to_vec());
    let body = yaml_io::dump(&Value::Array(schedules.to_vec()));
    file_write(agent_id, kernel, SCHEDULES_BLOB, &body).await
}

async fn append_history(
    agent_id: &AgentId,
    kernel: &Arc<Kernel>,
    event: &Value,
) -> Result<(), PersistError> {
    let serial = Arc::clone(
        schedulers(kernel)
            .history()
            .entry(agent_id.clone())
            .or_default(),
    );
    let _one_at_a_time = serial.lock().await;
    // a read that fails ends the append: the event is not written over the saved ones
    let prev = file_read(agent_id, kernel, HISTORY_BLOB)
        .await?
        .unwrap_or_default();
    // One `---` document per event.
    let mut combined = prev;
    combined.push_str(&event_doc(event));
    // Ring-trim if oversize: keep the newest HISTORY_MAX documents.
    let events = parse_events(&combined);
    let trimmed = if events.len() > 2 * HISTORY_MAX {
        events[events.len() - HISTORY_MAX..]
            .iter()
            .map(event_doc)
            .collect::<String>()
    } else {
        combined
    };
    file_write(agent_id, kernel, HISTORY_BLOB, &trimmed).await
}

async fn read_history(
    agent_id: &AgentId,
    kernel: &Arc<Kernel>,
    limit: usize,
) -> Result<Vec<Value>, PersistError> {
    let Some(raw) = file_read(agent_id, kernel, HISTORY_BLOB).await? else {
        return Ok(Vec::new());
    };
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    let events = parse_events(&raw);
    Ok(events[events.len().saturating_sub(limit)..].to_vec())
}

/// One event as one stream document (`yaml_io.row_to_doc`).
fn event_doc(event: &Value) -> String {
    format!("{}{}", yaml_io::SEPARATOR, yaml_io::dump(event))
}

/// The event stream's documents that are mappings. A malformed stream reads
/// EMPTY — reads are lenient.
fn parse_events(raw: &str) -> Vec<Value> {
    yaml_io::load_all(raw)
        .map(|docs| docs.into_iter().filter(Value::is_object).collect())
        .unwrap_or_default()
}

// ── tick loop ───────────────────────────────────────────────────────

async fn tick_loop(agent_id: AgentId, kernel: Arc<Kernel>) {
    let wake = wake_of(&kernel, &agent_id);
    loop {
        if kernel.resolve_target(agent_id.as_str()).is_none() {
            return; // agent was deleted; exit cleanly
        }
        let mut delay: Option<f64> = None;
        if !meta_truthy(&agent_id, &kernel, "paused") {
            let turn = change_turn(&agent_id, &kernel).await;
            let now = now_secs();
            let mut schedules = match load_schedules(&agent_id, &kernel).await {
                Ok(schedules) => schedules,
                Err(e) => {
                    // nothing is known to be due: said once, then until a change
                    log_line(TEXTS.render(
                        "persist_failed",
                        &[
                            ("agent_id", &agent_id.to_string()),
                            (
                                "error",
                                &fantastic_kernel::refusal::error_text(&e).unwrap_or_default(),
                            ),
                        ],
                    ));
                    Vec::new()
                }
            };
            let mut due: Vec<Value> = Vec::new();
            // a due schedule whose last check or fire has not settled: its slot is skipped
            let mut skipped = false;
            for sch in schedules.iter_mut() {
                if sch.get("paused").and_then(Value::as_bool) == Some(true) {
                    continue;
                }
                if let Err(why) = check_stored(sch) {
                    log_line(TEXTS.render(
                        "skipping",
                        &[("agent_id", &agent_id.to_string()), ("why", &why)],
                    ));
                    continue;
                }
                let next_run = sch["next_run"].as_f64().unwrap_or_default();
                if now < next_run {
                    delay = Some(delay.map_or(next_run - now, |d: f64| d.min(next_run - now)));
                    continue;
                }
                let Some(unread) = unread(&kernel, &agent_id, sch) else {
                    // after a restart the target has not read yet what it holds: the schedule
                    // stays due, so a daily one loses no run
                    delay = Some(delay.map_or(ASK_AGAIN, |d: f64| d.min(ASK_AGAIN)));
                    continue;
                };
                // Persist BEFORE the fire: run_count/next_run are bumped and saved
                // first, so a crash inside the fire window does not re-fire the same
                // tick on reboot (at-most-once restart semantics).
                let count = sch["run_count"].as_u64().unwrap_or_default();
                let interval = sch["interval_seconds"].as_f64().unwrap_or_default();
                sch["next_run"] = json!(match sch["at"].as_str() {
                    // a daily schedule: the next `at` after now (a reboot past it fires once, then the next day)
                    Some(at) => next_at(at, sch["tz"].as_str(), now).unwrap_or(now + interval),
                    None => now + interval,
                });
                // DUE WHILE ITS LAST RUN STILL WORKS (team #447): the slot is skipped, nothing
                // is sent and it counts as no run; the next slot looks again
                // ... and so is one whose last message the target has not read (#1441)
                if in_flight(&kernel, &agent_id, sch["id"].as_str().unwrap_or_default()) || unread {
                    skipped = true;
                    continue;
                }
                sch["run_count"] = json!(count + 1);
                due.push(sch.clone());
            }
            if !due.is_empty() || skipped {
                if let Err(e) = save_schedules(&agent_id, &kernel, &schedules).await {
                    // Warning "scheduler <sid>: persist failed: <error>" — an ABSENT `error` key reads `None`.
                    log_line(TEXTS.render(
                        "persist_failed",
                        &[
                            ("agent_id", &agent_id.to_string()),
                            (
                                "error",
                                &fantastic_kernel::refusal::error_text(&e).unwrap_or_default(),
                            ),
                        ],
                    ));
                }
                drop(turn);
                // NEVER AWAITED (#722, #795): each fire is acked at once and its
                // settle is recorded when it comes, so a busy target never holds
                // the next tick. The loop is the scheduler's own task, so every
                // fire is the scheduler's send.
                for sch in &due {
                    let hold =
                        InFlight::of(&kernel, &agent_id, sch["id"].as_str().unwrap_or_default());
                    fire_if(&agent_id, &kernel, sch, hold).await;
                }
                continue;
            }
        }
        // Until the earliest due fire, or a change — never on a fixed tick.
        match delay {
            Some(d) => {
                tokio::select! {
                    () = tokio::time::sleep(Duration::from_secs_f64(d.max(0.0))) => {}
                    () = wake.notified() => {}
                }
            }
            None => wake.notified().await,
        }
    }
}

/// Refuse a stored schedule that is not the declared stored shape
/// (`verbs::Stored`) — decoded strictly, no coercion, no defaults for stored data.
fn check_stored(sch: &Value) -> Result<(), String> {
    serde_json::from_value::<verbs::Stored>(sch.clone())
        .map(|_| ())
        .map_err(|e| TEXTS.render("wrongly_shaped", &[("e", &e.to_string())]))
}

/// A schedule's `target`; `check_stored` has already required a string.
fn sched_target(sch: &Value) -> String {
    sch["target"].as_str().unwrap_or_default().to_string()
}

/// A schedule's `payload`; `check_stored` has already required an object.
fn sched_payload(sch: &Value) -> Value {
    sch["payload"].clone()
}

fn fire_item(agent_id: &AgentId, kernel: &Arc<Kernel>, sch: &Value) -> Item {
    call_item(
        agent_id,
        kernel,
        sch,
        &sched_target(sch),
        sched_payload(sch),
    )
}

/// The call a schedule makes for `target` + `payload` — a fire, or its `only_if` check —
/// bounded by the schedule's `fire_timeout`.
fn call_item(
    agent_id: &AgentId,
    kernel: &Arc<Kernel>,
    sch: &Value,
    target: &str,
    mut payload: Value,
) -> Item {
    // EVERY CALL NAMES ITS CLIENT (#920): a fire to a verb that requires one and whose
    // stored payload names none is the scheduler's own, as an AI's call is its pass's
    if let Some(p) = payload.as_object_mut() {
        let verb = p
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let requires = fantastic_kernel::typing::verb_schema(kernel, &target, &verb, &Map::new())
            .is_some_and(|s| {
                s["required"]
                    .as_array()
                    .is_some_and(|r| r.iter().any(|f| f == "client_id"))
            });
        if requires && !p.contains_key("client_id") {
            p.insert("client_id".to_string(), json!(agent_id.as_str()));
        }
    }
    let mut item = Item::new(AgentId::from(target), payload);
    // the stored `fire_timeout` (a number, declared by the record) bounds the fire
    if let Some(t) = sch.get("fire_timeout").and_then(Value::as_f64) {
        item = item.with_timeout(t);
    }
    item
}

/// Whether a check's reply says "go": a non-empty array at the top level, or under the
/// reply's first array-valued key, or a true boolean / a true `ok`.
fn check_passes(reply: &Value) -> bool {
    match reply {
        Value::Array(a) => !a.is_empty(),
        Value::Bool(b) => *b,
        Value::Object(o) => match o.values().find_map(Value::as_array) {
            Some(a) => !a.is_empty(),
            None => o.get("ok").and_then(Value::as_bool) == Some(true),
        },
        _ => false,
    }
}

/// A due schedule's fire, behind its `only_if` when it has one: the check goes out AS THE
/// SCHEDULER, acked at once, and the fire starts only from the check's settle — nothing
/// waits, so no other schedule is held. A check that errors (or is refused) fires nothing
/// this tick, is logged once and recorded in the history. `hold` lives until the check and
/// the fire it starts have settled.
async fn fire_if(agent_id: &AgentId, kernel: &Arc<Kernel>, sch: &Value, hold: Arc<InFlight>) {
    let Some(cond) = sch.get("only_if").filter(|c| c.is_object()) else {
        fire_one(agent_id, kernel, sch, None, Some(hold)).await;
        return;
    };
    let ts = now_secs();
    let target = cond["target"].as_str().unwrap_or_default().to_string();
    let item = call_item(agent_id, kernel, sch, &target, cond["payload"].clone());
    let (id, k, s, h) = (
        agent_id.clone(),
        Arc::clone(kernel),
        sch.clone(),
        Arc::clone(&hold),
    );
    let ack = kernel
        .call(item, move |out| async move {
            checked(&id, &k, &s, ts, out, h).await;
        })
        .await;
    if ack.status != Status::Accepted {
        checked(agent_id, kernel, sch, ts, ack, hold).await;
    }
}

/// A check settled: the fire starts when the reply is "go" and the schedule is still wanted
/// ([`still_wanted`]); an error reply is logged and recorded as the fire that did not go out.
async fn checked(
    agent_id: &AgentId,
    kernel: &Arc<Kernel>,
    sch: &Value,
    ts: f64,
    out: fantastic_kernel::Outcome,
    hold: Arc<InFlight>,
) {
    let failed = out.status != Status::Completed
        || fantastic_kernel::refusal::error_text(&out.result).is_some();
    if failed {
        let (_, error) = fire_outcome(out.status, out.result);
        let why = error.as_str().map_or_else(
            || TEXTS.text("only_if_error_reply").to_string(),
            str::to_string,
        );
        let said = TEXTS.render(
            "only_if_failed",
            &[
                ("scheduler", agent_id.as_str()),
                ("schedule", sch["id"].as_str().unwrap_or_default()),
                ("why", &why),
            ],
        );
        log_line(said.clone());
        record(agent_id, kernel, sch, ts, Value::Null, json!(said)).await;
        return;
    }
    if check_passes(&out.result) && still_wanted(agent_id, kernel, sch).await {
        fire_one(agent_id, kernel, sch, None, Some(hold)).await;
    }
}

/// Is the schedule a tick took still to fire, now that its check settled? Not when the
/// scheduler is gone or paused, or the schedule was removed or paused meanwhile.
async fn still_wanted(agent_id: &AgentId, kernel: &Arc<Kernel>, sch: &Value) -> bool {
    if kernel.resolve_target(agent_id.as_str()).is_none() || meta_truthy(agent_id, kernel, "paused")
    {
        return false;
    }
    let Ok(schedules) = load_schedules(agent_id, kernel).await else {
        return false;
    };
    let id = sch.get("id").cloned().unwrap_or(Value::Null);
    schedules
        .iter()
        .any(|s| is_sched(s, &id) && s.get("paused").and_then(Value::as_bool) != Some(true))
}

/// One fire's `(result, error)` pair for the `schedule_fired` event.
///
/// `completed` => result is the reply and error stays NULL, even when that reply
/// carries an `error` key, because the status is the verdict. Anything else =>
/// `"{status}: {detail}"`, where `detail` is the reply's error (an object) or the
/// result's text, and just `"{status}"` when there is none.
fn fire_outcome(status: Status, result: Value) -> (Value, Value) {
    if status == Status::Completed {
        return (result, Value::Null);
    }
    let detail = match &result {
        Value::Object(_) => fantastic_kernel::refusal::error_text(&result).unwrap_or_default(),
        Value::Null => String::new(),
        other => other
            .as_str()
            .map_or_else(|| other.to_string(), str::to_string),
    };
    if detail.is_empty() {
        return (Value::Null, json!(status.to_string()));
    }
    (Value::Null, json!(format!("{status}: {detail}")))
}

/// ONE FIRE (#795): the call goes out AS THE SCHEDULER through [`Kernel::call`] and
/// is acked at once; its settle — a message to the scheduler — records and emits
/// the `schedule_fired` event, then settles `answer` (a deferred `tick_now`) with
/// it. A fire refused at launch is recorded now. Nothing waits: a fire to an AI
/// settles with its ack.
async fn fire_one(
    agent_id: &AgentId,
    kernel: &Arc<Kernel>,
    sch: &Value,
    answer: Option<fantastic_kernel::Deferred>,
    hold: Option<Arc<InFlight>>,
) {
    let ts = now_secs();
    // AS THE SCHEDULER: this runs in its handler (`tick_now`) or in its tick loop,
    // a task its own `boot` spawned — identity comes from that dispatch.
    let (id, k, s) = (agent_id.clone(), Arc::clone(kernel), sch.clone());
    let ack = kernel
        .call(fire_item(agent_id, kernel, sch), move |out| async move {
            fired(&id, &k, &s, ts, out, answer).await;
            // a tick's fire settled and is recorded: the schedule may tick again
            drop(hold);
        })
        .await;
    if ack.status != Status::Accepted {
        fired(agent_id, kernel, sch, ts, ack, answer).await;
    }
}

/// A fire settled: its `schedule_fired` event recorded and emitted, and a waiting
/// `tick_now` answered with its outcome.
async fn fired(
    agent_id: &AgentId,
    kernel: &Arc<Kernel>,
    sch: &Value,
    ts: f64,
    out: fantastic_kernel::Outcome,
    answer: Option<fantastic_kernel::Deferred>,
) {
    let (result, error) = fire_outcome(out.status, out.result);
    let event = record(agent_id, kernel, sch, ts, result, error).await;
    if let Some(d) = answer {
        // the outcome: its `result` when the target answered, its `error` when it
        // did not — never both, never an empty one
        let mut reply = json!({"fired": true, "schedule_id": event["schedule_id"].clone()});
        for key in ["result", "error"] {
            if let Some(v) = event.get(key).filter(|v| !v.is_null()) {
                reply[key] = v.clone();
            }
        }
        kernel.settle_deferred(
            d.pid(),
            fantastic_kernel::Outcome::new(Some(d.pid()), Status::Completed, reply),
        );
    }
}

/// One `schedule_fired` event of `sch`, started at `ts`: appended to the history and emitted
/// on the scheduler's own inbox. A fire's outcome, or the check that kept it from going out.
/// A scheduler deleted meanwhile keeps no history: nothing is written and nothing emitted.
async fn record(
    agent_id: &AgentId,
    kernel: &Arc<Kernel>,
    sch: &Value,
    ts: f64,
    result: Value,
    error: Value,
) -> Value {
    let duration_ms = ((now_secs() - ts) * 1000.0) as i64;
    let event = json!({
        "type": "schedule_fired",
        "schedule_id": sch.get("id").cloned().unwrap_or(Value::Null),
        "scheduler_id": agent_id.as_str(),
        "target": sched_target(sch),
        "payload": sched_payload(sch),
        "result": result,
        "error": error,
        "ts": ts,
        "duration_ms": duration_ms,
    });
    if kernel.resolve_target(agent_id.as_str()).is_none() {
        return event;
    }
    if let Err(e) = append_history(agent_id, kernel, &event).await {
        // Warning "scheduler <sid>: history persist failed: <error>".
        log_line(TEXTS.render(
            "history_persist_failed",
            &[
                ("agent_id", &agent_id.to_string()),
                (
                    "error",
                    &fantastic_kernel::refusal::error_text(&e).unwrap_or_default(),
                ),
            ],
        ));
    }
    // ONE delivery per tick: the payload send IS the tick; a
    // target-echo of `schedule_fired` would double every delivery to a live
    // program's on_message. Telemetry rides the scheduler's own inbox and
    // schedule_events.yaml.
    kernel.emit(agent_id, event.clone()).await;
    event
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// A `sch_` id: 3 bytes from
/// the OS CSPRNG as 6 lowercase hex. A failure is FATAL — no second source.
fn mint_id() -> String {
    let mut buf = [0u8; 3];
    fantastic_kernel::lifecycle::fill_random(&mut buf);
    let hex: String = buf.iter().map(|b| format!("{b:02x}")).collect();
    format!("sch_{hex}")
}

// ── verb implementations ────────────────────────────────────────────

fn reflect_reply(agent_id: &AgentId, kernel: &Kernel) -> Value {
    // LIVENESS COMES FROM THE TABLE, which holds only running work — there is no
    // second flag to drift from it.
    let running = schedulers(kernel)
        .tasks()
        .get(agent_id)
        .map(|t| kernel.tasks.contains(t))
        .unwrap_or(false);
    json!({
        "id": agent_id.as_str(),
        "sentence": MAN,
        "paused": meta_truthy(agent_id, kernel, "paused"),
        "running": running,
    })
}

async fn boot_reply(agent_id: &AgentId, kernel: &Arc<Kernel>) -> Value {
    // The scheduler's own record changed (`paused`, by a verb or an update_agent):
    // the loop recomputes when to wake.
    {
        let st = schedulers(kernel);
        let mut w = st.wakes();
        let slot = w
            .entry(agent_id.clone())
            .or_insert_with(|| (Arc::new(Notify::new()), None));
        if slot.1.is_none() {
            let me = agent_id.clone();
            let n = Arc::clone(&slot.0);
            slot.1 = Some(kernel.add_state_subscriber(Arc::new(move |ev: &Value, _| {
                if ev.get("agent_id").and_then(Value::as_str) == Some(me.as_str())
                    && ev.get("kind").and_then(Value::as_str) == Some("updated")
                {
                    n.notify_one();
                }
            })));
        }
    }
    let st = schedulers(kernel);
    let mut tasks = st.tasks();
    if let Some(existing) = tasks.get(agent_id) {
        // LIVENESS COMES FROM THE TABLE, which holds only running work.
        if kernel.tasks.contains(existing) {
            // Boot answers `{"running": True}` on BOTH branches: it is
            // idempotent and says nothing else, so a caller cannot branch on
            // whether it was first. A boot of a running loop makes it look again.
            drop(tasks);
            poke(kernel, agent_id);
            return json!({"running": true});
        }
    }
    let id = agent_id.clone();
    let k = Arc::clone(kernel);
    // REGISTERED: the tick loop outlives this `boot` dispatch and fires a send
    // per due schedule for the life of the agent. A bare spawn left the clock
    // invisible to `ps`, beyond `cancel`, and sending under no identity — so
    // every fire reached the gate as the OPERATOR.
    let task = kernel.spawn_task(agent_id, "tick_loop", async move {
        // A crash of the whole loop names the scheduler on stderr instead of
        // vanishing. An escaped exception here is a panic, so the loop runs inside
        // `catch_unwind`. The traceback body is not reproduced.
        let sid = id.clone();
        if AssertUnwindSafe(tick_loop(id, k))
            .catch_unwind()
            .await
            .is_err()
        {
            log_line(TEXTS.render("tick_crashed", &[("sid", &sid.to_string())]));
        }
    });
    tasks.insert(agent_id.clone(), task);
    json!({"running": true})
}

/// Stop this scheduler's tick loop. A LIFECYCLE step (`on_delete`), not a verb.
async fn shutdown_tick(agent_id: &AgentId, kernel: &Arc<Kernel>) {
    let removed = schedulers(kernel).tasks().remove(agent_id);
    if let Some(tid) = removed {
        // Through the TABLE — the same path an operator's `cancel` takes.
        kernel.cancel_task(&tid).await;
    }
}

/// `schedule` — the declaration checked the shape; what a type cannot say stays here.
async fn schedule_reply(agent_id: &AgentId, a: verbs::Schedule, kernel: &Arc<Kernel>) -> Value {
    let sched_payload = Value::Object(a.payload);
    let interval = a.interval_seconds;
    let target = json!(a.target);
    // Per-fire bound, seconds. Optional: absent = wait forever (never defaulted).
    // It is STORED AS SENT — an int `5` stays `5`, it does not become `5.0`.
    let timeout = a.fire_timeout.map(Value::Number);
    let now = now_secs();
    let first = match a.at.as_deref() {
        Some(at) => match next_at(at, a.tz.as_deref(), now) {
            Ok(t) => t,
            Err(e) => {
                return fantastic_kernel::refusal::refusal(
                    fantastic_kernel::refusal::BAD_ARG,
                    format!("scheduler.schedule: {e}"),
                )
            }
        },
        None if a.tz.is_some() => {
            return fantastic_kernel::refusal::refusal(
                fantastic_kernel::refusal::BAD_ARG,
                TEXTS.text("tz_needs_at"),
            )
        }
        None => now + interval as f64,
    };
    let interval = if a.at.is_some() { 86_400 } else { interval };
    let mut sch = json!({
        "id": mint_id(),
        "target": target,
        "payload": sched_payload,
        "interval_seconds": interval,
        "created_at": now,
        "next_run": first,
        "run_count": 0,
        "paused": false,
    });
    if let Some(at) = a.at {
        sch["at"] = json!(at);
        sch["tz"] = json!(a.tz.unwrap_or_else(|| "UTC".to_string()));
    }
    if let Some(t) = timeout {
        sch["fire_timeout"] = t;
    }
    if let Some(c) = a.only_if {
        sch["only_if"] = json!({"target": c.target, "payload": c.payload});
    }
    let turn = change_turn(agent_id, kernel).await;
    let mut schedules = match load_schedules(agent_id, kernel).await {
        Ok(schedules) => schedules,
        Err(e) => return persist_err("schedule", &e),
    };
    schedules.push(sch.clone());
    if let Err(e) = save_schedules(agent_id, kernel, &schedules).await {
        // ROLL THE CACHE BACK: `save_schedules` has already put the
        // new schedule there, and a failed persist must leave no phantom.
        schedules.pop();
        schedulers(kernel)
            .cache()
            .insert(agent_id.clone(), schedules);
        return persist_err("schedule", &e);
    }
    drop(turn);
    poke(kernel, agent_id);
    json!({"schedule_id": sch["id"], "schedule": sch})
}

/// THE NEXT DAILY FIRE: epoch seconds of the first `at` (`HH:MM`) in `tz` (IANA, absent =
/// UTC) strictly after `after`. A time that a daylight-saving jump skips fires at the
/// jump's other side (jiff's compatible choice).
fn next_at(at: &str, tz: Option<&str>, after: f64) -> Result<f64, String> {
    let bad = || TEXTS.render("at_format", &[("at", &format!("{at:?}"))]);
    let (h, m) = at.split_once(':').ok_or_else(bad)?;
    if h.len() != 2 || m.len() != 2 || !h.bytes().chain(m.bytes()).all(|b| b.is_ascii_digit()) {
        return Err(bad());
    }
    let (h, m): (i8, i8) = (h.parse().map_err(|_| bad())?, m.parse().map_err(|_| bad())?);
    if !(0..24).contains(&h) || !(0..60).contains(&m) {
        return Err(bad());
    }
    let zone = match tz {
        Some(name) => jiff::tz::TimeZone::get(name).map_err(|e| {
            TEXTS.render(
                "unknown_tz",
                &[("name", &format!("{name:?}")), ("error", &e.to_string())],
            )
        })?,
        None => jiff::tz::TimeZone::UTC,
    };
    #[allow(clippy::cast_possible_truncation)]
    let now =
        jiff::Timestamp::from_millisecond((after * 1000.0) as i64).map_err(|e| e.to_string())?;
    let mut day = now.to_zoned(zone.clone()).date();
    loop {
        let t = day
            .at(h, m, 0, 0)
            .to_zoned(zone.clone())
            .map_err(|e| e.to_string())?
            .timestamp();
        if t > now {
            #[allow(clippy::cast_precision_loss)]
            return Ok(t.as_millisecond() as f64 / 1000.0);
        }
        day = day.tomorrow().map_err(|e| e.to_string())?;
    }
}

/// Does this stored schedule carry `sid`? A stored id is compared with `==` against the RAW
/// value, so only a string can ever match a stored string id.
fn is_sched(s: &Value, sid: &Value) -> bool {
    s.get("id") == Some(sid)
}

async fn unschedule_reply(agent_id: &AgentId, sid: &str, kernel: &Arc<Kernel>) -> Value {
    let sid = json!(sid);
    let _turn = change_turn(agent_id, kernel).await;
    let mut schedules = match load_schedules(agent_id, kernel).await {
        Ok(schedules) => schedules,
        Err(e) => return persist_err("unschedule", &e),
    };
    let before = schedules.len();
    schedules.retain(|s| !is_sched(s, &sid));
    let removed = schedules.len() < before;
    if removed {
        if let Err(e) = save_schedules(agent_id, kernel, &schedules).await {
            return persist_err("unschedule", &e);
        }
        poke(kernel, agent_id);
    }
    json!({"removed": removed, "schedule_id": sid})
}

async fn list_reply(agent_id: &AgentId, kernel: &Arc<Kernel>) -> Value {
    let schedules: Vec<Value> = match load_schedules(agent_id, kernel).await {
        Ok(schedules) => schedules,
        Err(e) => return persist_err("list", &e),
    };
    json!({
        "schedules": schedules,
        "origin": TEXTS.render("list_origin", &[("agent_id", &agent_id.to_string())]),
    })
}

/// `pause`/`resume` — one schedule, or the whole scheduler.
///
/// The per-schedule reply leads with the FLAG, then the id (this key order).
async fn set_paused(
    agent_id: &AgentId,
    schedule_id: Option<String>,
    kernel: &Arc<Kernel>,
    verb: &str,
    flag_key: &str,
    paused: bool,
) -> Value {
    if let Some(sid) = schedule_id.map(Value::from) {
        let _turn = change_turn(agent_id, kernel).await;
        let mut schedules = match load_schedules(agent_id, kernel).await {
            Ok(schedules) => schedules,
            Err(e) => return persist_err(verb, &e),
        };
        let mut touched = 0;
        for s in schedules.iter_mut() {
            if is_sched(s, &sid) {
                s["paused"] = json!(paused);
                touched += 1;
            }
        }
        if touched > 0 {
            if let Err(e) = save_schedules(agent_id, kernel, &schedules).await {
                return persist_err(verb, &e);
            }
            poke(kernel, agent_id);
        }
        return json!({flag_key: touched > 0, "schedule_id": sid});
    }
    // the scheduler's own field: the write is a call (#795), so the verb defers and
    // answers once it is written (a refusal is the answer)
    let d = match kernel.defer() {
        Ok(d) => d,
        Err(refused) => return refused,
    };
    let reply = json!({flag_key: true, "scheduler_id": agent_id.as_str()});
    let k = Arc::clone(kernel);
    update_meta(
        agent_id,
        kernel,
        "paused",
        json!(paused),
        move |written| async move {
            let out = if fantastic_kernel::is_refused(&written) {
                written
            } else {
                reply
            };
            k.settle_deferred(
                d.pid(),
                fantastic_kernel::Outcome::of_reply(Some(d.pid()), out),
            );
        },
    )
    .await;
    Value::Null
}

async fn tick_now_reply(agent_id: &AgentId, sid: &str, kernel: &Arc<Kernel>) -> Value {
    let sid = json!(sid);
    let turn = change_turn(agent_id, kernel).await;
    let mut schedules = match load_schedules(agent_id, kernel).await {
        Ok(schedules) => schedules,
        Err(e) => return persist_err("tick_now", &e),
    };
    let Some(idx) = schedules.iter().position(|s| is_sched(s, &sid)) else {
        return json!({"error": TEXTS.render("not_found", &[("sid", &py_repr_value(&sid))])});
    };
    if let Err(why) = check_stored(&schedules[idx]) {
        return json!({"error": format!("tick_now: {why}")});
    }
    // Same order as the tick: bump → persist → fire.
    let count = schedules[idx]["run_count"].as_u64().unwrap_or_default();
    schedules[idx]["run_count"] = json!(count + 1);
    if let Err(e) = save_schedules(agent_id, kernel, &schedules).await {
        // ROLL THE BUMP BACK (`run_count` is decremented): `save_schedules` already
        // wrote the incremented list into the cache.
        schedules[idx]["run_count"] = json!(count);
        schedulers(kernel)
            .cache()
            .insert(agent_id.clone(), schedules);
        return persist_err("tick_now", &e);
    }
    drop(turn);
    // THE OUTCOME, not just the fact. `{fired:true}` alone hides a target that
    // refuses every fire (e.g. `{type:'tick'}` sent to an AI agent, which has no
    // such verb), and the model never learns the payload is wrong. The reply DEFERS until the fire settles (#795): nothing waits,
    // the fire's settle answers this call.
    let d = match kernel.defer() {
        Ok(d) => d,
        Err(refused) => return refused,
    };
    fire_one(agent_id, kernel, &schedules[idx], Some(d), None).await;
    Value::Null
}

async fn history_reply(agent_id: &AgentId, a: verbs::History, kernel: &Arc<Kernel>) -> Value {
    let limit = a.limit as usize;
    // every fire, then the newest `limit` of them.
    let fires: Vec<Value> = match read_history(agent_id, kernel, 2 * HISTORY_MAX).await {
        Ok(fires) => fires,
        Err(e) => return persist_err("history", &e),
    };
    let from = fires.len().saturating_sub(limit);
    let mut entries = fires[from..].to_vec();
    if let Some(sid) = a.schedule_id.map(Value::from) {
        entries.retain(|e| e.get("schedule_id") == Some(&sid));
    }
    let n = entries.len();
    json!({
        "history": entries,
        "count": n,
        "origin": TEXTS.render("history_origin", &[("agent_id", &agent_id.to_string())]),
    })
}

#[cfg(test)]
mod tests;

/// The descriptions of this crate's verb and record schemas, by key (#760).
/// The model-visible text this crate builds (#760), by key.
static TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/texts.txt"));

pub(crate) static SCHEMA_TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/schema.txt"));
