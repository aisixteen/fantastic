//! THE CANVAS TREE: every canvas (the main one under `user`, each nested one under a canvas)
//! and `new_canvas`, which nests a child canvas under the canvas that asks (moved here from
//! the host, #932).

use serde_json::{json, Map, Value};

use fantastic_host::cps::Done;
use fantastic_host::Host;

use crate::HANDLER_MODULE;

fn meta(h: &Host, id: &str) -> Map<String, Value> {
    h.kernel.resolve_target(id)
        .map(|a| a.record().meta.clone())
        .unwrap_or_default()
}

/// THE LINES A CHILD CANVAS `node` OF `parent` HOLDS, written by its creator in the create
/// spec: the parent's own CREATE line, keyed to `node` (its own subtree), and nothing
/// else. No other line of the parent is copied.
#[must_use]
pub fn child_canvas_lines(parent_can: &Value, parent: &str, node: &str) -> Value {
    let mut out = Map::new();
    if let Some(create) = parent_can.get(parent).and_then(|l| l.get("create")) {
        out.insert(node.to_string(), json!({"create": create}));
    }
    Value::Object(out)
}

/// Every canvas: each canvas under the person the root names (`person_id`), and each
/// canvas nested under a canvas (`new_canvas` on it), at any depth. Sorted; none when the
/// root names no person.
pub fn canvases(h: &Host) -> Vec<String> {
    let mut out = Vec::new();
    let mut parents: Vec<String> = h.root_id(fantastic_host::ids::PERSON).into_iter().collect();
    while let Some(parent) = parents.pop() {
        for a in h.kernel.agent_ids().into_iter().filter_map(|aid| h.kernel.resolve_target(aid.as_str())) {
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
/// canvas `canvas_<name>` of `parent`, holding [`child_canvas_lines`]. The PARENT
/// sends the create AS ITSELF (`by`'s own call): its create line and its cap judge the
/// child and every line it hands out, so a canvas whose create line does not name
/// `canvas.tools` makes none. Returns its node id. A name taken anywhere is refused.
pub async fn new_canvas(h: &Host, by: &fantastic_setup::ai::By, parent: &str, name: &str, done: Done<Result<String, String>>) {
    let canvas_parent = h
        .kernel
        .resolve_target(parent)
        .is_some_and(|a| a.record().handler_module.as_deref() == Some(HANDLER_MODULE));
    if !canvas_parent {
        return done(Err(format!("new_canvas: `{parent}` is not a canvas"))).await;
    }
    let node = format!("canvas_{name}");
    if h.kernel.exists(&node) {
        return done(Err(format!("a canvas `{node}` already exists"))).await;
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
    if let Err(refused) = fantastic_setup::ai::asker_may_create(h, by, &fantastic_kernel::AgentId::from(parent), &asked).await {
        return done(Err(fantastic_kernel::refusal::error_text(&refused).unwrap_or_else(|| "refused".into()))).await;
    }
    // a line on the new canvas itself names an id that is not there yet, so no writer holds
    // it at the create (non-elevating: the writer must hold every line it hands out): the
    // create is made bare, and its one line is written when the parent's create line
    // selects the new canvas.
    let can = child_canvas_lines(meta(h, parent).get("can").unwrap_or(&Value::Null), parent, &node);
    let mut spec = json!({"type": "create_agent", "parent_id": parent, "id": node,
        "handler_module": HANDLER_MODULE, "main": false});
    // what its chats are given, as its parent names it: their store, system block and person
    let pm = meta(h, parent);
    for k in ["memory_store_id", "file_bridge_id", "system_prompt_file", "person_id"] {
        if let Some(v) = pm.get(k) {
            spec[k] = v.clone();
        }
    }
    let (h2, by2) = (h.clone(), by.clone());
    by.own(h, "kernel", spec, move |out| async move {
        if let Some(e) = fantastic_kernel::refusal::error_text(&out.result) {
            return done(Err(format!("could not create `{node}`: {e}"))).await;
        }
        let lines = json!({"type": "update_agent", "id": node, "can": can});
        let (h3, by3) = (h2.clone(), by2.clone());
        by2.own(&h2, "kernel", lines, move |out| async move {
            let Some(e) = fantastic_kernel::refusal::error_text(&out.result) else {
                return done(Ok(node)).await;
            };
            // ALL OR NOTHING: a canvas without its line is not left standing (a retry
            // would hit "already exists"); the parent made it, the parent deletes it
            let refused = format!("could not give `{node}` its line: {e}");
            let gone = json!({"type": "delete_agent", "id": node});
            by3.own(&h3, "kernel", gone, move |out| async move {
                done(Err(match fantastic_kernel::refusal::error_text(&out.result) {
                    Some(d) => format!("{refused}; and it could not be deleted: {d}"),
                    None => refused,
                }))
                .await;
            })
            .await;
        })
        .await;
    })
    .await;
}

