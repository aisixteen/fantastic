//! Per-agent coordination state, keyed by agent id in a map kept ON THE
//! KERNEL ([`fantastic_kernel::Kernel::extension`]): two kernels in one
//! process never see each other's agents. State is shared across backends —
//! an ollama agent's id never collides with a vllm agent's id, so both coexist
//! safely. The provider (built per agent) is the only per-backend seam.

use crate::helpers::{now_secs, safe_client};
use fantastic_kernel::{AgentId, Kernel};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::sync::Mutex as AsyncMutex;

/// The pass in flight (used by `status`, `stop` and `on_cancel`).
#[derive(Clone, Debug)]
pub struct CurrentEntry {
    /// Sanitised caller client id.
    pub client_id: String,
    /// The user text for this submission.
    pub text: String,
    /// Correlation id for status events.
    pub send_id: String,
    /// When the first message this pass reads arrived.
    pub queued_at: f64,
    /// The sender's id (the calling agent, else the client): the `source` of the
    /// incoming row.
    pub origin: String,
    /// When the pass started.
    pub started_at: f64,
    /// Current phase of the call: queued|thinking|streaming|retrying, or the phase that ended it.
    pub phase: String,
    /// Accumulated streamed text (for status snapshots).
    pub text_so_far: String,
    /// Last tool entry (entry/exit), for status snapshots.
    pub last_tool: Option<Value>,
    /// The KERNEL EXECUTION of the pass's request in flight: the provider's
    /// `complete` call, or the chat's own task that reads an in-process provider.
    /// `stop` cancels it; the bundle's `on_cancel` matches on it to know the killed
    /// task is ITS pass's request (not some other dispatch on the same agent).
    pub task_id: Option<String>,
    /// This pass's STREAMING PARTS — the splitter + publisher the stream loop
    /// feeds. `stop` checks a `stream_id`
    /// against it; `on_cancel` aborts its open parts. `None` until the provider
    /// pass starts.
    pub parts: Option<Arc<AsyncMutex<crate::events::PassParts>>>,
    /// Fired by `stop`: an in-process provider's read watches it and drops the
    /// stream, so a stop reaches the stream whether or not the kernel's task walk
    /// does (#177).
    pub abort: Arc<tokio::sync::Notify>,
    /// Who stopped this generation with the `stop` verb — the caller's id, or
    /// `"operator"`. The cut marker names them.
    pub stopped_by: Option<String>,
    /// The pass reads only this layer's own text (a notice).
    pub notice: bool,
    /// The row the pass answers: the newest it reads, its answer row's parent.
    pub(crate) answers: i64,
    /// The messages the pass took to read: unread again when a pause or a forced message
    /// ends it before its first request.
    pub(crate) tail: Vec<Arrival>,
    /// The pass's wrong answers and the notes that asked again, as sent: every request of the
    /// pass ends with them, and however the pass ends they are stored ([`attempt_rows`]).
    pub(crate) reask: Vec<Value>,
    /// The row of the pass's finished answer, from the moment it is written: a stop then
    /// keeps that row and only its calls do not go out.
    pub(crate) answer: Option<i64>,
    /// `text_so_far` is a whole answer, only asked about ([`crate::agent_loop`], #1527): a
    /// forced message keeps it as it is, never as a cut one.
    pub(crate) whole: bool,
    /// The number of the pass's request in flight: a request id recorded late is not
    /// taken for a newer one's.
    pub(crate) request: u64,
}

/// THE ATTEMPTS ARE STORED (owner, 2026-12-03): each wrong answer and its re-ask (`reask`) were sent
/// to the model, so they are kept as rows, in the order sent and before the row that ends the
/// pass. Their ids are minted here, before that row's. They leave the model's view once they are
/// corrected ([`crate::machine::without_corrected`]).
pub(crate) fn attempt_rows(kernel: &Kernel, reask: &[Value], parent: i64) -> Vec<Value> {
    reask
        .iter()
        .map(|m| json!({"role": m["role"], "content": m["content"], "kind": "attempt", "id": kernel.mint_id(), "parent": parent}))
        .collect()
}

/// Per-agent coordination state. Cloning the `Arc` is cheap.
pub struct BackendState {
    /// Snapshot for the `status` verb. `Some` iff a pass is in flight.
    pub current_meta: Mutex<Option<CurrentEntry>>,
    /// THE AGENT'S LIFE (#795): whether a pass runs, the messages stored and not yet
    /// read by one, and the calls its answers have in flight.
    pub(crate) life: Mutex<Life>,
    /// Told whenever [`Life`] changes: a test waits on it for the agent to be quiet.
    pub(crate) life_changed: tokio::sync::Notify,
    /// How this agent's passes reach their model: set by every call the bundle
    /// answers, read by a pass that starts outside a call (a reply's wake, the next
    /// pass over the messages a pass did not read).
    pub(crate) machine: Mutex<Option<Machine>>,
    /// PUBLIC last context-overflow projection summary (the `context_status`
    /// verb's `last_projection`). `{fired, strategy?, kept_messages?,
    /// dropped_messages?, summarized?, too_small?}`. Free of internal bookkeeping.
    pub projection: Mutex<Option<Value>>,
    /// PRIVATE reaction cursor: `(fired_at_index, client_id)` where the last
    /// compaction notice landed in the durable store, so `derive_reaction`
    /// can scan from there. Never surfaced in a verb reply.
    pub compaction_mark: Mutex<Option<(usize, String)>>,
    /// Fold rows written since the last automatic `context_recall`.
    /// Every `RECALL_EVERY`-th batch marks a recall due.
    pub folds_since: Mutex<usize>,
    /// A `context_recall` is owed at the start of the next pass.
    /// "When it feels it folded, it runs context_recall": at the
    /// start of the NEXT pass, over the new head. Debounced, because a recall is
    /// a model call and one after every fold batch doubled the pass price.
    pub recall_due: Mutex<bool>,
    /// Where the last assembled body came from — `"array"` (the view array),
    /// `"store"` (no view yet) or `"store (stale array)"`. Reported by `context_status`.
    pub view_source: Mutex<Option<String>>,
    /// What the previous request of this chat carried, for the next row's `parts`
    /// delta and running totals; `None` on a fresh start and after a compaction.
    pub(crate) prev_request: Mutex<Option<crate::row_attrs::PrevRequest>>,
    /// TOKEN CALIBRATION: the prompt size the endpoint
    /// REPORTED for the last pass divided by our own estimate of what we sent.
    /// The estimate is chars/4 over the rendered messages; a real tokenizer
    /// disagrees with it, per model and per language. The budget is measured in
    /// ESTIMATE units scaled by this ratio, so what triggers a compaction is what
    /// the window really holds. `None` (read as 1.0) until an endpoint reports.
    pub calib: Mutex<Option<f64>>,
    /// The endpoint's last reported prompt size.
    pub reported: Mutex<Option<i64>>,
    /// When the last provider pass ended (unix seconds) — `fork_points` reads it
    /// to say whether the prompt cache is still warm.
    pub last_send_secs: Mutex<Option<f64>>,
    /// The passes in a row whose answer held a bad block beside calls that ran (#1252), per
    /// client the passes answer: a slip counts toward `CALL_RETRIES`, a clean answer for the
    /// same client resets it.
    pub slipped: Mutex<HashMap<String, usize>>,
    /// The provider and model the chat's `provider_capabilities` were last checked for in
    /// this incarnation: the provider is asked again at the first pass after a boot and
    /// whenever either changes (#622).
    pub caps_checked: Mutex<Option<(String, String)>>,
    /// Arrivals take it one at a time, from minting their row id to the row landing in the
    /// head (#868): the ids of the rows an agent receives are in the order they were stored.
    pub(crate) arrivals: Arc<tokio::sync::Mutex<()>>,
    /// The system block this run built at its first request (#868): fixed for the run, so a
    /// record edit takes effect at the next restart, when this state is built again.
    pub(crate) system_block: Mutex<Option<Vec<crate::model_format::map::SysPiece>>>,
    /// The chat's current one-line summary `(text, ts)`: its latest `line_summary` call
    /// ([`crate::line_summary`]), restored from its history at boot.
    pub line_summary: Mutex<Option<(String, f64)>>,
    /// The questions the chat asked the person and the person has not answered, by their
    /// `re` (#1260, [`crate::asked`]): read from its history at boot, then kept by its own
    /// asks and the answers it receives. The history is what holds them; this is its reading.
    pub asked: Mutex<std::collections::BTreeMap<i64, Value>>,
    /// The questions whose answer was taken, by their `re`: a second answer is refused
    /// ([`crate::asked::take`]). Read from the history at boot with `asked`.
    pub(crate) taken: Mutex<std::collections::HashSet<i64>>,
    /// The setup that runs in the chat ([`crate::setup`], #1474), read from its history at boot.
    pub(crate) setup: Mutex<Option<crate::setup::Running>>,
    /// Whether `asked` and `taken` were read from the history, and what goes on once they are
    /// ([`crate::asked::known`]).
    pub(crate) asked_read: Mutex<crate::asked::Known>,
    /// The model the chat's provider last named (#766): the `model` of a pass's reply and
    /// of a `capabilities` answer. RAM only; the second source of the model id a pass's
    /// call format is chosen by, cleared when the record's `(provider_id, model)` changes.
    pub(crate) model_seen: Mutex<Option<String>>,
    /// The record's `(provider_id, model)` pair the model id was last resolved for (#766).
    pub(crate) model_key: Mutex<Option<crate::model_format::model_id::ModelKey>>,
    /// The record's `(provider_id, model)` pair the chat's last pass ended for want of a
    /// model with ([`crate::model_format::model_id::note_no_model`]): its `status` says
    /// `no_model` while the pair is the same and no source names a model. RAM only.
    pub(crate) no_model: Mutex<Option<(String, String)>>,
    /// The chat's own RENDER CACHE (#766): its rows rendered for the model type, RAM
    /// only, bounded by its record's `render_cache_bytes`. It goes with this state.
    pub(crate) render_cache: Arc<crate::model_format::cache::RenderCache>,
    /// The large replies (by pid) this run asked a summary of (#960): each is asked once
    /// per run, whatever the answer; RAM only, so a restart may ask once more.
    pub(crate) summaries_asked: Mutex<std::collections::HashSet<i64>>,
    /// The chat's token counts since its first pass (#766, 1.7): RAM, `None` until seeded
    /// from the newest assistant row ([`crate::used::seed`]).
    pub(crate) used_running: Mutex<Option<crate::used::Used>>,
    /// The chat's cost since its first pass (#970): RAM, `None` until seeded from the
    /// newest assistant row that carries `cost.running` ([`crate::used::seed`]).
    pub(crate) cost_running: Mutex<Option<crate::row_attrs::Running>>,
    /// Token counts with no row yet (#766, 1.7): they land on the next stored assistant
    /// row ([`crate::used::land`]); a process that dies loses them.
    pub(crate) used_pending: Mutex<crate::used::Pending>,
    /// The model type of the chat's last finished pass (#766, 1.7): the calibration
    /// belongs to it, and is cleared before a pass of another type is projected.
    pub(crate) last_type: Mutex<Option<&'static str>>,
    /// How many trace rows the chat's store holds (#766, 1.10): RAM, read from the store
    /// once per process, before the chat's first trace append; then kept by the writer.
    pub(crate) trace_count: Mutex<Option<usize>>,
    /// The system block last written to `last_system_block.txt` ([`crate::audit`], #942): RAM
    /// only, so an unchanged block is not written again; never read to restore anything.
    pub(crate) audit_block: Mutex<Option<String>>,
}

/// One message stored in the agent's memory and not yet read by a pass.
#[derive(Clone, Debug)]
pub(crate) struct Arrival {
    /// Its stored row's id.
    pub(crate) row_id: i64,
    /// The sanitised client id it came with.
    pub(crate) client_id: String,
    /// The sender's id (the calling agent, else the client id).
    pub(crate) origin: String,
    /// Its text, as stored.
    pub(crate) text: String,
    /// Its correlation id for status events.
    pub(crate) send_id: String,
    /// When it arrived.
    pub(crate) at: f64,
    /// This layer's own text (a notice).
    pub(crate) notice: bool,
}

/// THE AGENT'S LIFE (#795): it is woken by messages, one pass at a time.
#[derive(Default)]
pub(crate) struct Life {
    /// A pass is running: from its start to the write of its answer row.
    pub(crate) running: bool,
    /// The number of the pass in flight, raised when one starts and when `stop` or
    /// a cancel ends one: a request settle that names an older one is not acted on.
    pub(crate) epoch: u64,
    /// Messages stored and not yet read, in arrival order: the next pass reads them
    /// all.
    pub(crate) unread: Vec<Arrival>,
    /// The messages being stored, by row, each with the pass that read it from the store before
    /// the store's answer to the write came here: that one goes on no unread list.
    pub(crate) landing: HashMap<i64, Option<u64>>,
    /// The calls the agent's answers sent whose replies have not come yet.
    pub(crate) open: usize,
    /// The answers a reply to a call of which is still to come back to the agent, older ones
    /// included ([`crate::life::Asked`]): while there is one, the agent is not done.
    pub(crate) waits: usize,
    /// The last pass's end said that the agent waits, and nothing has said since that it rests.
    pub(crate) told_waits: bool,
    /// Paused (#219): arrivals are stored and unread, and no pass starts.
    pub(crate) paused: bool,
    /// The boot's store reads have not all run yet (#795): arrivals are stored, and
    /// no pass starts until the boot wakes the agent.
    pub(crate) booting: bool,
    /// How many times a `stop`, a pause or a boot ended the agent's work: a reply its
    /// earlier answers routed, landing after, is recorded `late` and wakes nothing.
    pub(crate) stops: u64,
    /// How many times a `context_clear` started a new thread: a reply to a call of the old
    /// thread, or the end of a job it started, is a `late` row and wakes nothing.
    pub(crate) clears: u64,
}

/// Builds the provider of a pass over the kernel it is given. It keeps none: the state
/// lives in the kernel's own extension, and a kernel its own state holds is never freed.
pub(crate) type ProviderFor =
    Arc<dyn Fn(&Arc<Kernel>) -> Arc<dyn crate::provider::Provider> + Send + Sync>;

/// What a pass needs that only a call to the bundle hands over: the provider, and the
/// backend's knobs.
#[derive(Clone)]
pub(crate) struct Machine {
    /// Builds the provider of a pass.
    pub(crate) provider: ProviderFor,
    /// The backend's knobs.
    pub(crate) cfg: crate::agent_loop::BackendConfig,
}

impl BackendState {
    /// The life changed: whoever waits for the agent to be quiet looks again.
    pub(crate) fn changed(&self) {
        self.life_changed.notify_waiters();
    }

    /// QUIET: no pass runs, nothing is unread, and no call its answers sent is still
    /// owed a reply.
    pub(crate) fn is_quiet(&self) -> bool {
        let life = self.life.lock().expect("life poisoned");
        !life.running && !life.booting && life.unread.is_empty() && life.open == 0
    }

    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            current_meta: Mutex::new(None),
            life: Mutex::new(Life::default()),
            life_changed: tokio::sync::Notify::new(),
            machine: Mutex::new(None),
            projection: Mutex::new(None),
            compaction_mark: Mutex::new(None),
            folds_since: Mutex::new(0),
            recall_due: Mutex::new(false),
            view_source: Mutex::new(None),
            prev_request: Mutex::new(None),
            calib: Mutex::new(None),
            reported: Mutex::new(None),
            last_send_secs: Mutex::new(None),
            slipped: Mutex::new(HashMap::new()),
            caps_checked: Mutex::new(None),
            arrivals: Arc::new(tokio::sync::Mutex::new(())),
            system_block: Mutex::new(None),
            setup: Mutex::new(None),
            line_summary: Mutex::new(None),
            asked: Mutex::new(std::collections::BTreeMap::new()),
            taken: Mutex::new(std::collections::HashSet::new()),
            asked_read: Mutex::new(crate::asked::Known::default()),
            model_seen: Mutex::new(None),
            no_model: Mutex::new(None),
            model_key: Mutex::new(None),
            render_cache: Arc::new(crate::model_format::cache::RenderCache::new()),
            used_running: Mutex::new(None),
            cost_running: Mutex::new(None),
            used_pending: Mutex::new(crate::used::Pending::default()),
            last_type: Mutex::new(None),
            trace_count: Mutex::new(None),
            audit_block: Mutex::new(None),
            summaries_asked: Mutex::new(std::collections::HashSet::new()),
        })
    }
}

/// THE AI AGENTS' STATE OF ONE KERNEL: every agent's [`BackendState`] and how many times
/// each has booted. Kept on the kernel ([`Kernel::extension`]), so a second kernel in the
/// same process starts with none.
#[derive(Default)]
struct AiStates {
    backends: Mutex<HashMap<AgentId, Arc<BackendState>>>,
    incarnations: Mutex<HashMap<AgentId, u64>>,
}

/// The state this kernel keeps for its AI agents.
fn states(kernel: &Kernel) -> Arc<AiStates> {
    kernel.extension::<AiStates>("ai_core.state")
}

/// Get (or lazily create) the state for an agent.
pub fn state_for(kernel: &Kernel, agent_id: &AgentId) -> Arc<BackendState> {
    let st = states(kernel);
    let mut map = st.backends.lock().expect("BACKENDS poisoned");
    Arc::clone(
        map.entry(agent_id.clone())
            .or_insert_with(BackendState::new),
    )
}

/// The state the agent already has, never creating one.
pub(crate) fn existing(kernel: &Kernel, agent_id: &AgentId) -> Option<Arc<BackendState>> {
    states(kernel)
        .backends
        .lock()
        .expect("BACKENDS poisoned")
        .get(agent_id)
        .map(Arc::clone)
}

/// This agent's current incarnation (0 before its first boot): how many times it has
/// BOOTED on this kernel. A delivery captures it when it is decided; a reply that
/// crosses the next boot answered a call the previous incarnation made.
#[must_use]
pub fn incarnation(kernel: &Kernel, agent_id: &AgentId) -> u64 {
    *states(kernel)
        .incarnations
        .lock()
        .expect("incarnations poisoned")
        .get(agent_id)
        .unwrap_or(&0)
}

/// A boot: the agent is a NEW incarnation from here on. Every backend's `boot`
/// verb calls this first.
pub fn bump_incarnation(kernel: &Kernel, agent_id: &AgentId) {
    let st = states(kernel);
    let mut m = st.incarnations.lock().expect("incarnations poisoned");
    *m.entry(agent_id.clone()).or_insert(0) += 1;
}

/// `true` iff a pass is in flight right now, from its first step (#795): its life says
/// `running`.
pub fn is_generating(kernel: &Kernel, agent_id: &AgentId) -> bool {
    existing(kernel, agent_id).is_some_and(|s| s.life.lock().expect("life poisoned").running)
}

/// WAIT UNTIL `agent_id` IS QUIET ([`BackendState::is_quiet`]) or `within` passes:
/// `true` when it is. Woken by the life's changes, never a clock; the bound is only
/// the failure. Tests and harnesses read the end of an agent's work through it.
pub async fn until_quiet(kernel: &Kernel, agent_id: &AgentId, within: std::time::Duration) -> bool {
    let st = state_for(kernel, agent_id);
    let wait = async {
        loop {
            let changed = st.life_changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if st.is_quiet() {
                return;
            }
            changed.await;
        }
    };
    tokio::time::timeout(within, wait).await.is_ok()
}

/// TEST SUPPORT: wait until EVERY agent of `kernel` is quiet — a reply one delivers may
/// wake another, so the agents are looked at again until one sweep finds them all quiet.
/// `false` when `within` passed first.
#[cfg(any(test, feature = "test-support"))]
pub async fn settle(kernel: &Arc<fantastic_kernel::Kernel>, within: std::time::Duration) -> bool {
    let deadline = tokio::time::Instant::now() + within;
    loop {
        let mut all = true;
        for id in kernel.agent_ids() {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            if !state_for(kernel, &id).is_quiet() {
                all = false;
                if !until_quiet(kernel, &id, left).await {
                    return false;
                }
            }
        }
        if all {
            return true;
        }
    }
}

/// Drop the agent's state slot (its delete). An in-flight `send` is a
/// KERNEL task — it dies with the agent's dispatches, not through a bundle-held
/// handle.
pub fn drop_state(kernel: &Kernel, agent_id: &AgentId) {
    let removed = states(kernel)
        .backends
        .lock()
        .expect("BACKENDS poisoned")
        .remove(agent_id);
    // a pass whose request settles after this acts on nothing
    if let Some(state) = removed {
        let mut life = state.life.lock().expect("life poisoned");
        life.epoch += 1;
        life.running = false;
        life.unread.clear();
    }
}

// ── status snapshot ─────────────────────────────────────────────────

/// The `current` block of a status snapshot — the two
/// shapes, which are NOT the same dict with a flag.
///
/// WITH a requesting client the block is BUILT: `{phase, send_id, started_at,
/// elapsed, is_mine}`, plus this caller's own text when the pass is theirs.
/// WITHOUT one it is the in-flight ENTRY with its text-bearing keys removed
/// (the text is redacted), so it keeps `client_id` and `queued_at` and carries the
/// entry's own key order. Each shape keeps its own keys.
fn current_out(c: &CurrentEntry, requesting: Option<&str>) -> Value {
    let elapsed = now_secs() - c.started_at;
    let Some(req) = requesting else {
        return json!({
            "client_id": c.client_id,
            "send_id": c.send_id,
            "queued_at": c.queued_at,
            "started_at": c.started_at,
            "phase": c.phase,
            "elapsed": elapsed,
            "is_mine": false,
        });
    };
    let is_mine = req == c.client_id;
    let mut out = json!({
        "phase": c.phase,
        "send_id": c.send_id,
        "started_at": c.started_at,
        "elapsed": elapsed,
        "is_mine": is_mine,
    });
    if is_mine {
        let obj = out.as_object_mut().expect("object literal");
        // its head, as `history` shows a row's: the message itself is a stored row (#1310)
        obj.insert("text".to_string(), json!(crate::verbs::head_of(&c.text)));
        obj.insert("text_so_far".to_string(), json!(c.text_so_far));
        if let Some(t) = &c.last_tool {
            obj.insert("last_tool".to_string(), t.clone());
        }
    }
    out
}

/// Build the `status` verb reply (privacy-filtered).
pub fn status_snapshot(kernel: &Kernel, agent_id: &AgentId, client_id: Option<&str>) -> Value {
    // A CLIENT THAT NAMES ITSELF gets its own entries in full; an EMPTY or absent one
    // takes the redacted branch and the reply echoes what it sent.
    let requesting = client_id.filter(|c| !c.is_empty()).map(safe_client);
    let echoed_client = match (&requesting, client_id) {
        (Some(c), _) => json!(c),
        (None, Some(raw)) => json!(raw),
        (None, None) => Value::Null,
    };
    let state = state_for(kernel, agent_id);
    let cur = state.current_meta.lock().expect("current poisoned").clone();

    let current = cur
        .as_ref()
        .map(|c| current_out(c, requesting.as_deref()))
        .unwrap_or(Value::Null);

    let mut out = json!({
        "source": agent_id.as_str(),
        "client_id": echoed_client,
        // A PASS IN FLIGHT, from its first step (#795): its reads, its request, its row
        "generating": state.life.lock().expect("life poisoned").running,
        "current": current,
        "inquiry_from": crate::route::inquiry_askers(kernel, agent_id.as_str()),
    });
    // NO MODEL FOR A PASS: said while the chat's setup answers in a model's place, and when its
    // last pass ended for want of one and nothing has named one since; absent, a pass has a
    // model or nothing is known yet
    let meta = crate::helpers::agent_meta(agent_id, kernel);
    if crate::setup::runs(kernel, agent_id)
        || crate::model_format::model_id::lacks_model(&meta, &state)
    {
        out["no_model"] = json!(true);
    }
    out
}
