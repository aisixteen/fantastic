//! The verbs of an AI chat, answered from their typed calls
//! ([`crate::declared::chat::Call`]). The chat bundle builds its provider from the
//! record and hands it to [`handle`]; the provider is the seam, constructed per call.

use crate::agent_loop::BackendConfig;
use crate::constants::MAX_CALL_DEPTH;
use crate::context::{budget as agent_budget, output_reserve, resolve_context_window};
use crate::declared::{History, Inquiry, Recall, Rows, Status, Unwatch, Watch};
use crate::events::emit_status;
use crate::helpers::{agent_meta, safe_client};
use crate::memory::MemResult;
use crate::model_format::pass::Pass;
use crate::projection::round3;
use crate::provider::Provider;
use crate::row::{AsRow, Row};
use crate::state::{state_for, status_snapshot, CurrentEntry};
use fantastic_bundle::{py_json_dumps, quote_str};
use fantastic_kernel::bundle::BundleError;
use fantastic_kernel::call_guard::{check_call_stack, CallStackRefusal};
use fantastic_kernel::refusal::{
    refusal, refusal_hint, with, BAD_ARG, MISSING_ARG, NOT_FOUND, NO_CONSUMER, UNAUTHORIZED,
};
use fantastic_kernel::{AgentId, Kernel, TaskId};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::Arc;

/// The reflect body EVERY ai_core backend answers with — `_make_reflect`, key for key and in its order: `id, sentence, model,
/// endpoint, context_window, context_strategy, memory_store_id, generating`. A
/// backend adds only its own `reflect_extra` keys, which land after `generating`
/// exactly as `out.update(extra)` does. No verb docs.
///
/// `model`/`endpoint` are the RECORD's values, raw (absent ⇒ `null`: nothing is
/// guessed); `context_strategy` takes its default only when ABSENT — a `null`
/// on the record reflects back as `null`. `context_window` resolves against
/// `model_window`, the backend's own window ([`BackendConfig::model_window`]).
#[must_use]
pub fn reflect_base(
    agent_id: &AgentId,
    kernel: &Kernel,
    sentence: &str,
    model_window: i64,
) -> Map<String, Value> {
    let meta = crate::helpers::record_meta(agent_id, kernel);
    let mut out = Map::new();
    out.insert("id".to_string(), json!(agent_id.as_str()));
    out.insert("sentence".to_string(), json!(sentence));
    // What the RECORD names — nothing guessed, so an unset field reads null.
    out.insert(
        "model".to_string(),
        meta.get("model").cloned().unwrap_or(Value::Null),
    );
    out.insert(
        "endpoint".to_string(),
        meta.get("endpoint").cloned().unwrap_or(Value::Null),
    );
    out.insert(
        "context_window".to_string(),
        json!(resolve_context_window(&meta, model_window)),
    );
    out.insert(
        "context_strategy".to_string(),
        meta.get("context_strategy")
            .cloned()
            .unwrap_or_else(|| json!(crate::strategies::DEFAULT_STRATEGY)),
    );
    out.insert(
        "memory_store_id".to_string(),
        meta.get("memory_store_id").cloned().unwrap_or(Value::Null),
    );
    // WHERE its key is read — `{store, ref}`, a pointer, never the secret. An agent
    // copying this one's record needs it.
    out.insert(
        "credentials".to_string(),
        meta.get("credentials").cloned().unwrap_or(Value::Null),
    );
    // A pass in flight ⇔ generating.
    out.insert(
        "generating".to_string(),
        json!(crate::state::is_generating(kernel, agent_id)),
    );
    if let Some(why) = crate::prompt_file::error_of(kernel, agent_id) {
        out.insert("system_prompt_file_error".to_string(), json!(why));
    }
    out
}

/// A reply that answers a call of a chain that is over — a previous incarnation's,
/// or one a stop / clear / lost wake ended — is kept as a `late` row in this
/// agent's own store and wakes nothing. A STEP: `next` gets the store's word.
pub(crate) async fn save_late<R, F, Fut>(
    agent_id: &AgentId,
    kernel: &Arc<Kernel>,
    raw: &str,
    rec: R,
    next: F,
) where
    R: Send + 'static,
    F: FnOnce(R, MemResult<()>) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let row = json!({
        "role": "user",
        "parent": Value::Null,
        "kind": "late",
        "content": crate::REFUSALS.render("verbs.late_reply", &[("raw", &raw.to_string())]),
    });
    crate::steps::append(agent_id, kernel, &[row], rec, move |rec, r| {
        next(rec, r.map(|_| ()))
    })
    .await;
}

/// A HANDLER'S DEFERRED SETTLE: the execution `d` settles with `result` — an `Err` is
/// the raise a handler's error makes (`failed`, `{error, raised}`), a store's refusal
/// that of its `MemoryStoreError`. `None`: the handler ran as the kernel's bookkeeping
/// (a delivered settle: the kernel runs the `reply` verb directly), which answers no
/// call — nothing settles, and an `Err` is said.
pub(crate) fn settle_with<E: Into<BundleError>>(
    kernel: &Kernel,
    d: Option<fantastic_kernel::Deferred>,
    result: Result<Value, E>,
) {
    let Some(d) = d else {
        if let Err(e) = result {
            fantastic_kernel::elog!(
                "  [ai] a message the kernel handed over was not taken: {}",
                e.into()
            );
        }
        return;
    };
    let pid = d.pid();
    let out = match result {
        Ok(v) => fantastic_kernel::Outcome::new(Some(pid), fantastic_kernel::Status::Completed, v),
        Err(e) => fantastic_kernel::Outcome::new(
            Some(pid),
            fantastic_kernel::Status::Failed,
            json!({"error": e.into().to_string(), "raised": true}),
        ),
    };
    kernel.settle_deferred(pid, out);
}

/// `status` verb.
pub fn status(kernel: &Kernel, agent_id: &AgentId, args: &Status) -> Value {
    status_snapshot(kernel, agent_id, args.client_id.as_deref())
}

/// The `on_delete` bundle hook, SHARED by every backend (each one's hook calls
/// it, like [`on_cancel`]; vllm drops its own table too). Drops every row this
/// crate keeps for the deleted id, so an id re-created later starts clean and
/// nothing leaks: the FIFO lock and queue, the in-flight entry,
/// the projection and its marks, the fold and recall counters, the calibration
/// (the state slot), the jobs and open inquiries, the strip set, and
/// this kernel's head, bodies, grants and watchers, and its rows in the memory
/// store (`keep_memory:true` on the delete keeps those).
///
/// NOT the incarnation: it stays monotonic across a re-create, so a reply to a
/// call the deleted agent made never becomes a live pass of the new one.
pub async fn on_delete(agent_id: &AgentId, kernel: &Arc<Kernel>) {
    // Its persisted rows go with it (unless `delete_agent keep_memory:true`).
    crate::memory::purge(agent_id, kernel).await;
    crate::state::drop_state(kernel, agent_id);
    crate::route::forget(kernel, agent_id).await;
    crate::strategies::strip::forget(kernel, agent_id.as_str());
    crate::memory::forget(agent_id, kernel);
    crate::prompt_file::drop_file(agent_id, kernel).await;
    crate::remote_provider::forget_watch(agent_id, kernel).await;
}

/// The `on_cancel` bundle hook, shared by every backend: the kernel is killing
/// `task_id`, one of this agent's own tasks. Nothing of a pass needs closing here: a
/// pass is no task, and a cancel of its request (the provider's `complete`, or the task
/// that reads an in-process provider) settles that request as cancelled, which ends
/// the pass as stopped ([`crate::agent_loop`]).
pub async fn on_cancel(
    _agent_id: &AgentId,
    _task_id: &str,
    _kernel: &Arc<Kernel>,
) -> Result<(), BundleError> {
    Ok(())
}

/// Close out a pass that was STOPPED — by a cancel of its request or by `stop` — from
/// its in-flight entry, which the caller has taken. The open parts abort, the pass
/// leaves what it had visibly said and a `[stopped by …]` marker row after the messages
/// it read (stored when they arrived; the append is a step, #795), and `status` goes to
/// `done` with `reason='cancelled'`; then `next` gets how the rows' write went.
pub(crate) async fn close_stopped<R, F, Fut>(
    agent_id: &AgentId,
    entry: CurrentEntry,
    kernel: &Arc<Kernel>,
    rec: R,
    next: F,
) where
    R: Send + 'static,
    F: FnOnce(R, Result<(), BundleError>) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    // HELD TO THE END OF THE CLOSE: the doomed stream loop runs on another worker
    // until the kernel drops it, and must not open a part after these aborts.
    let mut parts_guard = None;
    if let Some(parts) = &entry.parts {
        let mut p = Arc::clone(parts).lock_owned().await;
        let evs = p.splitter.stop("stopped");
        p.publisher.push(evs, true).await;
        parts_guard = Some(p);
    }
    // THE ANSWER IS WRITTEN ALREADY: that row stays the pass's one answer, the notice says
    // which of its calls did not go out
    let written = entry.answer;
    let who = entry
        .stopped_by
        .clone()
        .filter(|w| !w.is_empty())
        .unwrap_or_else(|| "cancel".to_string());
    let (shown, notice) = crate::stream_parts::stop_rows(&entry.text_so_far, &who);
    let mut rows = crate::state::attempt_rows(kernel, &entry.reask, entry.answers);
    let mut prev = written.unwrap_or(entry.answers);
    if let Some(text) = shown.filter(|_| written.is_none()) {
        let answer_id = kernel.mint_id();
        let mut row = json!({
            "role": "assistant",
            "content": text,
            "id": answer_id,
            "parent": prev,
        });
        if let Some(m) = row.as_object_mut() {
            m.extend(crate::think::thinking_fields(
                crate::grammar::Grammar::shipped(),
                &entry.text_so_far,
            ));
        }
        rows.push(row);
        prev = answer_id;
    }
    rows.push(json!({
        "role": "user",
        "kind": "stopped",
        "content": notice,
        "id": kernel.mint_id(),
        "parent": prev,
    }));
    let client_id = entry.client_id;
    let mut detail = Map::new();
    detail.insert("reason".to_string(), json!("cancelled"));
    detail.insert("send_id".to_string(), json!(entry.send_id));
    // THE ENTRY IS ALREADY TAKEN, so `emit_status`'s auto-fill has nothing left
    // to read: the cancel detail passes `started_at` explicitly from the entry it took.
    detail.insert("started_at".to_string(), json!(entry.started_at));
    let (me, k) = (agent_id.clone(), Arc::clone(kernel));
    crate::steps::append(
        agent_id,
        kernel,
        &rows,
        (rec, parts_guard),
        move |(rec, guard), r| async move {
            if let Err(e) = r {
                drop(guard);
                // `str(e)` — the message alone, as the kernel's log line prints it.
                return next(rec, Err(BundleError::from(e.0))).await;
            }
            emit_status(&k, &state_for(&k, &me), &me, &client_id, "done", detail).await;
            drop(guard);
            next(rec, Ok(())).await;
        },
    )
    .await;
}

/// `stop`. args: `stream_id:str?` (a part of the pass in flight).
/// STOP this agent's pass in flight — how a receiver of its streaming parts stops it:
/// the request is cancelled (its stream closes), open parts abort, the pass keeps a
/// `[stopped by <you>]` marker (a step). The messages not read yet stay unread (#1245): the
/// `stop` verb wakes the next pass over them, a `pause` holds them until its resume. `next` gets `{stopped:bool}`: `false` when nothing is
/// in flight or `stream_id` is not one of this pass's parts.
pub async fn stop<R, F, Fut>(
    agent_id: &AgentId,
    stream_id: Option<&str>,
    who: String,
    kernel: &Arc<Kernel>,
    rec: R,
    next: F,
) where
    R: Send + 'static,
    F: FnOnce(R, Value) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    stop_by(
        agent_id,
        stream_id,
        who,
        crate::life::abandon,
        kernel,
        rec,
        next,
    )
    .await;
}

/// The request in flight of an ended pass ends, a summary's before it included: an in-process
/// provider's read drops its stream on the abort; the kernel's cancel reaches the provider's
/// `complete` (#177). Not once its answer is being written: the request has ended, and the write is
/// a call made from its settle, which a cancel that still found the request would end too.
pub(crate) async fn end_request(entry: &CurrentEntry, kernel: &Arc<Kernel>) {
    if entry.answer.is_some() {
        return;
    }
    entry.abort.notify_one();
    if let Some(pid) = entry.task_id.as_deref().and_then(|t| t.parse::<i64>().ok()) {
        let reached = kernel.cancel_task(&TaskId(pid)).await;
        if reached["cancelled"] != json!(true) {
            // named, not dropped: the request had ended already, or was never a task
            fantastic_kernel::elog!("  [stop] kernel cancel did not reach task {pid}: {reached}");
        }
    }
}

/// [`stop`], the pass ended by `ends`: a `stop` counts as one ([`crate::life::abandon`]), a
/// pause does not ([`crate::life::supersede`]): what its calls bring is held for the resume.
pub(crate) async fn stop_by<R, F, Fut>(
    agent_id: &AgentId,
    stream_id: Option<&str>,
    who: String,
    ends: fn(&Kernel, &AgentId) -> Option<CurrentEntry>,
    kernel: &Arc<Kernel>,
    rec: R,
    next: F,
) where
    R: Send + 'static,
    F: FnOnce(R, Value) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let state = state_for(kernel, agent_id);
    let current = state
        .current_meta
        .lock()
        .expect("current poisoned")
        .as_ref()
        .map(|c| c.parts.clone());
    let Some(parts) = current else {
        return next(rec, json!({"stopped": false})).await;
    };
    if let Some(sid) = stream_id {
        let Some(parts) = parts else {
            return next(rec, json!({"stopped": false})).await;
        };
        let known = parts
            .lock()
            .await
            .splitter
            .parts
            .iter()
            .any(|p| sid == p.stream_id.as_str());
        if !known {
            return next(rec, json!({"stopped": false})).await;
        }
    }
    // THE PASS ENDS NOW: its request's settle acts on nothing from here
    let Some(mut entry) = ends(kernel, agent_id) else {
        return next(rec, json!({"stopped": false})).await;
    };
    // ITS MESSAGES ARE UNREAD AGAIN (a pause before its first request): nothing was said or
    // asked, so no row closes them
    let unread = state
        .life
        .lock()
        .expect("life poisoned")
        .unread
        .first()
        .map(|a| a.row_id);
    let unasked = unread.is_some() && unread == entry.tail.first().map(|a| a.row_id);
    end_request(&entry, kernel).await;
    if unasked {
        return next(rec, json!({"stopped": true})).await;
    }
    entry.stopped_by = Some(who);
    let (k, me) = (Arc::clone(kernel), agent_id.clone());
    close_stopped(agent_id, entry, kernel, rec, move |rec, r| async move {
        let reply = match r {
            Ok(()) => json!({"stopped": true}),
            // DELETED MEANWHILE (#1311): the pass is stopped and no transcript is left to write to
            Err(_) if !k.exists(me.as_str()) => json!({"stopped": true}),
            Err(e) => json!({"stopped": true, "error": e.to_string()}),
        };
        next(rec, reply).await;
    })
    .await;
}

/// Who stops a pass from the dispatch running here: its asker, else the operator.
pub(crate) fn stopper() -> String {
    fantastic_kernel::current_origin()
        .map(|a| a.0)
        .filter(|w| !w.is_empty())
        .unwrap_or_else(|| "operator".to_string())
}

/// TESTS: [`stop`] driven to its end.
#[cfg(test)]
pub(crate) async fn stopped(
    agent_id: &AgentId,
    stream_id: Option<&str>,
    kernel: &Arc<Kernel>,
) -> Value {
    let (tx, rx) = tokio::sync::oneshot::channel();
    stop(
        agent_id,
        stream_id,
        stopper(),
        kernel,
        tx,
        |tx, v| async move {
            let _ = tx.send(v);
        },
    )
    .await;
    rx.await.unwrap_or(Value::Null)
}

/// Whether the dispatch running here is the chat's OWN model asking (#652): the caller
/// is the chat itself. A person (no caller) or another agent is not.
fn asked_by_itself(agent_id: &AgentId) -> bool {
    fantastic_kernel::current_origin().is_some_and(|s| s == *agent_id)
}

/// `rows` — a VIEW of this agent's conversation exactly as the agent HOLDS it in
/// memory — its head, in the order it lived it; no transform for a person or another
/// agent, so what a UI draws is what the agent has. The chat's own model (#652) gets
/// each row with only its visible attributes. The boot does not load the head: before
/// the first pass the first `rows` reads it from the store, a step (#795).
/// Returns `{rows, next, total}`.
///
/// THE HEAD IS THIS KERNEL'S CACHE (`Mem::heads`), never a store mirror (a mirror
/// desyncs). `after` is a row id (an id not in the head pages nothing); `next` is the
/// page's last row id only when more rows follow; `total` is the whole head.
pub(crate) async fn rows(
    agent_id: &AgentId,
    args: Rows,
    kernel: &Arc<Kernel>,
    settle: crate::steps::Settle,
) {
    let own = asked_by_itself(agent_id);
    crate::steps::head(agent_id, kernel, settle, move |settle, r| async move {
        settle.with(r.map(|head| rows_page(&args, &head, own)));
    })
    .await;
}

/// The `rows` reply over `head`: the page's rows, copied; the others stay the head's.
fn rows_page(args: &Rows, head: &[Row], own: bool) -> Value {
    let total = head.len();
    let mut rows = head.iter().filter(|r| {
        args.after
            .is_none_or(|after| crate::folds::row_id(r).is_some_and(|i| i > after))
    });
    let limit = args.limit.and_then(|l| usize::try_from(l).ok());
    let mut page: Vec<Value> = rows
        .by_ref()
        .take(limit.unwrap_or(usize::MAX))
        .map(|r| Value::clone(r))
        .collect();
    let more = rows.next().is_some();
    if own {
        page.iter_mut().for_each(crate::row_attrs::keep_visible);
    }
    let next = if more {
        page.last()
            .and_then(|r| r.get("id").cloned())
            .unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    json!({"rows": page, "next": next, "total": total})
}

/// The head of a text: its first 120 code points, newlines flattened.
pub(crate) fn head_of(text: &str) -> String {
    text.chars()
        .take(120)
        .collect::<String>()
        .replace('\n', " ")
}

/// One row at DIGEST resolution: `{id, parent, kind, role,
/// head, bytes}` (+ the row's `attributes`, whole), the head capped at 120 code points
/// with newlines flattened. `own`: the dialect of the chat whose own model asks; the head is
/// then cut from the row as that model reads it (a cut head can be written in no form).
fn digest(r: &Value, own: Option<&crate::dialect::Dialect>) -> Value {
    // `str(r.get("content", ""))`: an ABSENT content is the empty string, a
    // null one is `None` (4 bytes), a dict one is its repr.
    let content = r.get("content").cloned().unwrap_or_else(|| json!(""));
    let text = crate::helpers::shown(&content);
    let read = own.and_then(|d| crate::model_format::stored::row_text(d, r)?.ok());
    let mut d = json!({
        "id": r.get("id"),
        "parent": r.get("parent"),
        // `kind` falls back to `role` when the row has none.
        "kind": match r.get("kind") {
            Some(k) if !k.is_null() => k.clone(),
            _ => r.get("role").cloned().unwrap_or(Value::Null),
        },
        "role": r.get("role"),
        "head": head_of(read.as_ref().unwrap_or(&text)),
        "bytes": text.chars().count(),
    });
    // what the row knows about itself, whole and for the caller only
    // (the chat's own model gets only the visible set, #652)
    if let Some(a) = r.get("attributes") {
        d["attributes"] = if own.is_some() {
            crate::row_attrs::visible_of(a)
        } else {
            a.clone()
        };
    }
    // a row that kept its generation's thinking says so (`has_thinking`)
    if r.get("thinking")
        .and_then(Value::as_str)
        .is_some_and(|t| !t.is_empty())
    {
        d["has_thinking"] = json!(true);
    }
    d
}

/// `history` verb — the conversation at DIGEST resolution, or, with `fold`, that
/// fold's title + summary and its members (one level down; a member that is
/// itself a fold opens the same way).
///
/// ONE SHAPE: `{rows, next, total, fold?}`. Bodies are behind `recall` / `grep`,
/// never here.
pub(crate) async fn history(
    agent_id: &AgentId,
    args: History,
    kernel: &Arc<Kernel>,
    model_window: i64,
    settle: crate::steps::Settle,
) {
    let (me, k) = (agent_id.clone(), Arc::clone(kernel));
    let own = asked_by_itself(agent_id);
    // ONE READ, a step (#795): the whole conversation for a fold, else the head
    if args.fold.is_some() {
        crate::steps::whole(
            agent_id,
            kernel,
            (args, settle),
            move |(args, settle), r| async move {
                settle.with(
                    r.map(|all| history_page(&me, &args, &k, model_window, all, Vec::new(), own)),
                );
            },
        )
        .await;
    } else {
        crate::steps::refreshed(
            agent_id,
            kernel,
            (args, settle),
            move |(args, settle), r| async move {
                settle.with(r.map(|head| {
                    let cards: Vec<Row> = head
                        .iter()
                        .filter(|r| crate::embed::is_card_row(r))
                        .cloned()
                        .collect();
                    history_page(
                        &me,
                        &args,
                        &k,
                        model_window,
                        crate::memory::chat_rows(head, me.as_str()),
                        cards,
                        own,
                    )
                }));
            },
        )
        .await;
    }
}

/// The `history` reply over what its read gave: `rows`, the whole conversation for a
/// fold, else the head's rows; `cards`, the head's card rows.
fn history_page(
    agent_id: &AgentId,
    args: &History,
    kernel: &Kernel,
    model_window: i64,
    rows: Vec<Row>,
    cards: Vec<Row>,
    own: bool,
) -> Value {
    let mut head: Option<Value> = None;
    let rows: Vec<Row> = match args.fold {
        Some(fold_id) => {
            let everything = rows;
            let by_id: HashMap<i64, &Row> = everything
                .iter()
                .filter_map(|r| r.get("id").and_then(Value::as_i64).map(|i| (i, r)))
                .collect();
            let f = by_id.get(&fold_id).filter(|f| {
                matches!(
                    f.get("kind").and_then(Value::as_str),
                    Some("fold" | "clear")
                )
            });
            let Some(f) = f else {
                let mut r = refusal(
                    NOT_FOUND,
                    crate::REFUSALS
                        .render("verbs.not_a_fold", &[("fold_id", &fold_id.to_string())]),
                );
                with(&mut r, "arg", json!("fold"));
                return r;
            };
            let refs: Vec<i64> = f
                .get("refs")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_i64).collect())
                .unwrap_or_default();
            head = Some(json!({
                "id": fold_id,
                "kind": f.get("kind"),
                "title": f.get("title"),
                "summary": f.get("body").filter(|b| !b.is_null()).cloned().unwrap_or(json!("")),
                "members": refs.len(),
            }));
            let mut members: Vec<Row> = refs
                .iter()
                .filter_map(|m| by_id.get(m).map(|r| (*r).clone()))
                .collect();
            members.sort_by_key(|r| r.get("id").and_then(Value::as_i64).unwrap_or(0));
            members
        }
        None => rows,
    };
    let dialect = crate::model_format::dialect_of(agent_id, kernel);
    let own = own.then_some(dialect);
    let has_id = |r: &Row| crate::folds::row_id(r).is_some();
    let mut total = rows.len();
    let mut rows: Vec<Row> = rows.into_iter().filter(has_id).collect();
    // CHAT CARDS (#339): embed / unembed rows have no role, so `load_history` drops
    // them; the page redraws them from here, in their place among the rows.
    if args.fold.is_none() {
        let before = rows.len();
        rows.extend(cards.into_iter().filter(has_id));
        if rows.len() > before {
            total += rows.len() - before;
            rows = crate::memory::sent_order(rows);
        }
    }
    if args.after.is_some() && args.before.is_some() {
        let mut r = refusal(
            BAD_ARG,
            crate::model_format::texts::HISTORY_ONE_WAY.to_string(),
        );
        with(&mut r, "arg", json!("before"));
        return r;
    }
    // THE CURSORS (#1277). The rows stand as they were sent, and a message that came while a
    // reply was written stands behind it: along them the ids go back at times.
    // `before` goes back along the conversation: the rows that stand before the one it names,
    // or, where no row has that id, up to the last older one. `after` asks for what is NEWER,
    // by id: a page takes the next ids, and its rows stand as sent. An id past every row
    // pages nothing forward, rather than starting over.
    let id = |r: &Row| crate::folds::row_id(r).unwrap_or_default();
    let place: HashMap<i64, usize> = rows.iter().map(id).zip(0..).collect();
    if let Some(after) = args.after {
        rows.retain(|r| id(r) > after);
        rows.sort_by_key(id);
    }
    if let Some(before) = args.before {
        let older = |r: &Row| id(r) < before;
        let at = place.get(&before).copied();
        let at = at.or_else(|| rows.iter().rposition(older).map(|i| i + 1));
        rows.truncate(at.unwrap_or(0));
    }
    // THE CAP INVARIANT: a digest page must answer UNDER the inline cap.
    let meta = agent_meta(agent_id, kernel);
    let cap = crate::context::inline_cap(&meta, model_window);
    // a digest is written for the rows a page is tried with, never for the whole chat (#1357)
    let page = |rows: &[Row]| {
        let entry = |r: &Row| digest(&r.shown(), own);
        crate::context::fit_reply(rows, entry, cap, args.limit, dialect, "history")
    };
    // FORWARD only from `after`; otherwise the NEWEST page, so a long chat is
    // opened with one call, never by walking every page from its first row.
    let (kept, next) = if args.after.is_some() {
        let (mut kept, truncated) = page(&rows);
        let next = truncated
            .then(|| kept.last().map(|d| d["id"].clone()))
            .flatten();
        kept.sort_by_key(|d| place.get(&d["id"].as_i64().unwrap_or_default()).copied());
        (kept, next)
    } else {
        rows.reverse();
        let (mut kept, truncated) = page(&rows);
        kept.reverse();
        let next = truncated
            .then(|| kept.first().map(|d| d["id"].clone()))
            .flatten();
        (kept, next)
    };
    let next = next.unwrap_or(Value::Null);
    let mut out = json!({ "rows": kept, "next": next, "total": total });
    if let Some(h) = head {
        out["fold"] = h;
    }
    out
}

/// Render ONE stored row for a `recall` reply.
///
/// WHOLE, NOT CAPPED — it is returned verbatim, and the cut half would be
/// exactly what a model pages back FOR.
///
/// FROM THE CONTENT, NEVER THE ROW: a string content is itself (an EMPTY one
/// included), and anything else is `json.dumps(content, default=str)` — so
/// `{"k": "é"}` renders as `{"k": "é"}`. Serializing the whole row when the
/// content is empty would hand the model its own bookkeeping.
fn recall_render(m: &Value) -> String {
    match m.get("content") {
        Some(Value::String(s)) => s.clone(),
        other => py_json_dumps(other.unwrap_or(&Value::Null), true, None),
    }
}

/// Whether `m` is a delivered reply whose every block answers this agent's own
/// `recall` or `grep` (the reply tag names the agent and the verb).
fn own_search_reply(agent_id: &AgentId, m: &Value) -> bool {
    // read only on a row the chat wrote: a person's typed `[reply to …]` is plain text (#1243)
    if m.get("role").and_then(Value::as_str) != Some("user")
        || !crate::row_attrs::chat_wrote(m, agent_id.as_str())
    {
        return false;
    }
    let Some(text) = m.get("content").and_then(Value::as_str) else {
        return false;
    };
    let g = crate::grammar::Grammar::shipped();
    let blocks = crate::route::header::blocks(g, text);
    !blocks.is_empty()
        && blocks.iter().all(|b| {
            crate::route::header::reply(g, b).is_some_and(|t| {
                t.target == agent_id.as_str() && matches!(t.verb.as_str(), "recall" | "grep")
            })
        })
}

/// `recall` verb: page messages back from the DURABLE chat store (the FULL
/// conversation, never trimmed — so anything compaction dropped is one call
/// away). Read-only. args: `query?` (case-insensitive substring), `limit?`
/// (default 20, max 100), `before?` (store index), `id?` (a row id: that row whole).
///
/// The reply is `{messages, total, truncated[,
/// note]}` and nothing more. There is no `client_id` key.
pub(crate) async fn recall(
    agent_id: &AgentId,
    args: Recall,
    kernel: &Arc<Kernel>,
    model_window: i64,
    settle: crate::steps::Settle,
) {
    // the whole conversation is read by a step (#795); the page is cut from it
    let (me, k) = (agent_id.clone(), Arc::clone(kernel));
    crate::steps::whole(
        agent_id,
        kernel,
        (args, settle),
        move |(args, settle), r| async move {
            settle.with(r.map(|full| recall_page(&me, &args, &k, model_window, &full)));
        },
    )
    .await;
}

/// The `recall` reply over `full`, the whole conversation.
fn recall_page(
    agent_id: &AgentId,
    args: &Recall,
    kernel: &Kernel,
    model_window: i64,
    full: &[Row],
) -> Value {
    // BY ID: the row whole — its content and, when it had any, its thinking.
    if let Some(id) = args.id {
        let Some((i, row)) = full
            .iter()
            .enumerate()
            .find(|(_, r)| r.get("id").and_then(Value::as_i64) == Some(id))
        else {
            let mut r = refusal(
                NOT_FOUND,
                crate::REFUSALS.render("verbs.not_a_row", &[("id", &id.to_string())]),
            );
            with(&mut r, "arg", json!("id"));
            return r;
        };
        let mut m = json!({"index": i, "role": row.get("role"), "content": recall_render(row)});
        if let Some(t) = row
            .get("thinking")
            .filter(|t| t.as_str().is_some_and(|s| !s.is_empty()))
        {
            m["thinking"] = t.clone();
        }
        // AN IMAGE ROW comes back with its image in a NEW reply row (#868): the route puts
        // the parts on that row ([`crate::route`]); the answer says only how many there are
        if let Some(parts) = crate::images::parts_of(row) {
            let seen = crate::images::can(&agent_meta(agent_id, kernel), crate::images::NEEDS);
            let n = parts.len().to_string();
            let how = if seen {
                crate::model_format::fill(
                    crate::model_format::texts::RECALL_IMAGES_HERE,
                    &[("n", &n)],
                )
            } else {
                crate::model_format::fill(
                    crate::model_format::texts::RECALL_IMAGES_HIDDEN,
                    &[("n", &n)],
                )
            };
            let text = m["content"].as_str().unwrap_or("");
            m["content"] = json!(if text.is_empty() {
                format!("[{how}]")
            } else {
                format!("{text}\n[{how}]")
            });
        }
        return json!({"messages": [m], "total": 1, "truncated": false});
    }
    let q = args.query.as_deref().map(str::to_lowercase);
    let limit = args.limit as usize;
    let before = args.before;
    let mut indexed: Vec<(usize, &Row)> = full.iter().enumerate().collect();
    if let Some(before) = before {
        indexed.retain(|(i, _)| (*i as i64) < before);
    }
    if let Some(q) = &q {
        // a QUERY searches the conversation, not its own past searches: a reply to this
        // agent's own `recall` or `grep` echoes what it found and is left out
        indexed.retain(|(_, m)| {
            !own_search_reply(agent_id, m)
                && py_json_dumps(&m.shown(), true, None)
                    .to_lowercase()
                    .contains(q.as_str())
        });
    }
    let total = indexed.len();
    let truncated = total > limit;
    let mut page: Vec<&(usize, &Row)> = indexed[total.saturating_sub(limit)..].iter().collect();
    // A PAGE MUST FIT THE WINDOW IT IS GOING INTO: a default page of large reads
    // can exceed the window, `too_small` fires as a failfast and the chain dies.
    // The page is trimmed from the OLDEST end (the newest of what was
    // asked for is kept) and says so, with the index to continue from — the
    // caller loses a page, never the run. Measured on the WHOLE reply serialized
    // as one user message, which is the unit delivery measures.
    let cap = crate::context::inline_cap(&agent_meta(agent_id, kernel), model_window);
    let dialect = crate::model_format::dialect_of(agent_id, kernel);
    let render_page = |pg: &[&(usize, &Row)]| -> Vec<Value> {
        pg.iter()
            .map(|(i, m)| json!({"index": i, "role": m.get("role"), "content": recall_render(m)}))
            .collect()
    };
    let serialized = |pg: &[&(usize, &Row)]| -> i64 {
        let probe = json!({
            "messages": render_page(pg), "total": total, "truncated": true,
            "note": crate::REFUSALS.render("verbs.trimmed_probe", &[("cap", &cap.to_string())]),
        });
        crate::context::reply_tokens(dialect, "recall", &probe)
    };
    let mut trimmed = 0usize;
    while page.len() > 1 && serialized(&page) > (cap as f64 * 0.8) as i64 {
        page.remove(0);
        trimmed += 1;
    }
    let mut reply = json!({
        "messages": render_page(&page), "total": total,
        "truncated": truncated || trimmed > 0,
    });
    if trimmed > 0 {
        reply["note"] = json!(crate::REFUSALS.render(
            "verbs.trimmed",
            &[
                ("trimmed", &trimmed.to_string()),
                ("cap", &cap.to_string()),
                ("before", &page[0].0.to_string()),
            ],
        ));
    }
    if page.is_empty() {
        // An empty page with no reason reads as "your history is lost" — the
        // opposite of what it usually means (the `note`).
        let fired = crate::state::state_for(kernel, agent_id)
            .projection
            .lock()
            .expect("projection poisoned")
            .as_ref()
            .and_then(|p| p.get("fired").and_then(Value::as_bool))
            .unwrap_or(false);
        let note = if let (Some(q), false) = (&q, full.is_empty()) {
            crate::REFUSALS.render(
                "verbs.no_match",
                &[("query", &quote_str(q)), ("count", &full.len().to_string())],
            )
        } else if !fired {
            crate::REFUSALS.text("verbs.nothing_compacted").to_string()
        } else {
            crate::REFUSALS.text("verbs.empty_page").to_string()
        };
        reply["note"] = json!(note);
    }
    reply
}

/// `context_status` verb: the context-budget posture + the last overflow
/// projection + the model's derived reaction to it. Read-only. The reaction reads the
/// head after a projection fired — a step (#795).
pub(crate) async fn context_status(
    agent_id: &AgentId,
    kernel: &Arc<Kernel>,
    model_window: i64,
    settle: crate::steps::Settle,
) {
    let state = state_for(kernel, agent_id);
    let (me, k) = (agent_id.clone(), Arc::clone(kernel));
    crate::projection::derive_reaction(
        agent_id,
        &state,
        kernel,
        settle,
        move |settle, r| async move {
            let reaction = match r {
                Ok(reaction) => reaction,
                Err(e) => return settle.with(Err::<Value, _>(e)),
            };
            // the `cache` part reads the stored rows, a step; a failed read leaves the part
            // `null` and never fails the budget status
            let (me2, k2) = (me.clone(), Arc::clone(&k));
            crate::steps::rows(
                &me,
                &k,
                json!({"type": "read"}),
                settle,
                move |settle, rows| async move {
                    let mut status = status_of_context(&me2, &k2, model_window, reaction);
                    status["cache"] = rows.map_or(Value::Null, |rows| {
                        crate::cache_usage::cache_of(me2.as_str(), &rows)
                    });
                    settle.reply(status);
                },
            )
            .await;
        },
    )
    .await;
}

/// The kind of the provider the record `meta` names, for a view's line: its bundle's name
/// (`openai_backend`); `null` with no provider, or one this kernel does not hold.
pub(crate) fn backend_of(meta: &Map<String, Value>, kernel: &Kernel) -> Value {
    meta.get(crate::remote_provider::PROVIDER_FIELD)
        .and_then(Value::as_str)
        .and_then(|id| kernel.resolve_target(id))
        .and_then(|a| a.record().handler_module.clone())
        .map_or(Value::Null, |m| {
            json!(m.strip_suffix(".tools").unwrap_or(&m))
        })
}

/// The `context_status` reply, the reaction read.
fn status_of_context(
    agent_id: &AgentId,
    kernel: &Kernel,
    model_window: i64,
    reaction: Option<Value>,
) -> Value {
    // the chat's own AI, also while its setup answers
    let meta = crate::helpers::record_meta(agent_id, kernel);
    let state = state_for(kernel, agent_id);
    let last_projection = state
        .projection
        .lock()
        .expect("projection poisoned")
        .clone()
        .unwrap_or(Value::Null);
    let last_reaction = reaction.unwrap_or(Value::Null);
    // RAW, as `rec.get("context_strategy", DEFAULT_STRATEGY)` reads it: only an
    // ABSENT key means `compact`.
    let strategy = meta
        .get("context_strategy")
        .cloned()
        .unwrap_or_else(|| json!(crate::strategies::DEFAULT_STRATEGY));
    let calib = state.calib.lock().expect("calib poisoned").unwrap_or(1.0);
    let reported = *state.reported.lock().expect("reported poisoned");
    json!({
        "backend": backend_of(&meta, kernel),
        "model": meta.get("model").cloned().unwrap_or(Value::Null),
        "context_window": resolve_context_window(&meta, model_window),
        "output_reserve": output_reserve(&meta),
        "budget": agent_budget(&meta, model_window),
        "trigger": crate::context::marks(&meta).trigger,
        "calibration": round3(calib),
        "reported_prompt_tokens": reported,
        "strategy": strategy,
        "last_projection": last_projection,
        "last_reaction": last_reaction,
        "view_source": state.view_source.lock().expect("view_source poisoned").clone(),
    })
}

pub use crate::constants::{send_timeout_secs, SEND_TIMEOUT_SECS};

/// THE ARRIVAL OF A MESSAGE (#795): guard the call chain → the memory store named (fail
/// loud) → a `late` reply recorded, never a pass → the images brought inside the
/// model's limits → the row STORED → the ACK. The message is read by the agent's next
/// pass, which starts now when none runs ([`crate::life`]); nothing here waits for it.
///
/// Returns `{accepted: true, re: <row id>, client_id}`; paused, `{held, paused}`. A
/// refusal (a cycle, no store, bad images) is the reply, and nothing is stored. The
/// answer, if the model gives one, is the receiving agent's own later message.
pub async fn send(
    agent_id: &AgentId,
    args: &crate::declared::Send,
    kernel: &Arc<Kernel>,
    cfg: BackendConfig,
) -> Result<Value, BundleError> {
    let mut text = args.text.clone();
    // A MESSAGE FROM ANOTHER AGENT OPENS WITH WHO SENT IT — the
    // `[from <sender> · to a, b · msg N · re N]` line. Without it a peer's inquiry
    // arrives as bare prose and the receiver cannot tell it is being asked, nor whom to
    // answer. The operator's own sends carry no header, no matter the recipient.
    if let Some(sender) = fantastic_kernel::current_origin() {
        if sender != *agent_id {
            // the stream this message was previewed as — what an AI consumer that
            // watched it stream matches its draft to
            let tail: Vec<String> = args
                .stream_id
                .iter()
                .map(|s| format!("stream {s}"))
                .collect();
            let head = crate::route::header::from_head(
                crate::grammar::Grammar::shipped(),
                sender.as_str(),
                args.to.as_deref().unwrap_or_default(),
                args.msg,
                args.re,
                &tail,
            );
            text = format!("{head}\n{text}");
        }
    }
    let client_id = safe_client(&args.client_id);
    // The sender's id: the calling agent, else the client.
    let origin_id = fantastic_kernel::current_origin()
        .map_or_else(|| client_id.clone(), |o| o.as_str().to_string());
    // Recursion guard — the kernel's rule, shared with the authored-runtime connectors;
    // only the wording is ours, because the reader here is a model.
    match check_call_stack(agent_id.as_str(), args.call_stack.as_deref().unwrap_or(&[])) {
        Ok(_) => {}
        Err(CallStackRefusal::Cycle(cycle)) => {
            return Ok(json!({
                "error": crate::REFUSALS.render("verbs.cycle", &[("name", &cfg.name.to_string())]),
                "cycle": cycle,
                "client_id": client_id,
            }));
        }
        Err(CallStackRefusal::TooDeep) => {
            return Ok(json!({
                "error": crate::REFUSALS.render("verbs.too_deep", &[("name", &cfg.name.to_string()), ("max", &MAX_CALL_DEPTH.to_string())]),
                "client_id": client_id,
            }));
        }
    }
    // NO STORE, NO MESSAGE — said up front.
    if let Err(e) = crate::memory::store_of(agent_id, kernel) {
        let mut r = refusal(MISSING_ARG, e.0);
        with(&mut r, "arg", json!("memory_store_id"));
        with(&mut r, "client_id", json!(client_id));
        return Ok(r);
    }
    // THE ACK IS THE STORED ROW (#795): this call settles once the store took the
    // message; the steps between are calls of their own, and nothing here waits. A
    // kernel's own hand-over (bookkeeping) answers no call: its steps run, nothing settles
    let d = kernel.defer().ok();
    // THE END OF A JOB of this agent, which the job's exec agent sends as this agent's own call
    // (#961): kept as a reply to a call is, `late` once the chain that started it has ended
    let job = asked_by_itself(agent_id)
        .then(|| crate::route::job_ended(kernel, agent_id, &args.text))
        .flatten();
    if let Some(born) = job {
        let (k, me, cid) = (Arc::clone(kernel), agent_id.clone(), client_id.clone());
        let taken = move |r: MemResult<Option<i64>>| async move {
            let reply = r.map(|row| match row {
                None => json!({"late": true, "client_id": cid}),
                Some(row) => accepted(&k, &me, row, &cid),
            });
            settle_with(&k, d, reply);
        };
        crate::route::take_job_end(kernel, agent_id, &text, &client_id, born, taken).await;
        return Ok(Value::Null);
    }
    if args.late == Some(true) {
        // A reply to a call a PREVIOUS incarnation made (see `route::deliver`): recorded in
        // this agent's own store, never a pass.
        let k = Arc::clone(kernel);
        save_late(
            agent_id,
            kernel,
            &args.text,
            client_id,
            move |cid, r| async move {
                settle_with(&k, d, r.map(|()| json!({"late": true, "client_id": cid})));
            },
        )
        .await;
        return Ok(Value::Null);
    }
    // A notice is this agent's own harness text: honoured only when the agent sent it to
    // itself (or the operator did), so no peer can hide a message from a person's view.
    let notice = args.notice == Some(true)
        && fantastic_kernel::current_origin().is_none_or(|s| s == *agent_id);
    // THE PERSON'S ANSWER (#1260): a message from another sender whose `re` names a question
    // this chat holds open closes it once its row is stored; a second answer is refused
    let re = args
        .re
        .filter(|_| fantastic_kernel::current_origin().is_some_and(|s| s != *agent_id));
    let a = Accepting {
        kernel: Arc::clone(kernel),
        me: agent_id.clone(),
        d,
        text,
        client_id,
        origin: origin_id,
        notice,
        force: args.force == Some(true),
        answers: None,
    };
    let images = args.images.clone();
    let (k, me) = (Arc::clone(kernel), agent_id.clone());
    let take = move |a: Accepting| async move {
        match re {
            None => a.accept(images).await,
            Some(re) => crate::asked::known(&me, &k, move || a.answer(re, images)).await,
        }
    };
    if asked_by_itself(agent_id) {
        take(a).await;
    } else {
        crate::setup::before_message(agent_id, kernel, re.is_some(), a, take).await;
    }
    Ok(Value::Null)
}

/// The ack of a message stored as `row`. PAUSED (#219): it is read by the pass the resume starts.
fn accepted(kernel: &Kernel, me: &AgentId, row: i64, client_id: &str) -> Value {
    let paused = state_for(kernel, me)
        .life
        .lock()
        .expect("life poisoned")
        .paused;
    if paused {
        json!({"held": crate::life::unread_count(kernel, me), "paused": true})
    } else {
        json!({"accepted": true, "re": row, "client_id": client_id})
    }
}

/// A `send` being accepted: the steps from its images to its stored row, and the
/// execution that settles with the ack.
struct Accepting {
    kernel: Arc<Kernel>,
    me: AgentId,
    d: Option<fantastic_kernel::Deferred>,
    text: String,
    client_id: String,
    origin: String,
    notice: bool,
    force: bool,
    /// The question it answers ([`crate::asked`]).
    answers: Option<crate::asked::Answer>,
}

impl Accepting {
    /// It names a question of this chat: the first answer takes the question, a second one is
    /// refused.
    async fn answer(mut self, re: i64, images: Option<Vec<crate::declared::Image>>) {
        match crate::asked::take(&self.kernel, &self.me, re) {
            crate::asked::Taken::No => {}
            crate::asked::Taken::First(a) => self.answers = Some(a),
            crate::asked::Taken::Second => {
                let mut r = refusal(
                    NOT_FOUND,
                    crate::REFUSALS.render(
                        "asked.answered",
                        &[("who", self.me.as_str()), ("re", &re.to_string())],
                    ),
                );
                with(&mut r, "arg", json!("re"));
                with(&mut r, "client_id", json!(self.client_id));
                return settle_with(&self.kernel, self.d, Ok::<_, BundleError>(r));
            }
        }
        self.accept(images).await;
    }

    /// WHAT THE PROVIDER CAN DO is read from it when the chat starts and when its provider
    /// or model changed, and the images of this send are brought inside the model's limits
    /// (#622).
    async fn accept(self, images: Option<Vec<crate::declared::Image>>) {
        let (kernel, me) = (Arc::clone(&self.kernel), self.me.clone());
        let state = state_for(&kernel, &me);
        crate::images::refresh(&me, &kernel, state, self, move |a| async move {
            let (k, me) = (Arc::clone(&a.kernel), a.me.clone());
            crate::images::attach(&me, &k, images, a, |a, attached| a.attached(attached)).await;
        })
        .await;
    }

    /// The images are attached (or refused): the message is stored, then acked.
    async fn attached(self, attached: crate::images::AttachResult) {
        let attached = match attached {
            Ok(a) => a,
            Err(e) => {
                let mut r = refusal(BAD_ARG, e);
                with(&mut r, "arg", json!("images"));
                with(&mut r, "client_id", json!(self.client_id));
                return settle_with(&self.kernel, self.d, Ok::<_, BundleError>(r));
            }
        };
        let m = crate::life::Incoming {
            text: self.text,
            client_id: self.client_id.clone(),
            origin: self.origin,
            notice: self.notice,
            attached,
        };
        let (k, me, d, cid, answers) = (
            Arc::clone(&self.kernel),
            self.me.clone(),
            self.d,
            self.client_id,
            self.answers,
        );
        let wake = if self.force {
            crate::life::Wake::Force
        } else {
            crate::life::Wake::Yes
        };
        crate::life::arrive_with(
            &self.kernel,
            &self.me,
            m,
            wake,
            (),
            move |(), r| async move {
                if let (Ok(_), Some(a)) = (&r, answers) {
                    a.stored(&me, &k).await;
                }
                let reply = r.map(|row| accepted(&k, &me, row, &cid));
                settle_with(&k, d, reply);
            },
        )
        .await;
    }
}

// ── inquiry ─────────────────────────────────────────────────────────────────

/// What an inquiry carries ON ITSELF: that it IS one and how it is answered.
/// Delivered bare as `[from ai]` + the question, a reviewer does the work, writes
/// its verdict as prose and ends its answer there. The head is verbatim
/// (who asked, the pid).
pub fn inquiry_head(asker: &str, pid: &str) -> String {
    crate::model_format::texts::INQUIRY_HEAD
        .replace("{asker}", asker)
        .replace("{pid}", pid)
}

/// Open an `inquiry`: render it as the text of the `send` that runs it.
///
/// ONE INQUIRY VERB, WHOEVER RECEIVES IT. A person answers `inquiry` from a record and
/// a peer AI answers it by THINKING; the sender writes the same call either way
/// and reads the answer off the same reply.
#[must_use]
pub fn inquiry_text(args: &Inquiry) -> String {
    // The inquiry IS the message. `options`/`kind` ride in the text because a model
    // reads prose, not a schema; `action` is carried verbatim so an answering
    // agent can see what it is being asked to endorse.
    let asker = fantastic_kernel::current_origin();
    let pid = fantastic_kernel::current_task().map_or_else(|| "-".to_string(), |t| t.0.to_string());
    let mut text = format!(
        "{}\n{}",
        inquiry_head(
            asker
                .as_ref()
                .map_or(crate::REFUSALS.text("verbs.the_operator"), |a| a.as_str()),
            &pid
        ),
        args.text
    );
    if let Some(opts) = args.options.as_ref().filter(|o| !o.is_empty()) {
        text.push_str("\n\nOptions: ");
        text.push_str(&opts.join(", "));
    }
    if let Some(act) = &args.action {
        // `json.dumps(act)` — `, `/`: ` separators and ensure_ascii.
        text.push_str(crate::REFUSALS.text("verbs.proposed_action"));
        text.push_str(&py_json_dumps(&Value::Object(act.clone()), true, None));
    }
    text
}

/// Accept an `inquiry` (FULLY ASYNC): register it as open under its own client id,
/// store it as a message and wake on it, and answer at once `{accepted, re,
/// request_id}`. The answer the model gives with `inquiry_answer` in any later pass —
/// or the news that a pass failed without one or the agent was deleted — reaches the asker later as
/// a message under this call's pid (`crate::route`).
///
/// # Errors
/// The memory store refused the inquiry's row.
pub async fn inquiry_accept(
    agent_id: &AgentId,
    args: &Inquiry,
    text: &str,
    kernel: &Arc<Kernel>,
) -> Result<Value, BundleError> {
    if let Err(e) = crate::memory::store_of(agent_id, kernel) {
        let mut r = refusal(MISSING_ARG, e.0);
        with(&mut r, "arg", json!("memory_store_id"));
        return Ok(r);
    }
    let asker = fantastic_kernel::current_origin().map(|a| a.as_str().to_string());
    let task = fantastic_kernel::current_task();
    let pid = task.map_or_else(|| "-".to_string(), |t| t.0.to_string());
    let client = safe_client(&format!("inquiry-{pid}"));
    let reply_client = safe_client(&args.reply_client_id);
    let request_id = args.request_id.clone().map_or(Value::Null, Value::String);
    crate::route::open_inquiries(kernel)
        .lock()
        .expect("open inquiries poisoned")
        .insert(
            (agent_id.as_str().to_string(), client.clone()),
            crate::route::OpenInquiry {
                asker: asker.clone(),
                pid,
                reply_client,
                request_id: request_id.clone(),
                came: crate::life::epoch(kernel, agent_id),
            },
        );
    let origin = asker.unwrap_or_else(|| client.clone());
    let m = crate::life::Incoming {
        text: text.to_string(),
        client_id: client,
        origin,
        notice: false,
        attached: None,
    };
    // acked once its row is stored (#795): a deferred settle, nothing waits
    let d = kernel.defer().ok();
    let k = Arc::clone(kernel);
    let reply = json!({
        "accepted": true,
        "re": task.map_or(Value::Null, |t| json!(t.0)),
        "request_id": request_id,
    });
    crate::life::arrive(kernel, agent_id, m, true, (), move |(), r| async move {
        settle_with(&k, d, r.map(|_| reply));
    })
    .await;
    Ok(Value::Null)
}

// ── boot, the row event, context by grant ───────────────────────────────────

/// `boot` — LAZY: never loads the conversation. Checks the record names a memory
/// store (fail loud otherwise), starts a new incarnation, and marks the view for
/// rebuilding — the first call reads the head from the store and runs
/// `context_recall`. The store reads, as steps (#795): whether the
/// agent is paused (its last `pause`/`resume` row) — a paused agent says `paused`
/// (#714) —, when its record offers `line_summary`, its last line (#709), and the
/// messages stored after its last answer, which one pass reads; a store that refuses a
/// read refuses the boot. After a kernel restart, the calls the previous process cut that
/// concern this agent come to it as one notice ([`crate::route::cut_notice`]).
pub async fn boot(agent_id: &AgentId, kernel: &Arc<Kernel>) -> Value {
    // first: from here until its store is read the agent cannot say what it holds unread
    crate::life::set_booting(kernel, agent_id, true);
    crate::state::bump_incarnation(kernel, agent_id);
    // A new incarnation starts with no pass: a request of the previous one that settles
    // now acts on nothing.
    let _ = crate::life::abandon(kernel, agent_id);
    crate::life::forget_unread(kernel, agent_id);
    if let Err(e) = crate::memory::store_of(agent_id, kernel) {
        crate::life::set_booting(kernel, agent_id, false);
        crate::asked::now_known(agent_id, kernel).await;
        let mut r = refusal(MISSING_ARG, e.0);
        with(&mut r, "arg", json!("memory_store_id"));
        return r;
    }
    // A new incarnation reads its store afresh; bodies are this run's only.
    crate::memory::forget_head(agent_id, kernel);
    // the provider is asked what it can do again at the first pass of this incarnation
    *state_for(kernel, agent_id)
        .caps_checked
        .lock()
        .expect("caps_checked poisoned") = None;
    // a new incarnation asks its provider again: what the last one lacked is not known of it
    crate::model_format::model_id::note_model(&state_for(kernel, agent_id));
    *state_for(kernel, agent_id)
        .recall_due
        .lock()
        .expect("recall_due poisoned") = true;
    // THE BOOT'S STORE READS ARE STEPS (#795): the pause row, the messages stored and
    // not read (the process stopped first: nothing acked is lost), the chat's current
    // line (#709), the questions it holds open (#1260). Until they ran the agent is BOOTING: what arrives meanwhile is
    // stored and starts no pass; the last step goes on with the restart's cut work and
    // wakes the agent. A boot sent as a call settles
    // then; the kernel's own boot run returns now.
    let settle = crate::steps::deferred(kernel);
    let (k, me) = (Arc::clone(kernel), agent_id.clone());
    crate::pause::announce_at_boot(agent_id, kernel, settle, move |settle, paused| async move {
        let paused = match paused {
            Ok(p) => p,
            Err(e) => return boot_refused(&k, &me, settle, e).await,
        };
        let (k2, me2) = (Arc::clone(&k), me.clone());
        crate::life::restore_unread(&k, &me, settle, move |settle, back| async move {
            let left = match back {
                Ok(n) => n,
                Err(e) => return boot_refused(&k2, &me2, settle, e).await,
            };
            let (k3, me3) = (Arc::clone(&k2), me2.clone());
            crate::line_summary::restore(&me2, &k2, settle, move |settle, line| async move {
                if let Err(e) = line {
                    return boot_refused(&k3, &me3, settle, e).await;
                }
                // the questions it asked the person and holds open (#1260)
                let (k4, me4) = (Arc::clone(&k3), me3.clone());
                crate::setup::restore(&me3, &k3, settle, move |settle, read| async move {
                    if let Err(e) = read {
                        return boot_refused(&k4, &me4, settle, e).await;
                    }
                    let (k3, me3) = (Arc::clone(&k4), me4.clone());
                    crate::asked::restore(&me3, &k3, settle, move |settle, asked| async move {
                        if let Err(e) = asked {
                            return boot_refused(&k4, &me4, settle, e).await;
                        }
                        // WORK THE RESTART CUT (#726) goes on: what the previous process left
                        // in flight is a dead letter now, and this agent is told, once.
                        let told = crate::route::cut_notice(&k4, &me4, &k4.take_cut(&me4), left);
                        let (k5, me5) = (Arc::clone(&k4), me4.clone());
                        let go_on = move || async move {
                            crate::life::set_booting(&k5, &me5, false);
                            crate::life::wake(&k5, &me5);
                            // a chat with no provider speaks first: its setup begins (#1474)
                            let (k6, me6) = (Arc::clone(&k5), me5.clone());
                            crate::setup::if_bare(&me5, &k5, settle, move |settle| async move {
                                crate::asked::now_known(&me6, &k6).await;
                                settle.reply(Value::Null);
                            })
                            .await;
                        };
                        // THE NOTICE IS STORED BEFORE THE AGENT WAKES: one pass reads it with the
                        // unread messages it speaks of. No arrival carries it: the agent's own id
                        // is its client.
                        match told {
                            Some(text) => {
                                crate::life::notice_then(&k4, &me4, &text, me4.as_str(), go_on)
                                    .await;
                            }
                            None => go_on().await,
                        }
                    })
                    .await;
                })
                .await;
            })
            .await;
        })
        .await;
    })
    .await;
    Value::Null
}

/// A boot whose store refused a read: the boot's refusal (said when the kernel ran the
/// boot itself, which answers no call), and the agent no longer booting.
async fn boot_refused(
    kernel: &Arc<Kernel>,
    agent_id: &AgentId,
    settle: crate::steps::Settle,
    e: crate::memory::MemoryStoreError,
) {
    crate::life::set_booting(kernel, agent_id, false);
    // what came during the boot started no pass then (#1519)
    crate::life::wake(kernel, agent_id);
    crate::asked::now_known(agent_id, kernel).await;
    if settle.pid().is_none() {
        fantastic_kernel::elog!("  [ai] {agent_id}: boot: {}", e.0);
    }
    settle.reply(refusal(fantastic_kernel::refusal::STORE_REFUSED, e.0));
}

/// `watch` — announce every row this agent appends to the caller's inbox as
/// `{type:'row', source, row:{id, kind, role, bytes}}` (an assistant row adds its
/// `cost`, #970); with `body:true` the row's
/// `content` too, but only for rows a live grant from this agent gives the
/// watcher.
pub async fn watch(agent_id: &AgentId, args: &Watch, kernel: &Arc<Kernel>) -> MemResult<Value> {
    let caller = fantastic_kernel::current_origin();
    let watcher = match &caller {
        None => match args.watcher.as_deref() {
            Some(w) if !w.is_empty() => w.to_string(),
            _ => {
                let mut r = refusal(MISSING_ARG, crate::REFUSALS.text("verbs.watcher_required"));
                with(&mut r, "arg", json!("watcher"));
                return Ok(r);
            }
        },
        Some(c) => {
            if args.watcher.as_deref().is_some_and(|w| w != c.as_str()) {
                return Ok(refusal(
                    UNAUTHORIZED,
                    crate::REFUSALS.text("verbs.watcher_self"),
                ));
            }
            c.0.clone()
        }
    };
    if !kernel
        .inboxes
        .contains_key(&AgentId::from(watcher.as_str()))
    {
        return Ok(refusal_hint(
            NO_CONSUMER,
            crate::REFUSALS.render("verbs.no_inbox", &[("watcher", &quote_str(&watcher))]),
            crate::REFUSALS.render("verbs.no_inbox_hint", &[("watcher", &quote_str(&watcher))]),
        ));
    }
    let body = args.body == Some(true);
    crate::memory::add_watcher(agent_id, kernel, &watcher, body);
    Ok(json!({"watching": true, "watcher": watcher, "body": body}))
}

/// `unwatch` — stop announcing rows to the caller.
pub fn unwatch(agent_id: &AgentId, args: &Unwatch, kernel: &Arc<Kernel>) -> Value {
    let watcher = match fantastic_kernel::current_origin() {
        Some(c) => Value::from(c.0),
        None => args.watcher.clone().map_or(Value::Null, Value::String),
    };
    if let Some(w) = watcher.as_str() {
        crate::memory::remove_watcher(agent_id, kernel, w);
    }
    json!({"watching": false, "watcher": watcher})
}

/// EVERY VERB OF AN AI CHAT, answered from its typed call. `provider_for`
/// builds the provider — always: a record missing what a pass needs raises from inside
/// that pass, naming the field. `reflect` carries each bundle's own extras, so the
/// bundle hands in how it is answered; every other verb is answered here.
pub async fn handle<F, R>(
    agent_id: &AgentId,
    call: crate::declared::chat::Call,
    kernel: &Arc<Kernel>,
    cfg: BackendConfig,
    provider_for: F,
    reflect: R,
) -> Result<Value, BundleError>
where
    F: Fn(&Arc<Kernel>) -> Arc<dyn Provider> + Send + Sync + 'static,
    R: FnOnce() -> Value,
{
    use crate::declared::chat::Call;
    // HOW THIS AGENT'S PASSES REACH THEIR MODEL, kept for the passes that start outside a
    // call to it (a reply's wake, the next pass over what arrived meanwhile)
    let provider_for: crate::state::ProviderFor = Arc::new(provider_for);
    *state_for(kernel, agent_id)
        .machine
        .lock()
        .expect("machine poisoned") = Some(crate::state::Machine {
        provider: Arc::clone(&provider_for),
        cfg,
    });
    let reply = match call {
        // this chat's own questions to the person, read from its history ([`crate::asked`])
        Call::Inquiries(_) => {
            crate::asked::inquiries(agent_id, kernel).await;
            Value::Null
        }
        Call::Reflect(_) => crate::line_summary::with_line(agent_id, kernel, reflect()),
        Call::Boot(_) => boot(agent_id, kernel).await,
        Call::Send(a) => send(agent_id, &a, kernel, cfg).await?,
        // A receiver of this agent's streaming parts stops the generation.
        Call::Stop(a) => {
            let settle = crate::steps::deferred(kernel);
            let (k, me) = (Arc::clone(kernel), agent_id.clone());
            stop(
                agent_id,
                a.stream_id.as_deref(),
                stopper(),
                kernel,
                settle,
                move |settle, v| async move {
                    // the pass is over, its unread messages are not (#1245): the next pass reads them
                    crate::life::wake(&k, &me);
                    settle.with(Ok::<_, BundleError>(v));
                },
            )
            .await;
            Value::Null
        }
        // What the agent HOLDS in memory: its head.
        Call::Rows(a) => {
            rows(agent_id, a, kernel, crate::steps::deferred(kernel)).await;
            Value::Null
        }
        // ONE ASK VERB, WHOEVER IS ASKED: a person answers `inquiry` from a
        // record, this agent answers it by THINKING, and the asker writes the
        // same call either way.
        // the chat's own `inquiry` asks the person: the question stays in its history
        Call::Inquiry(a) if crate::asked::is_own(agent_id) => {
            crate::asked::ask(agent_id, &a, kernel).await
        }
        Call::Inquiry(a) => {
            let text = inquiry_text(&a);
            inquiry_accept(agent_id, &a, &text, kernel).await?
        }
        Call::History(a) => {
            history(
                agent_id,
                a,
                kernel,
                cfg.model_window,
                crate::steps::deferred(kernel),
            )
            .await;
            Value::Null
        }
        // A CARD in the chat: an agent drawn by its renderer, inline (#339).
        Call::Embed(a) => {
            crate::embed::embed(agent_id, &a.id, kernel, crate::steps::deferred(kernel)).await;
            Value::Null
        }
        Call::Unembed(a) => {
            crate::embed::unembed(agent_id, &a.id, kernel, crate::steps::deferred(kernel)).await;
            Value::Null
        }
        Call::Status(a) => status(kernel, agent_id, &a),
        Call::ContextStatus(_) => {
            context_status(
                agent_id,
                kernel,
                cfg.model_window,
                crate::steps::deferred(kernel),
            )
            .await;
            Value::Null
        }
        Call::CacheUsage(_) => {
            crate::cache_usage::cache_usage(kernel, crate::steps::deferred(kernel)).await;
            Value::Null
        }
        Call::Recall(a) => {
            recall(
                agent_id,
                a,
                kernel,
                cfg.model_window,
                crate::steps::deferred(kernel),
            )
            .await;
            Value::Null
        }
        // FIND the line anywhere in memory — rows, shared rows, bodies held this run.
        Call::Grep(a) => {
            crate::retrieval::grep(
                agent_id,
                a,
                kernel,
                cfg.model_window,
                crate::steps::deferred(kernel),
            )
            .await;
            Value::Null
        }
        // Rebuild the view from the store: on boot, after folds, on request.
        // A dry recall makes no model call, so it builds no pass (#766).
        Call::ContextRecall(a) => {
            let dry = a.dry == Some(true);
            let p = provider_for(kernel);
            // its history, its pass's type, its prompt file and its own `reflect` are steps
            // (#795); the recall settles this call once it ran
            let settle = crate::steps::deferred(kernel);
            let (k, me, window) = (Arc::clone(kernel), agent_id.clone(), cfg.model_window);
            crate::steps::history(agent_id, kernel, settle, move |settle, rows| async move {
                let st = state_for(&k, &me);
                let (k2, me2) = (Arc::clone(&k), me.clone());
                Pass::begin(
                    p,
                    &me,
                    &st,
                    &k,
                    rows.unwrap_or_default(),
                    settle,
                    move |settle, pass| async move {
                        let (k3, me3) = (Arc::clone(&k2), me2.clone());
                        crate::prompt_file::refresh(
                            &me2,
                            &k2,
                            (settle, pass),
                            move |(settle, pass)| async move {
                                let (k4, me4) = (Arc::clone(&k3), me3.clone());
                                crate::steps::own_reflect(
                                    &me3,
                                    &k3,
                                    (settle, pass),
                                    move |(settle, pass), reflected| async move {
                                        let refused = crate::retrieval::under_a_pass(
                                            &me4,
                                            &k4,
                                            "context_recall",
                                        );
                                        if let Some(refused) = refused {
                                            return settle.with(
                                                Ok::<_, crate::assembly::BlockFail>(refused),
                                            );
                                        }
                                        // what a paused agent holds is no history yet
                                        let unread = crate::life::unread_ids(&k4, &me4);
                                        // A dry recall makes no model call, so it uses no pass (#766).
                                        let decl = pass.decl;
                                        crate::retrieval::context_recall(
                                            &me4,
                                            dry,
                                            &k4,
                                            Some(pass),
                                            decl,
                                            window,
                                            None,
                                            unread,
                                            reflected,
                                            settle,
                                            |settle, _pass, r| async move { settle.with(r) },
                                        )
                                        .await;
                                    },
                                )
                                .await;
                            },
                        )
                        .await;
                    },
                )
                .await;
            })
            .await;
            Value::Null
        }
        // A new thread on the same store: the view starts here, nothing is deleted.
        Call::ContextClear(a) => {
            let settle = crate::steps::deferred(kernel);
            crate::retrieval::context_clear(agent_id, a.why, kernel, cfg.model_window, settle)
                .await;
            Value::Null
        }
        // Fold a chosen stretch of the view into one fold row — the operator's mark.
        Call::ContextFold(a) => {
            let p = provider_for(kernel);
            // its pass's type is a step (#795), over the history it read (a step)
            let settle = crate::steps::deferred(kernel);
            let (k, me, window) = (Arc::clone(kernel), agent_id.clone(), cfg.model_window);
            crate::steps::history(agent_id, kernel, settle, move |settle, rows| async move {
                let st = state_for(&k, &me);
                let (k2, me2) = (Arc::clone(&k), me.clone());
                Pass::begin(
                    p,
                    &me,
                    &st,
                    &k,
                    rows.unwrap_or_default(),
                    settle,
                    move |settle, pass| async move {
                        // the system block its summary's request opens with reads the
                        // prompt file and the chat's own reflect, as a pass's does
                        let (k3, me3) = (Arc::clone(&k2), me2.clone());
                        crate::prompt_file::refresh(
                            &me2,
                            &k2,
                            (settle, pass),
                            move |(settle, pass)| async move {
                                let (k4, me4) = (Arc::clone(&k3), me3.clone());
                                crate::steps::own_reflect(
                                    &me3,
                                    &k3,
                                    (settle, pass),
                                    move |(settle, pass), reflected| async move {
                                        crate::retrieval::context_fold(
                                            &me4, a, &k4, pass, window, reflected, settle,
                                        )
                                        .await;
                                    },
                                )
                                .await;
                            },
                        )
                        .await;
                    },
                )
                .await;
            })
            .await;
            Value::Null
        }
        // Compact the store: drop the rows the folds already summarise.
        Call::ContextForget(a) => {
            let settle = crate::steps::deferred(kernel);
            crate::retrieval::context_forget(
                agent_id,
                a.include_cleared == Some(true),
                kernel,
                settle,
            )
            .await;
            Value::Null
        }
        // A child made as a copy of this agent (its rows too, with `fork`); a mark to fork
        // at; this agent's marks.
        Call::Subagent(a) => crate::fork::subagent(agent_id, a, kernel).await,
        Call::Mark(a) => crate::fork::mark(agent_id, &a, kernel).await,
        Call::ForkPoints(a) => {
            crate::fork::fork_points(agent_id, a, kernel, crate::steps::deferred(kernel)).await;
            Value::Null
        }
        // THE ROW EVENT: this agent announces its own rows to its watchers.
        Call::Watch(a) => watch(agent_id, &a, kernel).await?,
        Call::Unwatch(a) => unwatch(agent_id, &a, kernel),
        Call::Pause(a) => {
            crate::pause::pause(agent_id, a.reason, kernel, crate::steps::deferred(kernel)).await;
            Value::Null
        }
        Call::Resume(a) => {
            crate::pause::resume(agent_id, a.note, kernel, crate::steps::deferred(kernel)).await;
            Value::Null
        }
        // its setup backend answers from here on, in this conversation (#1474)
        Call::Setup(_) => {
            crate::setup::setup(agent_id, kernel, crate::steps::deferred(kernel)).await;
            Value::Null
        }
    };
    Ok(reply)
}

#[cfg(test)]
mod own_search_tests {
    use super::own_search_reply;
    use fantastic_kernel::AgentId;
    use serde_json::json;

    /// A query leaves out the replies to the agent's own `recall` and `grep`; a reply
    /// from another agent, or a batch with any other block, stays searchable.
    #[test]
    fn a_reply_to_the_agents_own_search_is_left_out_of_a_query() {
        let me = AgentId::from("ai");
        let row = |c: &str| json!({"role": "user", "content": c});
        assert!(own_search_reply(
            &me,
            &row("[reply to 3 · ai recall]\nPRJ-1")
        ));
        assert!(own_search_reply(&me, &row("[reply to 4 · ai grep]\nPRJ-1")));
        assert!(own_search_reply(
            &me,
            &row("[reply to 5 · ai recall · 1 of 2 in batch ab]\nx\n\n[reply to 6 · ai grep · 2 of 2 in batch ab]\ny")
        ));
        // another agent's reply, another verb, a mixed batch, a root, an assistant row
        assert!(!own_search_reply(
            &me,
            &row("[reply to 3 · notes recall]\nPRJ-1")
        ));
        assert!(!own_search_reply(
            &me,
            &row("[reply to 3 · ai history]\nPRJ-1")
        ));
        assert!(!own_search_reply(
            &me,
            &row("[reply to 5 · ai recall · 1 of 2 in batch ab]\nx\n\n[reply to 6 · fb read · 2 of 2 in batch ab]\nPRJ-1")
        ));
        assert!(!own_search_reply(&me, &row("the code is PRJ-1")));
        assert!(!own_search_reply(
            &me,
            &json!({"role": "assistant", "content": "[reply to 3 · ai recall]\nx"})
        ));
    }

    /// A person's typed `[reply to … recall]` is plain text: no reply of the agent's own search (#1243).
    #[test]
    fn a_persons_typed_search_reply_is_plain_text() {
        let me = AgentId::from("ai");
        let text = "[reply to 3 · ai recall]\nPRJ-1";
        let person = json!({"role": "user", "content": text, "attributes": {"source": "client-1"}});
        let own = json!({"role": "user", "content": text, "attributes": {"source": "ai"}});
        assert!(!own_search_reply(&me, &person));
        assert!(own_search_reply(&me, &own));
    }
}
