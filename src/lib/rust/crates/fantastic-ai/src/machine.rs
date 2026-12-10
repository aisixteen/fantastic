//! THE CONTEXT MACHINE'S RULES (#868, #916), gathered here so far: what a stored row is to
//! the machine (row state: `NOT_ARRIVALS`, `PASS_ENDS`, `is_task_root`), which rows a fold
//! may not span (`is_boundary`) and the order a view lists its rows in (recall order:
//! `listed_entries`, `render_history`, `standing`, `recalls_first`). `assembly`, `life` and
//! `retrieval` call these rules and re-export what they exported before.
//!
//! Not here yet: what a compaction writes (`projection::context_notice`, the image anchors of
//! `projection`) and the form an image row takes in a request (`images::Form`, `fits`,
//! `render`); they stay in their modules.

use crate::folds::row_content;
use crate::history_view::parse_reply_tag;
use serde_json::{Map, Value};
use std::collections::HashMap;

// ─── recall order: the rows a view lists, in the order a request carries them ─────────

/// One entry of the persisted view array, resolved against the store: the row's
/// index and the resolution it is shown at.
pub struct ViewEntry {
    /// Index of the row in the store.
    pub idx: usize,
    /// The resolution the row is shown at.
    pub res: String,
}

/// One message of the history part of the model view: the store row's index, the
/// resolution it is shown at, and the message the provider receives for it.
pub struct Rendered {
    /// Index of the row in the store.
    pub idx: usize,
    /// The resolution the row is shown at.
    pub res: String,
    /// The message the provider receives for the row.
    pub msg: Value,
}

/// The persisted view array's entries that name a row the store still has, in
/// array order. `None` when there is no usable array: none, an empty one, or a
/// stale one that names a row the store no longer has.
pub fn listed_entries(
    store: &[Value],
    view: Option<&Map<String, Value>>,
) -> Option<Vec<ViewEntry>> {
    let idx: HashMap<i64, usize> = store
        .iter()
        .enumerate()
        .filter_map(|(i, r)| r.get("id").and_then(Value::as_i64).map(|id| (id, i)))
        .collect();
    let ids = view?.get("ids")?.as_array()?;
    let mut out = Vec::with_capacity(ids.len());
    for e in ids {
        let id = e.get("id")?.as_i64()?;
        // a stale array names a row this store no longer has
        let &idx = idx.get(&id)?;
        out.push(ViewEntry {
            idx,
            res: e
                .get("res")
                .and_then(Value::as_str)
                .unwrap_or("full")
                .to_string(),
        });
    }
    (!out.is_empty()).then_some(out)
}

/// The history part of the model view (no system block, no user message), as
/// `assemble_messages` sends it: the listed entries each at its recorded
/// resolution, then every row after the newest of them as stored; with no listed
/// array, the whole store as stored. Shared with `context_fold`, which persists
/// exactly what this renders. A `context_clear` starts a new thread, and the old
/// rows leave the view with it.
pub fn render_history(store: &[Value], listed: Option<&[ViewEntry]>) -> Vec<Rendered> {
    let Some(entries) = listed else {
        return rows_from(store, 0);
    };
    let mut out: Vec<Rendered> = entries
        .iter()
        .map(|e| Rendered {
            idx: e.idx,
            res: e.res.clone(),
            msg: crate::view::apply_res(&store[e.idx], &e.res),
        })
        .collect();
    // THE NEWEST ROW THE VIEW KEPT is the newest of the ORIGINAL rows it lists: the notice, the
    // recall row and the fold rows a projection wrote were appended after everything stored then, so a
    // message stored while its summary was asked sits before them and is no row the view
    // dropped. Every row after that newest and not listed follows the listed ones.
    let view_made = |i: usize| matches!(store[i].get("kind").and_then(Value::as_str), Some("compaction" | "fold" | "recall"));
    // a listed fold stands for its members: they are no rows the view dropped either
    let by_id: HashMap<i64, usize> = store
        .iter()
        .enumerate()
        .filter_map(|(i, r)| r.get("id").and_then(Value::as_i64).map(|id| (id, i)))
        .collect();
    let members = entries
        .iter()
        .filter_map(|e| store[e.idx].get("refs").and_then(Value::as_array))
        .flatten()
        .filter_map(|id| by_id.get(&id.as_i64()?).copied());
    let newest = entries
        .iter()
        .filter(|e| !view_made(e.idx))
        .map(|e| e.idx)
        .chain(members)
        .max()
        .or_else(|| entries.iter().map(|e| e.idx).max())
        .unwrap_or(0);
    let listed: std::collections::HashSet<usize> = entries.iter().map(|e| e.idx).collect();
    out.extend(rows_from(store, newest + 1).into_iter().filter(|r| !listed.contains(&r.idx)));
    out
}

/// The rows of `store` from `from` on, each with its store index, as stored.
fn rows_from(store: &[Value], from: usize) -> Vec<Rendered> {
    store
        .iter()
        .enumerate()
        .skip(from)
        .map(|(idx, row)| Rendered {
            idx,
            res: crate::view::res_of(row).to_string(),
            msg: row.clone(),
        })
        .collect()
}

// ─── row state: what a stored row is to the machine ──────────────────────────────────

/// The kinds of a stored user row that are not a message to read: a late reply, the
/// harness's own records of a pass that ended, the pause rows, a fold's summary and a
/// recall's rebuilt context (the agent's own memory work).
pub(crate) const NOT_ARRIVALS: [&str; 7] = ["late", "withdrawn", "held", "pause", "resume", "fold", "recall"];
/// The kinds of a user row that close a pass: the pass that read the rows before it
/// ended there.
pub(crate) const PASS_ENDS: [&str; 2] = ["error", "stopped"];

/// A task root: a user message with no parent, of plain kind (none, `""` or `"user"`),
/// that is not a reply. A person or a peer sent it, and it sets or changes the task.
pub(crate) fn is_task_root(r: &Value) -> bool {
    r.get("role").and_then(Value::as_str) == Some("user")
        && r.get("parent").is_none_or(Value::is_null)
        // `r.get("kind") in (None, "", "user")` — EXACTLY those three.
        && match r.get("kind") {
            None | Some(Value::Null) => true,
            Some(Value::String(k)) => k.is_empty() || k == "user",
            Some(_) => false,
        }
        && parse_reply_tag(row_content(r)).is_none()
}

// ─── fold: the rows a span may not cross ───────────────────────────────────────────

/// A fold or a clear: the rows a span may not cross.
pub(crate) fn is_boundary(row: &Value) -> bool {
    crate::folds::is_fold(row) || row.get("kind").and_then(Value::as_str) == Some("clear")
}

// ─── recall order: the standing rows and the recall rows first ─────────────────────

/// The share of the recall's target that the standing rows may take before the
/// newest-first fill (#218).
pub(crate) const PIN_SHARE: f64 = 0.5;

fn push_new(out: &mut Vec<usize>, i: usize) {
    if i != 0 && !out.contains(&i) {
        out.push(i);
    }
}

/// The rows of a rebuilt view kept before anything else (#218), in priority order,
/// unique, never `0` (the goal message is always kept): the FIRST task root (the message
/// that set this thread's task), the LAST task root (the live one), the newest fold,
/// then every other task root, newest first.
pub(crate) fn standing(view: &[Value]) -> Vec<usize> {
    let roots: Vec<usize> = (1..view.len())
        .filter(|&i| is_task_root(&view[i]))
        .collect();
    let mut out = Vec::new();
    if let Some(&first) = roots.first() {
        push_new(&mut out, first);
    }
    if let Some(&last) = roots.last() {
        push_new(&mut out, last);
    }
    if let Some(i) = (1..view.len())
        .rev()
        .find(|&i| crate::folds::is_fold(&view[i]))
    {
        push_new(&mut out, i);
    }
    for &i in roots.iter().rev() {
        push_new(&mut out, i);
    }
    out
}

/// THE RECALL ROWS COME FIRST in the span of messages between two answers (#868, owner
/// 2026-12-07: the order is written once, here, never re-sorted per request): a `recall`
/// row is stored after the messages its pass reads, and the view lists it before them, so a
/// request ends with the messages and its prefix stays the same from pass to pass.
pub(crate) fn recalls_first(rows: Vec<Value>) -> Vec<Value> {
    let is_recall = |r: &Value| r.get("kind").and_then(Value::as_str) == Some("recall");
    let mut out = Vec::with_capacity(rows.len());
    let mut span: Vec<Value> = Vec::new();
    let flush = |span: &mut Vec<Value>, out: &mut Vec<Value>| {
        let (recalls, rest): (Vec<Value>, Vec<Value>) = std::mem::take(span).into_iter().partition(is_recall);
        out.extend(recalls);
        out.extend(rest);
    };
    for r in rows {
        if r.get("role").and_then(Value::as_str) == Some("assistant") {
            flush(&mut span, &mut out);
            out.push(r);
        } else {
            span.push(r);
        }
    }
    flush(&mut span, &mut out);
    out
}
