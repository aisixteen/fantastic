//! Event routing + the status phase machine.
//!
//! Stream events go out by ONE rule: every event lands on the BACKEND's inbox tagged with
//! the `client_id` of the caller whose pass it is, and each view watching the agent (the
//! browser's WS subscription, the terminal) draws it, whoever made the call. No fan-out to
//! other agents, and no agent is found by a fixed id.

use crate::helpers::now_secs;
use crate::state::BackendState;
use crate::stream_parts::{Part, PartEvent, PartSplitter};
use fantastic_kernel::{AgentId, Kernel};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Route a streaming event to the originating caller: the agent's own inbox,
/// tagged with the caller's `client_id` (the ONE rule).
pub async fn to_caller(kernel: &Arc<Kernel>, self_id: &AgentId, client_id: &str, mut ev: Value) {
    if let Value::Object(ref mut obj) = ev {
        obj.insert("client_id".to_string(), json!(client_id));
        obj.entry("source")
            .or_insert_with(|| Value::String(self_id.as_str().to_string()));
    }
    // ONE MODEL, MANY VIEW-MODELS: every event lands on the AGENT'S inbox, tagged
    // with `client_id`, whoever made the call, so every view watching the agent
    // (the web's bytes, the terminal's) follows the same state. A synthetic client
    // id has no Agent and no watcher set: a watcher subscribes to the AGENT.
    kernel.emit(self_id, ev).await;
}

/// Broadcast a structured `status` event AND update the current entry's
/// phase so the on-demand `status` verb stays in sync.
pub async fn emit_status(
    kernel: &Arc<Kernel>,
    state: &Arc<BackendState>,
    self_id: &AgentId,
    client_id: &str,
    phase: &str,
    extra_detail: Map<String, Value>,
) {
    let (send_id, started_at) = {
        let mut cur = state.current_meta.lock().expect("current poisoned");
        if let Some(c) = cur.as_mut() {
            c.phase = phase.to_string();
            (Some(c.send_id.clone()), Some(c.started_at))
        } else {
            (None, None)
        }
    };
    // the messages stored and not read yet: the next pass reads them
    let queue_depth = state.life.lock().expect("life poisoned").unread.len();
    let mut detail = extra_detail;
    if let Some(sid) = send_id {
        detail.entry("send_id").or_insert(json!(sid));
    }
    if let Some(t) = started_at {
        detail.entry("started_at").or_insert(json!(t));
    }
    detail
        .entry("queue_depth")
        .or_insert(json!(queue_depth as u64));
    let ev = json!({
        "type": "status",
        "source": self_id.as_str(),
        "phase": phase,
        "detail": Value::Object(detail),
        "ts": now_secs(),
    });
    to_caller(kernel, self_id, client_id, ev).await;
}

/// Routes part events ([`crate::stream_parts`]), deltas BATCHED so a token-rate stream
/// does not become a token-rate event stream.
///
/// Every part (prose and thought: the live stream shows text only, #854) goes on the
/// agent's own inbox, tagged with `client_id` (none for the terminal caller).
pub struct PartPublisher {
    kernel: Arc<Kernel>,
    self_id: AgentId,
    client_id: String,
    /// THE ANCHOR: the message this pass answers (`re=current_task()`) —
    /// where a consumer places the draft in its own (possibly folded) history.
    re: Option<i64>,
    /// `(stream_id, part, text)` held, in insertion order.
    pending: Vec<(String, Part, String)>,
    last: HashMap<String, Instant>,
    /// A timer runs that sends what is held ([`PassParts::show`]).
    timed: bool,
}

impl PartPublisher {
    /// Deltas of one part are sent at most this often.
    pub const BATCH: Duration = Duration::from_millis(50);

    /// A publisher for one pass of `self_id`, answering `client_id`; `re` is the
    /// message this pass answers (`part_start` carries it).
    #[must_use]
    pub fn new(kernel: Arc<Kernel>, self_id: AgentId, client_id: String, re: Option<i64>) -> Self {
        Self {
            kernel,
            self_id,
            client_id,
            re,
            pending: Vec::new(),
            last: HashMap::new(),
            timed: false,
        }
    }

    /// How long the delta of part `sid` is still held; zero when it may go now.
    fn held_for(&self, sid: &str) -> Duration {
        self.last
            .get(sid)
            .map_or(Duration::ZERO, |t| Self::BATCH.saturating_sub(t.elapsed()))
    }

    /// When the next held delta may go, from now; `None` when none is held.
    fn next_due(&self) -> Option<Duration> {
        self.pending.iter().map(|(s, _, _)| self.held_for(s)).min()
    }

    /// Send every held delta whose time has come.
    async fn flush_due(&mut self) {
        let due: Vec<String> = self
            .pending
            .iter()
            .filter(|(s, _, _)| self.held_for(s).is_zero())
            .map(|(s, _, _)| s.clone())
            .collect();
        for sid in due {
            self.flush(&sid).await;
        }
    }

    async fn send(&self, part: &Part, mut ev: Map<String, Value>) {
        ev.insert("stream_id".to_string(), json!(part.stream_id));
        ev.insert("source".to_string(), json!(self.self_id.as_str()));
        // DELTAS ARE QUIET: the agent's inbox (and its watchers) only, never the state
        // stream — a token-rate stream would flood every subscriber. `part_start`/
        // `part_end`/`part_abort` stay on it.
        let quiet = ev.get("type").and_then(Value::as_str) == Some("part_delta");
        // on the agent's inbox for every caller: the terminal's own feed renders tokens,
        // and a web view watching the agent draws the parts
        ev.insert("client_id".to_string(), json!(self.client_id));
        self.emit(&self.self_id, Value::Object(ev), quiet).await;
    }

    async fn emit(&self, target: &AgentId, ev: Value, quiet: bool) {
        if quiet {
            self.kernel.emit_quiet(target, ev).await;
        } else {
            self.kernel.emit(target, ev).await;
        }
    }

    async fn flush(&mut self, sid: &str) {
        let Some(at) = self.pending.iter().position(|(s, _, _)| s == sid) else {
            return;
        };
        let (_, part, text) = self.pending.remove(at);
        self.last.insert(sid.to_string(), Instant::now());
        let mut ev = Map::new();
        ev.insert("type".to_string(), json!("part_delta"));
        ev.insert("text".to_string(), json!(text));
        self.send(&part, ev).await;
    }

    /// Publish `events`; `flush_all` flushes every held delta (the pass is
    /// over) — `push(events, final=True)`.
    pub async fn push(&mut self, events: Vec<PartEvent>, flush_all: bool) {
        for ev in events {
            let sid = ev.part().stream_id.clone();
            match ev {
                PartEvent::Start(part) => {
                    let mut m = Map::new();
                    m.insert("type".to_string(), json!("part_start"));
                    m.extend(part.head());
                    if let Some(re) = self.re {
                        m.insert("re".to_string(), json!(re));
                    }
                    self.send(&part, m).await;
                    self.last.insert(sid, Instant::now());
                }
                PartEvent::Delta(part, text) => {
                    match self.pending.iter_mut().find(|(s, _, _)| *s == sid) {
                        Some(held) => {
                            held.1 = part;
                            held.2.push_str(&text);
                        }
                        None => self.pending.push((sid.clone(), part, text)),
                    }
                    if self.held_for(&sid).is_zero() {
                        self.flush(&sid).await;
                    }
                }
                PartEvent::End(part, ok) => {
                    self.flush(&sid).await;
                    let mut m = Map::new();
                    m.insert("type".to_string(), json!("part_end"));
                    if let Some(ok) = ok {
                        m.insert("ok".to_string(), json!(ok));
                    }
                    self.send(&part, m).await;
                }
                PartEvent::Abort(part, why) => {
                    self.pending.retain(|(s, _, _)| *s != sid);
                    let mut m = Map::new();
                    m.insert("type".to_string(), json!("part_abort"));
                    m.insert("reason".to_string(), json!(why));
                    self.send(&part, m).await;
                }
            }
        }
        if flush_all {
            let held: Vec<String> = self.pending.iter().map(|(s, _, _)| s.clone()).collect();
            for sid in held {
                self.flush(&sid).await;
            }
        }
    }
}

/// One pass's streaming parts — the splitter and its publisher, kept on the
/// in-flight entry (`_current[id]["parts"]`) so `stop` can find a part and
/// `on_cancel` can abort the open ones.
pub struct PassParts {
    /// Splits the raw stream into parts.
    pub splitter: PartSplitter,
    /// Routes the parts' events.
    pub publisher: PartPublisher,
}

impl PassParts {
    /// The next chunk of the pass's text, shown as it comes. A delta that came too soon after
    /// the last one is held; it goes out by itself once [`PartPublisher::BATCH`] is over, so
    /// a model that pauses leaves none of its text unseen (#1424).
    pub async fn show(this: &Arc<tokio::sync::Mutex<Self>>, chunk: &str) {
        let mut p = this.lock().await;
        let evs = p.splitter.feed(chunk);
        p.publisher.push(evs, false).await;
        if p.publisher.timed {
            return;
        }
        let Some(mut wait) = p.publisher.next_due() else {
            return;
        };
        p.publisher.timed = true;
        drop(p);
        let parts = Arc::clone(this);
        fantastic_kernel::tasks::spawn_inherit(async move {
            loop {
                tokio::time::sleep(wait).await;
                let mut p = parts.lock().await;
                p.publisher.flush_due().await;
                match p.publisher.next_due() {
                    Some(next) => wait = next,
                    None => {
                        p.publisher.timed = false;
                        return;
                    }
                }
            }
        });
    }
}

impl std::fmt::Debug for PassParts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PassParts")
            .field("splitter", &self.splitter)
            .finish_non_exhaustive()
    }
}
