//! A PANEL THE PAGE MAKES (#925, the Renderers group's lane): a py_agent panel made live on a
//! canvas by the canvas's own `create`, as the page makes a cell, instead of [`Rig::panel`]'s
//! record written with the host stopped (a restart). The page's leg creates `py_agent.tools`
//! with no `can` field, so a panel with no lines of its own is made this way; one with lines is
//! seeded at the group's launch.

use super::rig::Rig;
use serde_json::{json, Value};

/// Make panel `id` live on `canvas` (the canvas's `create`, as the page makes a cell): the
/// record [`Rig::panel_record`] writes (its program folder too), `rect` (`[x, y, w, h]`) its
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
    let reply = rig
        .page_call(
            canvas,
            canvas,
            json!({"type": "create", "record": rec, "meta": {"x": x, "y": y, "w": w, "h": h}}),
        )
        .await?;
    if reply.get("error").is_none() {
        made.push((canvas.to_string(), canvas.to_string(), id.to_string()));
    }
    Ok(reply)
}
