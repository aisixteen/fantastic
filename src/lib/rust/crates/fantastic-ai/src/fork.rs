//! `subagent`, `mark`, `fork_points` — a child made as a copy of its parent (#1196),
//! with `fork` from the first N rows of its parent (#425).
//!
//! THE PREFIX IS A COPY. Rows are never edited and the provider's prompt cache
//! compares bytes, not storage, so the fork re-appends the parent's rows under its
//! OWN key with their original ids and hits the parent's cache. The new agent is the
//! parent's card (handler, model, endpoint, system prompt, `memory_store_id`,
//! context settings, `can`, with the call's `fields` instead), made under the parent
//! as its child, or under the call's `parent_id` (beside the parent, under its own
//! parent), and checked as the asker. The store keys a row by its writer, so the
//! parent asks the store to `copy` its rows to the fork's key; the store asks the
//! kernel's generic check first (the kernel knows no rows).
//!
//! A FORK POINT IS A PASS BOUNDARY OUTSIDE A FOLD, OR A ROW DELIVERED TO THE AGENT (a reply
//! or a message, even mid-pass: the copy ends with it). `subagent {fork, at}` refuses
//! an `at` that names no row (`not_found`) and one that cuts a fold or an assistant row's pass
//! (`bad_arg`); with no `at` it copies up to the last finished pass, so a parent may
//! make one mid-pass. `mark` writes a `mark` row only where a fork would accept it, so a
//! marked point always forks.

use std::collections::HashSet;
use std::sync::Arc;

use fantastic_kernel::refusal::{bad, BAD_ARG, LOCKED, NOT_FOUND, UNKNOWN_AGENT};
use fantastic_kernel::{AgentId, Item, Kernel};
use serde_json::{json, Map, Value};

use crate::constants::{CACHE_LIFETIME_SECS, MAX_MARKS};
use crate::folds::{chains, is_fold, is_open, refs_of, row_id};
use crate::helpers::{agent_meta, now_secs};
use crate::memory::{store_of, MemoryStoreError, BOOKKEEPING, CHAT_ROLES};

/// Rows that belong to the live state of ONE agent, never to a prefix a fork
/// inherits: the pause state, the messages held for it, a late arrival, the marks
/// (each fork writes its own) and the traces (#766: a chat's trace count is its own).
const NOT_COPIED: [&str; 5] = [
    "pause",
    "held",
    "late",
    "mark",
    crate::model_format::trace::KIND,
];

fn kind_of(r: &Value) -> Option<&str> {
    r.get("kind").and_then(Value::as_str)
}

/// A refusal with its named `reason`, the `at` it judged and what to do instead.
fn refuse(verb: &str, code: &str, why: &str, hint: &str, at: Option<i64>) -> Value {
    let mut v = fantastic_kernel::refusal::refusal_hint(code, format!("{verb}: {why}"), hint);
    if let Some(at) = at {
        fantastic_kernel::refusal::with(&mut v, "at", Value::from(at));
    }
    v
}

/// A pass is running for this agent, or a message waits for its next one: its rows are
/// moving.
fn mid_pass(kernel: &Kernel, agent_id: &AgentId) -> bool {
    let st = crate::state::state_for(kernel, agent_id);
    let life = st.life.lock().expect("life poisoned");
    life.running || !life.unread.is_empty()
}

/// A conversation row: a chat message (a fold included), not bookkeeping and not
/// one of the agent's own live-state rows.
fn is_conversation(r: &Value) -> bool {
    row_id(r).is_some()
        && !kind_of(r).is_some_and(|k| BOOKKEEPING.contains(&k) || NOT_COPIED.contains(&k))
        && r.get("role")
            .and_then(Value::as_str)
            .is_some_and(|role| CHAT_ROLES.contains(&role))
}

/// Every leaf (non-fold) id under a fold, through nested folds.
fn leaves(fold: &Value, folds: &[&Value], seen: &mut HashSet<i64>, out: &mut Vec<i64>) {
    for m in refs_of(fold) {
        match folds.iter().find(|f| row_id(f) == Some(m)) {
            Some(inner) => {
                if seen.insert(m) {
                    leaves(inner, folds, seen, out);
                }
            }
            None => out.push(m),
        }
    }
}

/// Why `at` is not a fork point: the kernel refusal code it answers with, what is
/// wrong, and what to do instead.
struct NoFork {
    code: &'static str,
    why: String,
    hint: &'static str,
}

/// The rows a fork at `at` carries over, in id order — or why `at` is no fork
/// point. `rows` is the parent's WHOLE store.
fn plan(rows: &[Value], at: i64, explicit_at: bool) -> Result<Vec<Value>, NoFork> {
    let conv: Vec<&Value> = rows.iter().filter(|r| is_conversation(r)).collect();
    if !conv.iter().any(|r| row_id(r) == Some(at)) {
        return Err(NoFork {
            code: NOT_FOUND,
            why: crate::REFUSALS.render("fork.no_row", &[("at", &at.to_string())]),
            hint: crate::REFUSALS.text("fork.no_row_hint"),
        });
    }
    // Folds first: a fold whose members straddle `at` is cut, whatever else holds.
    let folds: Vec<&Value> = conv.iter().copied().filter(|r| is_fold(r)).collect();
    let mut whole: HashSet<i64> = HashSet::new();
    for f in &folds {
        let id = row_id(f).unwrap_or_default();
        let mut ls = Vec::new();
        leaves(f, &folds, &mut HashSet::from([id]), &mut ls);
        let below = ls.iter().any(|&l| l <= at);
        let above = ls.iter().any(|&l| l > at);
        if above && (below || id <= at) {
            return Err(NoFork {
                code: BAD_ARG,
                why: crate::REFUSALS.render(
                    "fork.cuts_fold",
                    &[("at", &at.to_string()), ("id", &id.to_string())],
                ),
                hint: crate::REFUSALS.text("fork.cuts_fold_hint"),
            });
        }
        if id > at && below {
            whole.insert(id);
        }
    }
    // A pass is a chain of rows linked by `parent`: `at` may not fall inside one,
    // and an open chain (a reply still owed) is not yet a pass. A fold the fork takes
    // whole sits where its members sat, so it is not a row above `at`.
    let in_chain: Vec<Value> = conv
        .iter()
        .filter(|r| !row_id(r).is_some_and(|id| whole.contains(&id)))
        .map(|r| (*r).clone())
        .collect();
    // `explicit_at`: the caller named `at`. ANY row delivered to the agent (a message or a
    // reply, role `user`) is then a fork point, mid-pass included: the copy ends with it
    // and its next pass answers it; the rows after it stay behind.
    let delivered = explicit_at
        && conv.iter().any(|r| {
            row_id(r) == Some(at) && r.get("role").and_then(Value::as_str) == Some("user")
        });
    for chain in chains(&in_chain).into_iter().filter(|_| !delivered) {
        let below = chain
            .iter()
            .any(|&i| row_id(&in_chain[i]).is_some_and(|id| id <= at));
        let above = chain
            .iter()
            .any(|&i| row_id(&in_chain[i]).is_some_and(|id| id > at));
        if below && (above || is_open(&in_chain, &chain)) {
            return Err(NoFork {
                code: BAD_ARG,
                why: crate::REFUSALS.render("fork.open_pass", &[("at", &at.to_string())]),
                hint: crate::REFUSALS.text("fork.open_pass_hint"),
            });
        }
    }
    // What the prompt is assembled from: the newest `view` row at or
    // before `at`, so the fork's prompt is the parent's for the same prefix.
    let newest = |k: &str| {
        rows.iter()
            .filter(|r| kind_of(r) == Some(k))
            .filter_map(row_id)
            .filter(|&id| id <= at)
            .max()
    };
    let view = newest("view");
    let mut out: Vec<Value> = rows
        .iter()
        .filter(|r| {
            let Some(id) = row_id(r) else { return false };
            let kind = kind_of(r);
            if whole.contains(&id) {
                return true;
            }
            if kind == Some("view") {
                return Some(id) == view;
            }
            id <= at && !kind.is_some_and(|k| NOT_COPIED.contains(&k))
        })
        .map(|r| {
            let mut m: Map<String, Value> = r.as_object().cloned().unwrap_or_default();
            m.remove("agent");
            Value::Object(m)
        })
        .collect();
    out.sort_by_key(|r| row_id(r).unwrap_or_default());
    Ok(out)
}

/// What a subagent never takes from its parent's record: who the parent is, where it
/// sits, its own lock, and a row id of its own conversation (`cache_primer_until`; a fork
/// keeps it when the copy holds that row, see [`primer_for_fork`]).
const PARENTS_ALONE: [&str; 7] = [
    "id",
    "parent_id",
    "handler_module",
    "display_name",
    "delete_lock",
    "type",
    "cache_primer_until",
];

/// A fork's `create_agent`: the parent's `cache_primer_until` added back when the copy
/// holds that row (ids are kept, so it names the same row in the child's store).
fn primer_for_fork(create: &Value, parent: &AgentId, kernel: &Kernel, at: Option<i64>) -> Value {
    let mut create = create.clone();
    let primer = agent_meta(parent, kernel)
        .get("cache_primer_until")
        .and_then(Value::as_i64);
    if let (Some(p), Some(at), Some(m)) = (primer, at, create.as_object_mut()) {
        if p <= at && !m.contains_key("cache_primer_until") {
            m.insert("cache_primer_until".to_string(), json!(p));
        }
    }
    create
}

/// A `create_agent` reply that is a refusal.
fn refused(made: &Value) -> bool {
    made.get("error").is_some_and(|e| !e.is_null())
}

/// The newest row a fork may copy up to: the end of the last finished pass outside a
/// fold. `None`: the conversation has none yet.
fn last_point(rows: &[Value]) -> Option<i64> {
    let mut ids: Vec<i64> = rows
        .iter()
        .filter(|r| is_conversation(r))
        .filter_map(row_id)
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids.into_iter()
        .rev()
        .find(|&at| plan(rows, at, false).is_ok())
}

/// `subagent {id?, name?, parent_id?, fields?, fork?, at?}`: a CHILD of this agent (or of
/// `parent_id`), made as a copy of its record and checked as the asker: the kernel judges
/// the asker's `create` line over that parent, and caps the new agent's lines by it. With
/// `fork`, this agent's rows up to `at` (or its last finished pass) are copied to it too.
/// Returns `{id}`, and `{copied, at}` with `fork`. Its calls are steps (#795): the create
/// (and its rollback) for the asker, and with `fork` the whole store's read and the copy
/// (for the asker when the child is not under this agent). A refusal before any call is
/// the reply.
pub async fn subagent(
    agent_id: &AgentId,
    args: crate::declared::Subagent,
    kernel: &Arc<Kernel>,
) -> Value {
    let verb = "subagent";
    let fork = args.fork == Some(true);
    if args.at.is_some() && !fork {
        return bad(verb, "at", crate::REFUSALS.text("subagent.at_needs_fork"));
    }
    // THE ASKER: the create (and its rollback) is sent for whoever asked
    // ([`Kernel::call_for`]), and checked as that asker.
    let Some(asker) = fantastic_kernel::Asker::current() else {
        return refuse(
            verb,
            UNKNOWN_AGENT,
            crate::REFUSALS.text("subagent.no_asker"),
            "",
            None,
        );
    };
    let create = match card(agent_id, kernel, &args) {
        Ok(c) => c,
        Err(r) => return r,
    };
    let settle = crate::steps::deferred(kernel);
    if !fork {
        let make = Item::new(AgentId::from("kernel"), create);
        crate::steps::call_for(
            kernel,
            &asker,
            make,
            settle,
            move |settle, made| async move {
                let made = made.result;
                let out = if refused(&made) {
                    made
                } else {
                    json!({"id": made.get("id").cloned().unwrap_or(Value::Null)})
                };
                settle.with(Ok::<_, MemoryStoreError>(out));
            },
        )
        .await;
        return Value::Null;
    }
    if let Err(e) = store_of(agent_id, kernel) {
        return refuse(
            verb,
            "store_refused",
            &format!("{e}"),
            crate::REFUSALS.text("subagent.fork_needs_store"),
            None,
        );
    }
    let (me, k) = (agent_id.clone(), Arc::clone(kernel));
    let want = args.at;
    crate::steps::rows(agent_id, kernel, json!({"type": "read"}), settle, move |settle, rows| async move {
        let rows = match rows {
            Ok(r) => r,
            Err(e) => return settle.with(Err::<Value, _>(e)),
        };
        let at = want.or_else(|| last_point(&rows));
        let copy = match at.map(|at| plan(&rows, at, want.is_some())) {
            Some(Ok(c)) => c,
            Some(Err(no)) => return settle.with(Ok::<_, MemoryStoreError>(refuse(verb, no.code, &no.why, no.hint, at))),
            None => Vec::new(),
        };
        let make = Item::new(AgentId::from("kernel"), primer_for_fork(&create, &me, &k, at));
        let (me2, k2) = (me.clone(), Arc::clone(&k));
        crate::steps::call_for(&k, &asker.clone(), make, settle, move |settle, made| async move {
            let made = made.result;
            if refused(&made) {
                return settle.with(Ok::<_, MemoryStoreError>(made));
            }
            let new_id = AgentId::from(made.get("id").and_then(Value::as_str).unwrap_or_default());
            let n = copy.len();
            let done = json!({"id": new_id.0, "copied": n, "at": at});
            if n == 0 {
                return settle.with(Ok::<_, MemoryStoreError>(done));
            }
            // THE COPY: ONE `copy` on the store of the planned rows from this agent's key
            // to the child's, ids kept, all or nothing. The store asks the kernel whether
            // the caller holds this agent's tree and create or update over the child. Made
            // under this agent, the child is in its tree: the copy is sent as this agent.
            // Made elsewhere (`parent_id`), it is sent for the asker, whose create line over
            // that parent was judged. A refusal deletes the half-made agent, as the asker,
            // and the subagent is refused.
            let ids: Vec<i64> = copy.iter().filter_map(row_id).collect();
            let payload = json!({"type": "copy", "from": me2.as_str(), "to": new_id.as_str(), "ids": ids});
            let under_me = k2.resolve_target(new_id.as_str()).and_then(|r| r.parent_id.clone()).as_ref() == Some(&me2);
            let by = (!under_me).then(|| asker.clone());
            let k3 = Arc::clone(&k2);
            // the copied rows keep their older ids: those of an agent deleted under this id go
            // first, or theirs would go with them (#1356)
            let purged = crate::memory::purging(&new_id, &k2);
            let copied = async move {
                crate::steps::store_as(&me2, &k2, by.as_ref(), payload, settle, move |settle, wrote| async move {
                    let Err(e) = wrote else {
                        // a page that read the child meanwhile left a head without them (#1356)
                        crate::memory::forget_head(&new_id, &k3);
                        return settle.with(Ok::<_, MemoryStoreError>(done));
                    };
                    let refused = refuse(
                        verb,
                        "store_refused",
                        &crate::REFUSALS.render("fork.copy_refused", &[("e", &e.to_string())]),
                        crate::REFUSALS.text("fork.copy_refused_hint"),
                        at,
                    );
                    let undo = Item::new(AgentId::from("kernel"), json!({"type": "delete_agent", "id": new_id.0}));
                    crate::steps::call_for(&k3, &asker, undo, settle, move |settle, _| async move {
                        settle.with(Ok::<_, MemoryStoreError>(refused));
                    })
                    .await;
                })
                .await;
            };
            crate::steps::once_purged(purged, Box::pin(copied)).await;
        })
        .await;
    })
    .await;
    Value::Null
}

/// THE CARD of a subagent: the `create_agent` that makes it, or the reply that refuses
/// it. The call's `fields` win, then (another bundle named) that bundle's record, then
/// the record of this agent (`agent_id`, the source): of another compiled bundle, only the
/// fields that bundle's record declares. Its `can`: the source's lines, the
/// bundle's over them, and `send` on the child's own parent (`$parent`: the source, or
/// `parent_id`) unless the bundle names that line.
fn card(
    agent_id: &AgentId,
    kernel: &Arc<Kernel>,
    args: &crate::declared::Subagent,
) -> Result<Value, Value> {
    let verb = "subagent";
    let Some(parent) = kernel.resolve_target(agent_id.as_str()) else {
        return Err(refuse(
            verb,
            UNKNOWN_AGENT,
            crate::REFUSALS.text("fork.agent_gone"),
            "",
            None,
        ));
    };
    let Some(mine) = parent.handler_module.clone() else {
        return Err(refuse(
            verb,
            UNKNOWN_AGENT,
            crate::REFUSALS.text("fork.no_bundle"),
            "",
            None,
        ));
    };
    let mut fields = args.fields.clone().unwrap_or_default();
    let hm = match fields.remove("handler_module") {
        None => mine.clone(),
        Some(Value::String(h)) if !h.trim().is_empty() => h,
        Some(_) => {
            return Err(bad(
                verb,
                "fields.handler_module",
                crate::REFUSALS.text("subagent.handler_module"),
            ))
        }
    };
    let mut meta = crate::helpers::record_meta(agent_id, kernel);
    for k in PARENTS_ALONE {
        meta.remove(k);
    }
    // the parent's `$parent` names ITS parent: never the child's
    let mut can: Map<String, Value> = match meta.remove("can") {
        Some(Value::Object(c)) => c,
        _ => Map::new(),
    };
    can.remove("$parent");
    if hm != mine {
        let declared = kernel.bundles.defaults(&hm);
        meta.retain(|k, _| !declared.contains_key(k));
        // another compiled bundle's record: only the fields it declares are copied to it
        if kernel.bundles.base_of(&hm) != kernel.bundles.base_of(&mine) {
            if let Some(b) = kernel.bundles.get(&hm) {
                let has = |d: &fantastic_kernel::RecordDecl, k: &str| {
                    d.schema().get("properties").is_some_and(|p| p.get(k).is_some())
                };
                meta.retain(|k, _| {
                    has(&fantastic_kernel::declared::record::RECORD, k) || has(b.record(), k)
                });
            }
        }
        if let Some(Value::Object(theirs)) = declared.get("can") {
            for (target, line) in theirs {
                can.insert(target.clone(), line.clone());
            }
        }
    }
    can.entry("$parent")
        .or_insert_with(|| json!({"call": ["send"]}));
    meta.insert("can".to_string(), Value::Object(can));
    // The fields first, then the verb and its place: a field can never change which verb
    // is called or where the child goes.
    for (k, v) in fields {
        meta.insert(k, v);
    }
    if let Some(name) = &args.name {
        meta.insert("display_name".to_string(), json!(name));
    }
    let mut create = meta;
    create.insert("type".to_string(), json!("create_agent"));
    create.insert("handler_module".to_string(), json!(hm));
    // THE PLACE: under this agent, or under `parent_id` (the kernel judges the asker's
    // `create` line over it and caps the child's lines by it).
    let place = args
        .parent_id
        .clone()
        .unwrap_or_else(|| parent.id.0.clone());
    create.insert("parent_id".to_string(), json!(place));
    match &args.id {
        Some(id) => create.insert("id".to_string(), json!(id)),
        None => create.shift_remove("id"),
    };
    Ok(Value::Object(create))
}

/// `mark {label, note?, version?}`: mark this agent's own history at a pass
/// boundary, outside any fold — a point `fork` always accepts. Keeps the last
/// [`MAX_MARKS`]. Returns `{marked, at, label}`. The store read, the mark's append and
/// the prune of older marks are steps (#795).
pub async fn mark(agent_id: &AgentId, args: &crate::declared::Mark, kernel: &Arc<Kernel>) -> Value {
    let verb = "mark";
    if args.label.trim().is_empty() {
        return bad(verb, "label", crate::REFUSALS.text("mark.label"));
    }
    let label = args.label.clone();
    let (note, version) = (args.note.clone(), args.version.clone());
    let busy = refuse(
        verb,
        LOCKED,
        &crate::REFUSALS.render("mark.running", &[("agent_id", &agent_id.to_string())]),
        crate::REFUSALS.text("mark.running_hint"),
        None,
    );
    if mid_pass(kernel, agent_id) {
        return busy;
    }
    let settle = crate::steps::deferred(kernel);
    let (me, k) = (agent_id.clone(), Arc::clone(kernel));
    crate::steps::rows(
        agent_id,
        kernel,
        json!({"type": "read"}),
        settle,
        move |settle, rows| async move {
            let rows = match rows {
                Ok(r) => r,
                Err(e) => return settle.with(Err::<Value, _>(e)),
            };
            let Some(at) = rows
                .iter()
                .filter(|r| is_conversation(r))
                .filter_map(row_id)
                .max()
            else {
                return settle.with(Ok::<_, MemoryStoreError>(refuse(
                    verb,
                    NOT_FOUND,
                    crate::REFUSALS.text("mark.empty"),
                    crate::REFUSALS.text("mark.empty_hint"),
                    None,
                )));
            };
            if let Err(no) = plan(&rows, at, false) {
                return settle.with(Ok::<_, MemoryStoreError>(refuse(
                    verb,
                    BAD_ARG,
                    &no.why,
                    crate::REFUSALS.text("mark.ended_hint"),
                    Some(at),
                )));
            }
            let row =
                json!({"kind": "mark", "label": label, "note": note, "version": version, "at": at});
            let (me2, k2) = (me.clone(), Arc::clone(&k));
            crate::steps::append(&me, &k, &[row], settle, move |settle, ids| async move {
                let ids = match ids {
                    Ok(i) => i,
                    Err(e) => return settle.with(Err::<Value, _>(e)),
                };
                let marked = ids.first().copied().unwrap_or_default();
                let done = json!({"marked": marked, "at": at, "label": label});
                // THE LAST N: older marks go in the same step.
                let mut marks: Vec<i64> = rows
                    .iter()
                    .filter(|r| kind_of(r) == Some("mark"))
                    .filter_map(row_id)
                    .collect();
                marks.push(marked);
                if marks.len() <= MAX_MARKS {
                    return settle.with(Ok::<_, MemoryStoreError>(done));
                }
                let doomed: Vec<i64> = marks[..marks.len() - MAX_MARKS].to_vec();
                let (me3, k3) = (me2.clone(), Arc::clone(&k2));
                let prune = json!({"type": "prune", "ids": doomed});
                crate::steps::store(
                    &me2,
                    &k2,
                    prune,
                    None,
                    settle,
                    move |settle, r| async move {
                        // The head cache holds what the store just dropped: read it afresh.
                        if r.is_ok() {
                            crate::memory::forget_head(&me3, &k3);
                        }
                        settle.with(r.map(|_| done));
                    },
                )
                .await;
            })
            .await;
        },
    )
    .await;
    Value::Null
}

/// `fork_points {filter?}`: THIS agent's marks, `{agent, at, label, note, version,
/// rows_after, model, warm}` each. `filter` is `{label?, version?}` (a substring of
/// the label, the exact version). Returns `{points}`. The store read is a step (#795).
pub(crate) async fn fork_points(
    agent_id: &AgentId,
    args: crate::declared::ForkPoints,
    kernel: &Arc<Kernel>,
    settle: crate::steps::Settle,
) {
    let (me, k) = (agent_id.clone(), Arc::clone(kernel));
    crate::steps::rows(
        agent_id,
        kernel,
        json!({"type": "read"}),
        (args, settle),
        move |(args, settle), rows| async move {
            settle.with(rows.map(|rows| points(&me, &k, &args, &rows)));
        },
    )
    .await;
}

/// The `fork_points` reply over the whole store's `rows`.
fn points(
    agent_id: &AgentId,
    kernel: &Kernel,
    args: &crate::declared::ForkPoints,
    rows: &[Value],
) -> Value {
    let want_label = args.filter.as_ref().and_then(|f| f.label.as_deref());
    let want_version = args.filter.as_ref().and_then(|f| f.version.as_deref());
    let model = crate::helpers::record_meta(agent_id, kernel)
        .get("model")
        .cloned()
        .unwrap_or(Value::Null);
    let warm = crate::state::state_for(kernel, agent_id)
        .last_send_secs
        .lock()
        .expect("last_send poisoned")
        .is_some_and(|t| now_secs() - t < CACHE_LIFETIME_SECS);
    let points: Vec<Value> = rows
        .iter()
        .filter(|r| kind_of(r) == Some("mark"))
        .filter(|m| {
            let label = m.get("label").and_then(Value::as_str).unwrap_or("");
            let version = m.get("version").and_then(Value::as_str);
            want_label.is_none_or(|w| label.contains(w))
                && want_version.is_none_or(|w| version == Some(w))
        })
        .map(|m| {
            let at = m.get("at").and_then(Value::as_i64).unwrap_or_default();
            let after = rows
                .iter()
                .filter(|r| is_conversation(r))
                .filter(|r| row_id(r).is_some_and(|id| id > at))
                .count();
            json!({
                "agent": agent_id.as_str(),
                "at": at,
                "label": m.get("label").cloned().unwrap_or(Value::Null),
                "note": m.get("note").cloned().unwrap_or(Value::Null),
                "version": m.get("version").cloned().unwrap_or(Value::Null),
                "rows_after": after,
                "model": model,
                "warm": warm,
            })
        })
        .collect();
    json!({"points": points})
}
