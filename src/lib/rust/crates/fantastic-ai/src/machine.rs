//! THE CONTEXT MACHINE'S RULES (#868, #916), in one place: what a stored row is to the
//! machine (row state), which rows a fold may span, what a compaction writes, the order a
//! view lists its rows in (recall order) and the form an image row takes in a request.
//! The steps that read and write the store (assembly, projection, life, retrieval, route,
//! images) call these rules; none of them is restated there.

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
