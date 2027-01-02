//! Pause / resume (#219). A paused AI agent stops its pass in flight and HOLDS every
//! incoming message: each is stored as it arrives, as any message is (#795), and no
//! pass starts. The pause state is a row in the agent's own store, so a restart reads
//! it back: a paused agent boots paused, and the messages it holds are the ones stored
//! after its last answer.
//!
//! Rows (in this agent's store head):
//!   `{kind:"pause", paused_since}`   — the agent is paused from here on
//!   `{kind:"resume", role:"user"}`   — released: ONE pass reads every message held
//!
//! The chat says so on its own inbox, as a `status`: `paused` when the pause verb
//! pauses it and when it boots with its store saying paused; `idle` when a resume
//! has nothing held (held messages, released, move it through a pass's own phases).

use std::sync::Arc;

use fantastic_kernel::bundle::BundleError;
use fantastic_kernel::{AgentId, Kernel};
use serde_json::{json, Value};

use crate::events::emit_status;
use crate::helpers::now_secs;
use crate::memory::MemResult;
use crate::row::Row;
use crate::state::state_for;

const PAUSE: &str = "pause";
const RESUME: &str = "resume";

/// The last `pause` row of `rows`, as a new row: a clear writes it again behind itself, so
/// the new thread says the agent is paused, since when and why.
pub(crate) fn again(rows: &[Row]) -> Value {
    let was = rows
        .iter()
        .rev()
        .find(|r| r.get("kind").and_then(Value::as_str) == Some(PAUSE));
    let since = was.and_then(|r| r.get("paused_since").and_then(Value::as_f64));
    json!({
        "kind": PAUSE,
        "paused_since": since.unwrap_or_else(now_secs),
        "reason": was.and_then(|r| r.get("reason")),
    })
}

/// The pause state as the store head shows it.
pub struct PauseView {
    /// Paused right now.
    pub paused: bool,
    /// When the current pause began (`paused_since`), if paused.
    pub since: Option<f64>,
}

/// The pause state off the store head's `rows`: the last `pause`/`resume` row decides
/// whether the agent is paused.
fn view_of(rows: &[Row]) -> PauseView {
    let mut out = PauseView {
        paused: false,
        since: None,
    };
    for r in rows {
        match r.get("kind").and_then(Value::as_str) {
            Some(PAUSE) => {
                out.paused = true;
                out.since = r.get("paused_since").and_then(Value::as_f64);
            }
            Some(RESUME) => {
                out.paused = false;
                out.since = None;
            }
            _ => {}
        }
    }
    out
}

/// The pause state, as a step (#795): the store head read ([`crate::steps::head`]),
/// then [`view_of`].
async fn view<R, F, Fut>(agent_id: &AgentId, kernel: &Arc<Kernel>, rec: R, next: F)
where
    R: Send + 'static,
    F: FnOnce(R, MemResult<PauseView>) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    crate::steps::head(agent_id, kernel, rec, move |rec, rows| {
        next(rec, rows.map(|r| view_of(&r)))
    })
    .await;
}

/// The chat's `status` outside a call — `paused` or `idle` — on its own inbox. No
/// message's client is in play, so the status names the agent's own id as its client.
async fn announce(agent_id: &AgentId, kernel: &Arc<Kernel>, phase: &str) {
    emit_status(
        kernel,
        &state_for(kernel, agent_id),
        agent_id,
        agent_id.as_str(),
        phase,
        serde_json::Map::new(),
    )
    .await;
}

/// THE CONVERSATION CHANGED OUTSIDE A PASS (another agent's `context_fold` or `context_clear`):
/// the chat says the state it is in, `paused` or `idle`, once what it stored can be read. A pass
/// tells its end; without this no view hears of the change until the next pass.
pub(crate) async fn changed_outside_a_pass(agent_id: &AgentId, kernel: &Arc<Kernel>) {
    let phase = if held(kernel, agent_id) {
        "paused"
    } else {
        "idle"
    };
    announce(agent_id, kernel, phase).await;
}

/// Whether the chat is paused now, as its state holds it, never creating the state:
/// `false` for an agent with no state on this kernel yet. A follower that starts after
/// the chat said `paused` at its boot reads it here (#709).
#[must_use]
pub fn held(kernel: &Kernel, agent_id: &AgentId) -> bool {
    crate::state::existing(kernel, agent_id)
        .is_some_and(|s| s.life.lock().expect("life poisoned").paused)
}

/// AT BOOT, as a step (#795): a chat whose store says it is paused says `paused`. Reads
/// only the last `pause`/`resume` row since the last clear, straight from the store —
/// the head is not loaded, so the boot stays lazy for the conversation. The next step
/// sets nothing of it: a pause or a resume that comes while the boot runs is newer than the
/// store's row it read. Paused, the flag is set here, before the status goes out.
pub(crate) async fn announce_at_boot<R, F, Fut>(
    agent_id: &AgentId,
    kernel: &Arc<Kernel>,
    rec: R,
    next: F,
) where
    R: Send + 'static,
    F: FnOnce(R, MemResult<bool>) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let ask = json!({
        "type": "read",
        "from_last_kind": "clear",
        "kinds": [PAUSE, RESUME],
        "order": "desc",
        "limit": 1,
    });
    let (me, k) = (agent_id.clone(), Arc::clone(kernel));
    crate::steps::rows(agent_id, kernel, ask, rec, move |rec, last| async move {
        let last = match last {
            Ok(l) => l,
            Err(e) => return next(rec, Err(e)).await,
        };
        let paused = last
            .first()
            .and_then(|r| r.get("kind"))
            .and_then(Value::as_str)
            == Some(PAUSE);
        if paused {
            // the flag is set before the status is said: a follower that starts after
            // the `paused` status went out reads it with [`held`] (#709)
            crate::life::set_paused(&k, &me, true);
            announce(&me, &k, "paused").await;
        }
        next(rec, Ok(paused)).await;
    })
    .await;
}

/// `pause` — stop the in-flight generation and hold incoming messages. Already
/// paused: a no-op with the same reply. The head read, the stop's rows and the pause
/// row are steps (#795); `settle` answers the call.
pub(crate) async fn pause(
    agent_id: &AgentId,
    reason: Option<String>,
    kernel: &Arc<Kernel>,
    settle: crate::steps::Settle,
) {
    let (me, k) = (agent_id.clone(), Arc::clone(kernel));
    let who = crate::verbs::stopper();
    view(
        agent_id,
        kernel,
        (reason, settle),
        move |(reason, settle), v| async move {
            let v = match v {
                Ok(v) => v,
                Err(e) => return settle.with(Err::<Value, _>(e)),
            };
            if v.paused {
                return settle.with(Ok::<_, BundleError>(
                    json!({"paused": true, "held": crate::life::unread_count(&k, &me)}),
                ));
            }
            // PAUSED BEFORE THE PASS ENDS: a message that arrives while the rows below are
            // written starts no other pass
            crate::life::set_paused(&k, &me, true);
            // The stop writes the `[stopped by …]` marker and closes the open parts.
            let (me2, k2) = (me.clone(), Arc::clone(&k));
            crate::verbs::stop_by(
                &me,
                None,
                who,
                crate::life::supersede,
                &k,
                (reason, settle),
                move |(reason, settle), _| async move {
                    let row = json!({
                        "kind": PAUSE,
                        "paused_since": now_secs(),
                        "reason": reason,
                    });
                    let (me3, k3) = (me2.clone(), Arc::clone(&k2));
                    crate::steps::append(&me2, &k2, &[row], settle, move |settle, r| async move {
                        if let Err(e) = r {
                            return settle.with(Err::<Value, _>(e));
                        }
                        announce(&me3, &k3, "paused").await;
                        settle.with(Ok::<_, BundleError>(
                            json!({"paused": true, "held": crate::life::unread_count(&k3, &me3)}),
                        ));
                    })
                    .await;
                },
            )
            .await;
        },
    )
    .await;
}

/// `resume` — write one resumed row (with the note), then ONE pass reads every message
/// held (#795): nothing is re-sent. Not paused: a no-op. The head read and the row are
/// steps; `settle` answers the call.
pub(crate) async fn resume(
    agent_id: &AgentId,
    note: Option<String>,
    kernel: &Arc<Kernel>,
    settle: crate::steps::Settle,
) {
    let (me, k) = (agent_id.clone(), Arc::clone(kernel));
    view(
        agent_id,
        kernel,
        (note, settle),
        move |(note, settle), v| async move {
            let v = match v {
                Ok(v) => v,
                Err(e) => return settle.with(Err::<Value, _>(e)),
            };
            // the flag is what holds the messages: a clear or a refused write leaves no row
            if !v.paused && !held(&k, &me) {
                return settle.with(Ok::<_, BundleError>(
                    json!({"resumed": false, "released": 0}),
                ));
            }
            let since = v.since.unwrap_or_else(now_secs);
            let secs = (now_secs() - since).max(0.0);
            let mut content =
                crate::REFUSALS.render("pause.resumed", &[("secs", &format!("{secs:.0}"))]);
            if let Some(note) = note {
                content.push_str(&format!(" {note}"));
            }
            let row = json!({"kind": RESUME, "role": "user", "content": content});
            let (me2, k2) = (me.clone(), Arc::clone(&k));
            crate::steps::append(&me, &k, &[row], settle, move |settle, r| async move {
                if let Err(e) = r {
                    return settle.with(Err::<Value, _>(e));
                }
                crate::life::set_paused(&k2, &me2, false);
                // the count is of messages; a notice alone (a restart notice, #1153) is read
                // by a pass too, so anything unread wakes one
                let released = crate::life::unread_count(&k2, &me2);
                if !crate::life::has_unread(&k2, &me2) {
                    announce(&me2, &k2, "idle").await;
                } else {
                    crate::life::wake(&k2, &me2);
                }
                settle.with(Ok::<_, BundleError>(
                    json!({"resumed": true, "released": released}),
                ));
            })
            .await;
        },
    )
    .await;
}
