//! THE VIEW GROUP (`view_group`, #1099): a cell on the canvas that shows several agents' views
//! side by side or in tabs. Its record has one field, `layout`, a tree of `leaf {id}`,
//! `tabs {active, items}` and `split {dir, sizes, items}` ([`layout`]). THE AGENTS ARE NOT MOVED:
//! the tree only names ids, the agent tree stays as it is.
//!
//! Two verbs, coarse only: `dock {id, target, zone}` and `undock {id}`. With one member left
//! the group deletes itself and that agent's own cell is drawn again. The page's own edits (a
//! resized split, a tab clicked) come through its `web_call` as `update_agent {layout}`. Every
//! change of the layout is announced on the group's own inbox (`layout {layout}`), which the
//! page view and the canvas read; the view itself is `view_group_renderer.js`, compiled in.

use std::sync::Arc;

use async_trait::async_trait;
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::refusal::{refusal, BAD_ARG, NOT_FOUND};
use fantastic_kernel::{AgentId, Item, Kernel};
use serde_json::{json, Map, Value};

/// The `handler_module` this bundle answers to.
pub const HANDLER_MODULE: &str = "view_group";

pub mod layout;
pub mod record;
pub mod verbs;

use layout::Node;

/// What the bundle is for: its one short man text.
const MAN: &str = include_str!("res/man.txt");

/// THE RENDERER: the ES module the page mounts in the group's frame.
const RENDERER: &str = include_str!("view_group_renderer.js");

/// The `payload.type`s its `web_call` answers: its two verbs, and the page's own edit.
pub const WEB_TYPES: [&str; 3] = ["dock", "undock", "update_agent"];

/// The tree the group's record holds now (`None`: none valid).
fn current(kernel: &Kernel, id: &AgentId) -> Option<Node> {
    let agent = kernel.resolve_target(id.as_str())?;
    let rec = agent.record();
    Node::of(rec.meta.get("layout"))
}

/// Make `next` the group's layout: written as the group's own record, announced on its inbox.
/// Fewer than two members left (or none): the group is no group, and is deleted.
async fn apply(kernel: &Arc<Kernel>, id: &AgentId, next: Option<Node>) -> Value {
    match next {
        Some(tree) if tree.members().len() >= 2 => {
            let layout = tree.json();
            let mut patch = Map::new();
            patch.insert("layout".to_string(), layout.clone());
            kernel.write_own(id, patch, |_| async {}).await;
            kernel.emit(id, json!({"type": "layout", "layout": layout})).await;
            json!({"layout": layout})
        }
        _ => {
            // nothing deletes itself ... but its own call to the kernel is judged as any is
            let item = Item::new(AgentId::from("kernel"), json!({"type": "delete_agent", "id": id.as_str()}));
            kernel.call_then(item, |out| async move { eprintln!("DELDBG {}", out.result) }).await;
            json!({"deleted": true, "layout": null})
        }
    }
}

/// `dock`.
async fn dock(kernel: &Arc<Kernel>, id: &AgentId, a: verbs::Dock) -> Value {
    let Some(tree) = current(kernel, id) else {
        return refusal(NOT_FOUND, format!("dock: {} has no layout", id.as_str()));
    };
    if !tree.members().iter().any(|m| *m == a.target) {
        return refusal(NOT_FOUND, format!("dock: {:?} is no member of {}", a.target, id.as_str()));
    }
    if a.target == a.id {
        return refusal(BAD_ARG, "dock: an agent cannot be docked onto itself");
    }
    match tree.insert(&a.target, a.zone, &a.id) {
        Some(next) => apply(kernel, id, Some(next)).await,
        None => refusal(BAD_ARG, format!("dock: {:?} cannot be docked onto {:?}", a.id, a.target)),
    }
}

/// `undock`.
async fn undock(kernel: &Arc<Kernel>, id: &AgentId, a: verbs::Undock) -> Value {
    let Some(tree) = current(kernel, id) else {
        return refusal(NOT_FOUND, format!("undock: {} has no layout", id.as_str()));
    };
    if !tree.members().iter().any(|m| *m == a.id) {
        return refusal(NOT_FOUND, format!("undock: {:?} is no member of {}", a.id, id.as_str()));
    }
    apply(kernel, id, tree.remove(&a.id)).await
}

/// The page's own edit (`update_agent {layout}`): the tree it sends, in its one form.
async fn page_edit(kernel: &Arc<Kernel>, id: &AgentId, rest: Map<String, Value>) -> Value {
    if rest.keys().any(|k| k != "layout") {
        return refusal(BAD_ARG, "web_call update_agent: only `layout` is the page's to change");
    }
    match Node::of(rest.get("layout")) {
        Some(next) => apply(kernel, id, Some(next)).await,
        None => refusal(BAD_ARG, "web_call update_agent: `layout` is no valid tree"),
    }
}

/// The bundle.
pub struct ViewGroupBundle;

#[async_trait]
impl Handler for ViewGroupBundle {
    type Call = verbs::Call;

    fn name(&self) -> &str {
        HANDLER_MODULE
    }

    fn man(&self) -> &'static str {
        MAN
    }

    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        verbs::VERBS
    }

    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        &record::RECORD
    }

    /// Drawn by its renderer, compiled in.
    fn renderer(&self, _record: &Map<String, Value>) -> Option<String> {
        Some(RENDERER.to_string())
    }

    async fn handle(&self, agent_id: &AgentId, call: Self::Call, kernel: &Arc<Kernel>) -> Result<Reply, BundleError> {
        match call {
            verbs::Call::Reflect(_) => {
                let tree = current(kernel, agent_id);
                Ok(Some(json!({
                    "id": agent_id.as_str(),
                    "handler_module": HANDLER_MODULE,
                    "sentence": MAN,
                    "layout": tree.as_ref().map(Node::json),
                    "members": tree.map(|t| t.members()).unwrap_or_default(),
                })))
            }
            verbs::Call::Dock(a) => Ok(Some(dock(kernel, agent_id, a).await)),
            verbs::Call::Undock(a) => Ok(Some(undock(kernel, agent_id, a).await)),
            verbs::Call::WebCall(w) => {
                let ty = w.payload.r#type;
                let mut rest = w.payload.rest;
                match ty.as_str() {
                    "dock" | "undock" => {
                        use fantastic_kernel::verbs::Parse;
                        rest.insert("type".to_string(), Value::String(ty));
                        match <verbs::Call as Parse>::parse(agent_id.as_str(), &Value::Object(rest), &[]) {
                            Ok(verbs::Call::Dock(a)) => Ok(Some(dock(kernel, agent_id, a).await)),
                            Ok(verbs::Call::Undock(a)) => Ok(Some(undock(kernel, agent_id, a).await)),
                            Ok(_) => Ok(Some(fantastic_kernel::declared::web::unknown_web(agent_id.as_str(), "?", &WEB_TYPES))),
                            Err(refused) => Ok(Some(refused)),
                        }
                    }
                    "update_agent" => Ok(Some(page_edit(kernel, agent_id, rest).await)),
                    other => Ok(Some(fantastic_kernel::declared::web::unknown_web(agent_id.as_str(), other, &WEB_TYPES))),
                }
            }
        }
    }
}

/// The descriptions of this crate's verb and record schemas, by key (#760).
pub(crate) static SCHEMA_TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/schema.txt"));

#[cfg(test)]
mod tests;
