//! THE RESET BETWEEN THE CASES OF A GROUP (#925): what one case made or changed is put back
//! through calls (the canvas's own verbs) and the page's own storage, never by a host restart
//! or a relaunch, so the next case starts as if the launch were its own.
//!
//! * [`children`] — the ids of the agents on a canvas now (its `state`);
//! * [`delete_new`] — every child of a canvas that a set taken before the case does not hold
//!   (the agents the page made itself: a double-click, a drop, ids the page picks), newest first;
//! * [`delete_made`] — what a case's `create` and `new_canvas` calls made, last made first;
//! * [`clear_page`] — the case's page closed, its origin's localStorage cleared first (the view
//!   chosen, the column tree, the dock tabs), so the next case opens a fresh page;
//! * [`hide_except`] — a case's own cells shown and every other cell of the canvas hidden: cells
//!   seeded at the same rect overlap, and a real click must hit the case's own;
//! * [`create`], [`create_panel`] — a cell made as the page makes one (the canvas's own `create`,
//!   no restart; a panel with its two agents, the kernel's), named for [`delete_made`].

use super::rig::{split_place, Rig, RigPage};
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;

/// `canvas`'s `state`, a refusal an error.
async fn state(rig: &Rig, canvas: &str) -> crate::Result<Value> {
    let st = rig.canvas_state(canvas).await?;
    if let Some(e) = st.get("error") {
        return Err(format!("{canvas} state: {e}").into());
    }
    Ok(st)
}

/// The ids of a canvas `state`'s cells, in the canvas's order (the first made first).
#[must_use]
pub fn cell_ids(state: &Value) -> Vec<String> {
    state["cells"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c["id"].as_str().map(str::to_string))
        .collect()
}

/// The ids of `order` (the first made first) that `before` does not hold, newest first.
#[must_use]
pub fn newest_first(order: &[String], before: &BTreeSet<String>) -> Vec<String> {
    order
        .iter()
        .rev()
        .filter(|id| !before.contains(*id))
        .cloned()
        .collect()
}

/// The `hide` and `show` calls that leave exactly `keep` shown among a canvas `state`'s cells:
/// only the cells whose flag differs, in the canvas's order.
#[must_use]
pub fn flips(state: &Value, keep: &[&str]) -> Vec<(String, &'static str)> {
    state["cells"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| {
            let id = c["id"].as_str()?;
            let hidden = c["place"]["hidden"] == json!(true);
            match (keep.contains(&id), hidden) {
                (true, true) => Some((id.to_string(), "show")),
                (false, false) => Some((id.to_string(), "hide")),
                _ => None,
            }
        })
        .collect()
}

/// The ids of the agents on `canvas` now.
///
/// # Errors
/// The `state` call failed or was refused.
pub async fn children(rig: &Rig, canvas: &str) -> crate::Result<BTreeSet<String>> {
    Ok(cell_ids(&state(rig, canvas).await?).into_iter().collect())
}

/// One `delete` of `id` through `holder` (the agent it was made under), as the page asks it.
async fn delete(rig: &Rig, canvas: &str, holder: &str, id: &str) -> crate::Result<()> {
    let gone = rig
        .page_call(canvas, holder, json!({"type": "delete", "id": id}))
        .await?;
    if let Some(e) = gone.get("error") {
        return Err(format!("delete {id}: {e}").into());
    }
    Ok(())
}

/// Delete every child of `canvas` that `before` (its [`children`] taken before the case) does
/// not hold, through `holder`, newest first. The ids deleted.
///
/// # Errors
/// The `state` call failed, or a delete was refused.
pub async fn delete_new(
    rig: &Rig,
    canvas: &str,
    holder: &str,
    before: &BTreeSet<String>,
) -> crate::Result<Vec<String>> {
    let ids = newest_first(&cell_ids(&state(rig, canvas).await?), before);
    for id in &ids {
        delete(rig, canvas, holder, id).await?;
    }
    Ok(ids)
}

/// Delete what a case's calls made, each `(canvas, the agent that holds it, its id)` in the
/// order made: last made first, so an agent made on a new canvas goes before that canvas does.
///
/// # Errors
/// A delete was refused.
pub async fn delete_made(rig: &Rig, made: Vec<(String, String, String)>) -> crate::Result<()> {
    for (canvas, holder, id) in made.into_iter().rev() {
        delete(rig, &canvas, &holder, &id).await?;
    }
    Ok(())
}

/// Close the case's page `rp`, its origin's localStorage cleared first: the next case's page
/// starts with none of what this one kept (the rig's view is set again at its first script).
/// The page is closed even when the clear fails.
///
/// # Errors
/// The clear failed, or as [`Rig::close_page`].
pub async fn clear_page(rig: &mut Rig, rp: RigPage) -> crate::Result<()> {
    let cleared = rp.js("(localStorage.clear(), true)").await;
    rig.close_page(rp).await?;
    cleared.map(|_| ())
}

/// Show every cell of `canvas` that `keep` names and hide every other one (the canvas's own
/// `show` and `hide`, as the frame's controls make them), calling only for the cells whose
/// flag differs.
///
/// # Errors
/// `keep` names an agent that is no cell of `canvas`, the `state` call failed, or a `hide` or
/// `show` was refused.
pub async fn hide_except(rig: &Rig, canvas: &str, keep: &[&str]) -> crate::Result<()> {
    let st = state(rig, canvas).await?;
    let ids = cell_ids(&st);
    if let Some(k) = keep.iter().find(|k| !ids.iter().any(|i| i == *k)) {
        return Err(format!("hide_except: {k} is no cell of {canvas}").into());
    }
    for (id, verb) in flips(&st, keep) {
        let r = rig
            .page_call(canvas, canvas, json!({"type": verb, "id": id}))
            .await?;
        if let Some(e) = r.get("error") {
            return Err(format!("{canvas} {verb} {id}: {e}").into());
        }
    }
    Ok(())
}

/// Make `rec` a child of `canvas` as the page makes a cell: the canvas's own `create`, the
/// record's place keys (`x`, `y`, `w`, `h`, see [`split_place`]) the create's `meta`. The agent
/// made, as (canvas, the agent that holds it, its id): a case's `made`, for [`delete_made`].
///
/// # Errors
/// The record names no id, or the create was refused.
pub async fn create(
    rig: &Rig,
    canvas: &str,
    rec: &Value,
) -> crate::Result<(String, String, String)> {
    let (fields, meta) = split_place(rec);
    let id = fields
        .get("id")
        .and_then(Value::as_str)
        .ok_or("a made cell names its id")?
        .to_string();
    let made = ask(rig, canvas, fields, meta).await?;
    if let Some(e) = made.get("error") {
        return Err(format!("{canvas} create {id}: {e}").into());
    }
    Ok((canvas.to_string(), canvas.to_string(), id))
}

/// The page's create of one cell, its answer: the canvas's own `create`, or, for a record with
/// the agents made with it (`agents`: a panel's exec agent and file agent), the kernel's
/// `create_agent`, for the canvas's makes one agent.
async fn ask(
    rig: &Rig,
    canvas: &str,
    mut fields: Map<String, Value>,
    meta: Option<Value>,
) -> crate::Result<Value> {
    let (target, mut p) = if fields.contains_key("agents") {
        fields.insert("type".into(), json!("create_agent"));
        fields.insert("parent_id".into(), json!(canvas));
        ("kernel", Value::Object(fields))
    } else {
        (canvas, json!({"type": "create", "record": fields}))
    };
    if let Some(m) = meta {
        p["meta"] = m;
    }
    rig.page_call(canvas, target, p).await
}

/// Make panel `id` live on `canvas`, as its page ([`ask`]), with its exec agent and its file
/// agent: the record [`Rig::panel_record`] writes (its program folder too), `rect` (`[x, y, w, h]`) its
/// meta. The create's answer (a refusal is data). A made panel is named in `made` as
/// (canvas, holder, id), for the group's reset to delete.
///
/// # Errors
/// A program file cannot be written, or as [`Rig::page_call`].
#[allow(clippy::too_many_arguments)]
pub async fn create_panel(
    rig: &Rig,
    made: &mut Vec<(String, String, String)>,
    canvas: &str,
    id: &str,
    name: &str,
    rect: [i64; 4],
    renderer_js: &str,
    verbs_yaml: &str,
    program_py: &str,
    web: &Value,
) -> crate::Result<Value> {
    let rec = rig.panel_record(id, name, renderer_js, verbs_yaml, program_py, web)?;
    let [x, y, w, h] = rect;
    let fields = rec.as_object().cloned().unwrap_or_default();
    let meta = json!({"x": x, "y": y, "w": w, "h": h});
    let reply = ask(rig, canvas, fields, Some(meta)).await?;
    if reply.get("error").is_none() {
        made.push((canvas.to_string(), canvas.to_string(), id.to_string()));
    }
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state_of(cells: &[(&str, bool)]) -> Value {
        json!({"cells": cells.iter().map(|(id, hidden)| json!({"id": id, "place": {"x": 0, "hidden": hidden}})).collect::<Vec<_>>()})
    }

    #[test]
    fn the_new_children_go_newest_first() {
        let st = state_of(&[("garage", true), ("a", false), ("b", false), ("c", false)]);
        let before: BTreeSet<String> = ["garage", "a"].iter().map(|s| (*s).to_string()).collect();
        assert_eq!(cell_ids(&st), ["garage", "a", "b", "c"]);
        assert_eq!(newest_first(&cell_ids(&st), &before), ["c", "b"]);
        assert!(newest_first(&cell_ids(&st), &cell_ids(&st).into_iter().collect()).is_empty());
    }

    #[test]
    fn only_the_cells_whose_flag_differs_are_flipped() {
        let st = state_of(&[("garage", true), ("a", false), ("b", true), ("c", false)]);
        assert_eq!(
            flips(&st, &["b", "c"]),
            [("a".to_string(), "hide"), ("b".to_string(), "show")]
        );
        assert!(flips(&st, &["a", "c"]).is_empty());
    }
}
