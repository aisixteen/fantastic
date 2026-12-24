//! THE LINE SUMMARY (#709): one short line in which the model says what it is doing
//! now, offered only when the chat's record sets [`FIELD`].
//!
//! The model writes a `line_summary` call with its line in `text` in its answer, in
//! our call form. The chat handles it itself: no agent is called and nothing is
//! stored but the answer row the call is written in, so the line stays in the history
//! like any call. The latest line is the chat's current line, kept as its state
//! ([`crate::state::BackendState::line_summary`]), read back from the history at boot,
//! returned by `reflect` as `line_summary {text, ts}`, and published as
//! [`EVENT`] `{text, ts}` on the chat's own inbox whenever a new one is written.
//!
//! ONE CONCEPT WITH THE FOLD TITLE: a stretch's latest line becomes its fold's title
//! when that stretch folds, and the summariser then writes only the body
//! ([`crate::strategies::fold::summarize`]); a stretch with no line keeps the
//! summariser's title. The line is cleaned the way a fold title is
//! ([`crate::folds::clean_title`]), so the view, `reflect` and the fold show the same
//! line.

use std::sync::Arc;

use fantastic_kernel::{AgentId, Kernel};
use serde_json::{json, Map, Value};

use crate::memory::MemResult;
use crate::state::state_for;
use crate::tool_parse::{calls_of, tools, ToolCall};

/// The record option that offers the call (off by default).
pub const FIELD: &str = "line_summaries";
/// The call's name in the grammar.
pub const CALL: &str = "line_summary";
/// The event a new line publishes on the chat's own inbox.
pub const EVENT: &str = "line_summary_changed";

/// How many rows a boot reads per page while it looks for the last line.
const PAGE: u64 = 64;

/// Whether this record offers the call.
#[must_use]
pub fn offered(meta: &Map<String, Value>) -> bool {
    meta.get(FIELD).and_then(Value::as_bool) == Some(true)
}

/// The line as it is kept and shown: trimmed, one line, capped like a fold title.
/// `None` when nothing is left.
#[must_use]
pub fn clean(raw: &str) -> Option<String> {
    let squashed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    (!squashed.is_empty()).then(|| crate::folds::clean_title(&squashed))
}

/// The line a parsed `line_summary` call carries, cleaned.
fn line_of(call: &ToolCall) -> Option<String> {
    call.arguments
        .get("text")
        .and_then(Value::as_str)
        .and_then(clean)
}

/// The last line an answer's text writes, if any.
#[must_use]
pub fn last_in(text: &str) -> Option<String> {
    calls_of(crate::grammar::Grammar::shipped(), text)
        .iter()
        .filter(|c| c.name == CALL)
        .filter_map(line_of)
        .next_back()
}

/// The latest line among the assistant rows the stretch `rows[idxs]` covers — the
/// title of the stretch when it folds. A member fold stands for the rows its `refs`
/// name, read the same way, down to the answers (#709): a fold made only of folds is
/// titled by the newest line its folds cover. A ref not in `rows` (pruned by
/// `context_forget`) adds no line. `None` when the record does not offer the call, or
/// no answer the stretch covers writes a line.
#[must_use]
pub fn of_span<R: crate::row::AsRow>(
    agent_id: &AgentId,
    kernel: &Kernel,
    rows: &[R],
    idxs: &[usize],
) -> Option<String> {
    if !offered(&crate::helpers::agent_meta(agent_id, kernel)) {
        return None;
    }
    covered_leaves(rows, idxs)
        .into_iter()
        .map(|i| rows[i].stored())
        .filter(|r| crate::folds::row_role(r) == "assistant")
        .filter_map(|r| last_in(crate::folds::row_content(r)))
        .next_back()
}

/// The non-fold rows `rows[idxs]` covers, as indices into `rows`, in order: a fold
/// member is replaced by the rows its `refs` name, recursively. A ref not in `rows` is
/// skipped; a row reached twice is read once.
fn covered_leaves<R: crate::row::AsRow>(rows: &[R], idxs: &[usize]) -> Vec<usize> {
    let by_id: std::collections::HashMap<i64, usize> = crate::row::values(rows)
        .enumerate()
        .filter_map(|(i, r)| crate::folds::row_id(r).map(|id| (id, i)))
        .collect();
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    let mut stack: Vec<usize> = idxs.iter().rev().copied().collect();
    while let Some(i) = stack.pop() {
        if !seen.insert(i) {
            continue;
        }
        let row = rows[i].stored();
        if crate::folds::is_fold(row) {
            let refs = crate::folds::refs_of(row);
            stack.extend(refs.iter().rev().filter_map(|id| by_id.get(id).copied()));
        } else {
            out.push(i);
        }
    }
    out
}

/// The chat's current line, `{text, ts}`, or null when it has none.
#[must_use]
pub fn current(kernel: &Kernel, agent_id: &AgentId) -> Value {
    state_for(kernel, agent_id)
        .line_summary
        .lock()
        .expect("line_summary poisoned")
        .as_ref()
        .map_or(Value::Null, |(text, ts)| json!({"text": text, "ts": ts}))
}

/// The chat's current line `(text, ts)` as its state holds it, never creating the
/// state: `None` for an agent with no state on this kernel yet, or with no line. A
/// follower that starts after the chat restored its line reads it here (#709).
#[must_use]
pub fn held(kernel: &Kernel, agent_id: &AgentId) -> Option<(String, f64)> {
    crate::state::existing(kernel, agent_id)?
        .line_summary
        .lock()
        .expect("line_summary poisoned")
        .clone()
}

/// `reflect` with the chat's `line_summary` property, when its record offers the call.
#[must_use]
pub fn with_line(agent_id: &AgentId, kernel: &Kernel, mut reflected: Value) -> Value {
    if offered(&crate::helpers::agent_meta(agent_id, kernel)) {
        if let Value::Object(m) = &mut reflected {
            m.insert(CALL.to_string(), current(kernel, agent_id));
        }
    }
    reflected
}

/// Keep `text` as the chat's current line and publish it on the chat's own inbox.
async fn set(agent_id: &AgentId, kernel: &Arc<Kernel>, text: String, ts: f64) {
    *state_for(kernel, agent_id)
        .line_summary
        .lock()
        .expect("line_summary poisoned") = Some((text.clone(), ts));
    kernel
        .emit(
            agent_id,
            json!({"type": EVENT, "source": agent_id.as_str(), "text": text, "ts": ts}),
        )
        .await;
}

/// The model's `line_summary` call, from its answer (read only where the record offers
/// it): kept and published. `Some` is what the model is told instead: the call holds no
/// line.
pub async fn take(kernel: &Arc<Kernel>, agent_id: &AgentId, call: &ToolCall) -> Option<String> {
    if let Err(refused) = tools::read::<tools::LineSummary>(&call.arguments) {
        return Some(crate::tool_parse::render_reply(&refused));
    }
    let Some(text) = line_of(call) else {
        return Some(crate::REFUSALS.text("line_summary.takes_text").to_string());
    };
    set(agent_id, kernel, text, crate::helpers::now_secs()).await;
    None
}

/// AT BOOT, as steps (#795): the chat's current line is the last `line_summary` its
/// history holds, with that row's time; published like a new one so a follower that
/// missed the restart has it. Read newest first, a page at a time, from the store —
/// the head is not loaded, so the boot stays lazy for the conversation. A record that
/// does not offer the call keeps no line. The next step gets the store's refusal of
/// a read, if any.
pub(crate) async fn restore<R, F, Fut>(agent_id: &AgentId, kernel: &Arc<Kernel>, rec: R, next: F)
where
    R: Send + 'static,
    F: FnOnce(R, MemResult<()>) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    *state_for(kernel, agent_id)
        .line_summary
        .lock()
        .expect("line_summary poisoned") = None;
    if !offered(&crate::helpers::agent_meta(agent_id, kernel)) {
        return next(rec, Ok(())).await;
    }
    let done: Done<R> = Box::new(move |rec, r| -> Boxed { Box::pin(next(rec, r)) });
    page(agent_id.clone(), Arc::clone(kernel), None, rec, done).await;
}

type Boxed = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>;
type Done<R> = Box<dyn FnOnce(R, MemResult<()>) -> Boxed + Send>;

/// One page of the restore (the rows before `before`, newest first), then the next.
fn page<R: Send + 'static>(
    agent_id: AgentId,
    kernel: Arc<Kernel>,
    before: Option<i64>,
    rec: R,
    done: Done<R>,
) -> Boxed {
    Box::pin(async move {
        let mut ask = json!({
            "type": "read",
            "match": {"role": "assistant"},
            "order": "desc",
            "limit": PAGE,
        });
        if let Some(b) = before {
            ask["before"] = json!(b);
        }
        let (me, k) = (agent_id.clone(), Arc::clone(&kernel));
        crate::steps::rows(&agent_id, &kernel, ask, rec, move |rec, rows| async move {
            let rows = match rows {
                Ok(r) => r,
                Err(e) => return done(rec, Err(e)).await,
            };
            for r in &rows {
                if let Some(text) = last_in(crate::folds::row_content(r)) {
                    // every stored row carries its `ts` (the store stamps it)
                    let Some(ts) = r
                        .get("attributes")
                        .and_then(|a| a.get("ts"))
                        .and_then(Value::as_f64)
                    else {
                        let e = crate::memory::MemoryStoreError(crate::REFUSALS.render(
                            "line_summary.no_ts",
                            &[("row", &format!("{:?}", crate::folds::row_id(r)))],
                        ));
                        return done(rec, Err(e)).await;
                    };
                    set(&me, &k, text, ts).await;
                    return done(rec, Ok(())).await;
                }
            }
            match rows.last().and_then(crate::folds::row_id) {
                Some(oldest) if rows.len() as u64 == PAGE => {
                    page(me, k, Some(oldest), rec, done).await
                }
                _ => done(rec, Ok(())).await,
            }
        })
        .await;
    })
}
