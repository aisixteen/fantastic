//! A `send` WITH `force` (#1103): the reply in flight is cut by the message that arrives.
//!
//! The context was `[…, user, ai (generating)]` and the message is stored behind `user`, so it
//! becomes `[…, user, user2, ai (cut)]`: what the reply had written is stored as a CLOSED
//! assistant row that says it was cut off ([`crate::stream_parts::cut_marker`]), and a FOLD
//! ([`crate::folds`], the one `context_fold` writes) stands for that row in the view, with the
//! call that reads it whole. The fold and its view row are appended at the end, once, so the
//! prefix up to `user2` is never rewritten and later requests carry the same bytes. The new
//! pass then starts as for any message that arrived while a pass worked.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use fantastic_kernel::{AgentId, Kernel, TaskId};
use serde_json::{json, Value};

use crate::events::emit_status;
use crate::folds::row_id;
use crate::state::{state_for, Arrival};

/// What runs after the cut, type-erased: the cut sits inside the send path it calls back into,
/// so a generic continuation would nest the send's future type into itself.
pub(crate) type Next = Box<dyn FnOnce() -> Pin<Box<dyn Future<Output = ()> + Send>> + Send>;

/// `arrival`, the forced message, is unread, and the pass in flight is cut, when one runs with
/// a request out; then `next`: the open parts abort, the cut reply is kept (and folded in the
/// view), the pass's request is cancelled. The messages not read yet stay on the unread list,
/// and no pass starts before the cut is over.
pub(crate) fn cut(
    kernel: &Arc<Kernel>,
    agent_id: &AgentId,
    arrival: Arrival,
    next: Next,
) -> Pin<Box<dyn Future<Output = ()> + Send>> {
    let (kernel, agent_id) = (Arc::clone(kernel), agent_id.clone());
    Box::pin(async move { cut_now(&kernel, &agent_id, arrival, next).await })
}

async fn cut_now(kernel: &Arc<Kernel>, agent_id: &AgentId, arrival: Arrival, next: Next) {
    // nothing to cut: no pass runs, or its answer is finished and being stored, so the
    // message is read by the next pass
    let Some((entry, epoch)) = crate::life::force(kernel, agent_id, arrival) else {
        return next().await;
    };
    let (k, me) = (Arc::clone(kernel), agent_id.clone());
    let next: Next = Box::new(move || {
        crate::life::end(&k, &me, epoch);
        next()
    });
    // the request in flight: an in-process provider's read drops its stream on the abort;
    // the kernel's cancel reaches the provider's `complete`
    entry.abort.notify_one();
    if let Some(pid) = entry.task_id.as_deref().and_then(|t| t.parse::<i64>().ok()) {
        let reached = kernel.cancel_task(&TaskId(pid)).await;
        if reached["cancelled"] != json!(true) {
            fantastic_kernel::elog!(
                "  [force] {} kernel cancel did not reach task {pid}: {reached}",
                agent_id.0
            );
        }
    }
    // HELD TO THE END OF THE CUT: the doomed stream loop must not open a part after these aborts
    let mut parts_guard = None;
    if let Some(parts) = &entry.parts {
        let mut p = Arc::clone(parts).lock_owned().await;
        let evs = p.splitter.stop("stopped");
        p.publisher.push(evs, true).await;
        parts_guard = Some(p);
    }
    let mut detail = serde_json::Map::new();
    detail.insert("reason".to_string(), json!("cancelled"));
    detail.insert("send_id".to_string(), json!(entry.send_id));
    detail.insert("started_at".to_string(), json!(entry.started_at));
    let client_id = entry.client_id.clone();
    let mut rows = crate::state::attempt_rows(kernel, &entry.reask, entry.answers);
    let mut partial_id = None;
    // whatever it had written: a thought or a call alone is work cut off too
    if !entry.text_so_far.trim().is_empty() {
        let id = kernel.mint_id();
        // a whole answer stays in the view as it is
        partial_id = (!entry.whole).then_some(id);
        let mut row = json!({
            "role": "assistant",
            "content": if entry.whole {
                crate::model_format::read::answer_of(crate::dialect::by_id(crate::dialect::DEFAULT_ID), &entry.text_so_far)
            } else {
                crate::stream_parts::cut_marker(&entry.text_so_far, crate::model_format::texts::FORCE_WHY)
            },
            "id": id,
            "parent": entry.answers,
        });
        if let Some(m) = row.as_object_mut() {
            m.extend(crate::think::thinking_fields(
                crate::grammar::Grammar::shipped(),
                &entry.text_so_far,
            ));
        }
        rows.push(row);
    }
    let (me, k) = (agent_id.clone(), Arc::clone(kernel));
    crate::steps::append(
        agent_id,
        kernel,
        &rows,
        parts_guard,
        move |guard, r| async move {
            emit_status(&k, &state_for(&k, &me), &me, &client_id, "done", detail).await;
            drop(guard);
            if let (Ok(_), Some(pid)) = (r, partial_id) {
                return fold(&me, &k, pid, next).await;
            }
            next().await;
        },
    )
    .await;
}

/// The cut reply `partial_id` (the newest row of the view) folded: its fold row and the view
/// that lists it in the reply's place, one append; then `next`.
fn fold(
    agent_id: &AgentId,
    kernel: &Arc<Kernel>,
    partial_id: i64,
    next: Next,
) -> Pin<Box<dyn Future<Output = ()> + Send>> {
    let (me, k) = (agent_id.clone(), Arc::clone(kernel));
    let (a, kk) = (agent_id.clone(), Arc::clone(kernel));
    Box::pin(async move {
        crate::steps::history(&a, &kk, (), move |(), rows| async move {
            let Ok(rows) = rows else { return next().await };
            let (rows, view_doc) = crate::machine::history_of(rows, &me, &k);
            let listed = crate::machine::listed_entries(&rows, view_doc.as_ref());
            let view = crate::machine::render_history(&rows, listed.as_deref());
            let Some(at) = view
                .iter()
                .position(|r| row_id(&rows[r.idx]) == Some(partial_id))
            else {
                return next().await;
            };
            let span = [view[at].idx];
            let Ok(anchor) = crate::folds::member_anchor(&rows, &span) else {
                return next().await;
            };
            let body = crate::model_format::fill(
                crate::model_format::texts::FORCE_FOLD_BODY,
                &[("self", me.as_str()), ("id", &partial_id.to_string())],
            );
            let fold = crate::strategies::fold::fold_row(
                &rows,
                &span,
                anchor,
                crate::model_format::texts::FORCE_FOLD_TITLE,
                &body,
                false,
            );
            let fid = row_id(&fold).unwrap_or_default();
            let mut ids: Vec<Value> = view
                .iter()
                .enumerate()
                .filter(|(p, _)| *p != at)
                .map(|(_, r)| crate::retrieval::kept_entry(&rows[r.idx], &r.msg, &r.res))
                .collect();
            ids.push(json!({"id": fid, "res": "fold"}));
            let window = state_for(&k, &me)
                .machine
                .lock()
                .expect("machine poisoned")
                .as_ref()
                .map_or(crate::constants::DEFAULT_CONTEXT_WINDOW, |m| {
                    m.cfg.model_window
                });
            let budget = crate::context::budget(&crate::helpers::agent_meta(&me, &k), window);
            crate::steps::save_view(
                &me,
                &k,
                std::slice::from_ref(&fold),
                &ids,
                budget,
                "force",
                (),
                move |(), r| async move {
                    if let Err(e) = r {
                        fantastic_kernel::elog!(
                            "  [force] the fold of the cut reply was not stored: {}",
                            e.0
                        );
                    }
                    next().await;
                },
            )
            .await;
        })
        .await
    })
}
