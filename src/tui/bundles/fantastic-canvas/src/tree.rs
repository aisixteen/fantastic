//! THE CANVAS TREE: every canvas (found by its bundle: the outermost ones, each nested one under a canvas)
//! and `new_canvas`, which nests a child canvas under the canvas that asks (moved here from
//! the host, #932).

use serde_json::{json, Map, Value};

use fantastic_host::cps::Done;
use fantastic_host::Host;

use crate::{text, HANDLER_MODULE};

fn meta(h: &Host, id: &str) -> Map<String, Value> {
    h.kernel
        .resolve_target(id)
        .map(|a| a.record().meta.clone())
        .unwrap_or_default()
}

/// Every canvas, by its bundle and its nesting (#920): the outermost canvases (no canvas holds
/// them), and each canvas nested under a canvas (`new_canvas` on it), at any depth. Sorted.
pub fn canvases(h: &Host) -> Vec<String> {
    let top = fantastic_host::find::top_canvases(&h.kernel);
    let mut out: Vec<String> = top.clone();
    let mut parents: Vec<String> = top;
    while let Some(parent) = parents.pop() {
        for a in h
            .kernel
            .agent_ids()
            .into_iter()
            .filter_map(|aid| h.kernel.resolve_target(aid.as_str()))
        {
            let r = a.record();
            if r.parent_id.as_deref() != Some(parent.as_str())
                || r.handler_module.as_deref() != Some(HANDLER_MODULE)
            {
                continue;
            }
            out.push(a.id.0.clone());
            parents.push(a.id.0.clone());
        }
    }
    out.sort();
    out
}

/// `new_canvas {name}` (`canvas.tools`, sent to the canvas `parent`): a CHILD
/// canvas `canvas_<name>` of `parent`, holding ONE line: the line follows `web_id`, so a
/// child naming its parent's web host holds `reflect` on it (its own URL, `link`). Every
/// other line is explicit: whoever makes the canvas writes the lines it should hold. The PARENT
/// sends the create AS ITSELF (`by`'s own call): its create line and its cap judge the
/// child and every line it hands out, so a canvas whose create line does not name
/// `canvas.tools` makes none. Returns its node id. A name taken anywhere is refused.
pub async fn new_canvas(
    h: &Host,
    by: &super::By,
    parent: &str,
    name: &str,
    done: Done<Result<String, String>>,
) {
    let canvas_parent = h
        .kernel
        .resolve_target(parent)
        .is_some_and(|a| a.record().handler_module.as_deref() == Some(HANDLER_MODULE));
    if !canvas_parent {
        return done(Err(text("new_canvas.no_canvas", &[("parent", parent)]))).await;
    }
    let node = format!("canvas_{name}");
    if h.kernel.exists(&node) {
        return done(Err(text("new_canvas.exists", &[("canvas", &node)]))).await;
    }
    // an asker's new canvas is checked as the asker first: its lines must create a
    // `canvas.tools` here; then the parent makes it as itself
    let asked: Map<String, Value> = [
        ("id".to_string(), json!(node)),
        ("handler_module".to_string(), json!(HANDLER_MODULE)),
        ("main".to_string(), json!(false)),
    ]
    .into_iter()
    .collect();
    if let Err(refused) =
        super::by::asker_may_create(h, by, &fantastic_kernel::AgentId::from(parent), &asked).await
    {
        return done(Err(
            fantastic_kernel::refusal::error_text(&refused).unwrap_or_else(|| "refused".into())
        ))
        .await;
    }
    let mut spec = json!({"type": "create_agent", "parent_id": parent, "id": node,
        "handler_module": HANDLER_MODULE, "main": false});
    // as its parent names them: the store its kept dialogs and document live in; what the
    // page beside it consumes (#920): the sidebar, the finder, the files; and the web host
    // that serves it (#1271)
    let pm = meta(h, parent);
    for k in [
        "memory_store_id",
        "sidebar_id",
        "programs_id",
        "files_id",
        "skin_id",
        "background_id",
        "web_id",
    ] {
        if let Some(v) = pm.get(k) {
            spec[k] = v.clone();
        }
    }
    // the line follows `web_id`: `reflect` on that host, judged by the parent's cap with the create
    if let Some(web) = pm
        .get(crate::link::WEB_FIELD)
        .and_then(Value::as_str)
        .filter(|w| !w.is_empty())
    {
        spec["can"] = json!({web: {"call": ["reflect"]}});
    }
    by.own(h, "kernel", spec, move |out| async move {
        match fantastic_kernel::refusal::error_text(&out.result) {
            Some(e) => {
                done(Err(text(
                    "new_canvas.refused",
                    &[("canvas", &node), ("why", &e)],
                )))
                .await
            }
            None => done(Ok(node)).await,
        }
    })
    .await;
}
