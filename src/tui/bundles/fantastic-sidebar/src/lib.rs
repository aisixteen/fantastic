//! THE SIDEBAR's agent (`sidebar`, #871): the left column as a CONTAINER of its children — the
//! kernel list (`kernels`) beside the agent list (`agents`), each an agent of its own type with
//! its own renderer. Its children sit under it in the tree (`blueprint.yaml` seeds them); its
//! record's `parts` names them left to right, since the kernel's child order is not the layout
//! (a restart rebuilds it from the disk walk, alphabetical). A child it does not name is not drawn.
//!
//! On the web its renderer (`sidebar_renderer.js`, compiled in) mounts each child's own renderer
//! side by side, in the order its `reflect` gives as `parts`. In the TUI the left pane draws it in
//! the same order: each child by the renderer for its `handler_module` (`src/tui/src/ui/left/sidebar.rs`).

use std::sync::Arc;

use async_trait::async_trait;
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::{AgentId, Kernel};
use serde_json::{json, Map, Value};

/// The `handler_module` this bundle answers to.
pub const HANDLER_MODULE: &str = "sidebar.tools";

pub mod record;
pub mod verbs;

/// What the bundle is for: its one short man text.
const MAN: &str = include_str!("res/man.txt");

/// THE RENDERER: the ES module the page mounts in the sidebar's frame.
const RENDERER: &str = include_str!("sidebar_renderer.js");

/// The ids of the sidebar's children, left to right: its record's `parts`, each one that is
/// its child.
fn parts(agent_id: &AgentId, kernel: &Kernel) -> Vec<String> {
    let Some(me) = kernel.resolve_target(agent_id.as_str()) else {
        return Vec::new();
    };
    let named = me
        .record()
        .meta
        .get("parts")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    named
        .iter()
        .filter_map(Value::as_str)
        .filter(|id| me.has_child(&AgentId::from(*id)))
        .map(str::to_string)
        .collect()
}

/// The bundle.
pub struct SidebarBundle;

#[async_trait]
impl Handler for SidebarBundle {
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

    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        let verbs::Call::Reflect(_) = call;
        Ok(Some(json!({
            "id": agent_id.as_str(),
            "handler_module": HANDLER_MODULE,
            "sentence": MAN,
            "parts": parts(agent_id, kernel),
        })))
    }
}

/// The descriptions of this crate's verb and record schemas, by key (#760).
pub(crate) static SCHEMA_TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/schema.txt"));

#[cfg(test)]
mod tests {
    use super::*;
    use fantastic_kernel::Item;

    /// The kernel list and the agent list publish one word for a change of what they list.
    #[test]
    fn the_kernel_list_and_the_agent_list_publish_one_tree_changed_word() {
        assert_eq!(
            fantastic_kernels::follow::TREE_CHANGED,
            fantastic_agents::follow::TREE_CHANGED
        );
    }

    /// A test call as the operator: the settle's reply.
    async fn op(kernel: &Arc<Kernel>, target: &str, payload: Value) -> Value {
        fantastic_kernel::send::as_operator(fantastic_kernel::test_support::settled(
            kernel,
            vec![Item::new(AgentId::from(target), payload)],
        ))
        .await
        .remove(0)
        .result
    }

    /// A root, `sidebar` under it with `parts` on its record, and its children `agents` then
    /// `kernels` (the disk walk's alphabetical order).
    fn world(parts: Value) -> Arc<Kernel> {
        world_with(parts, &["agents", "kernels"])
    }

    /// [`world`] with only the children in `present` under the sidebar.
    fn world_with(parts: Value, present: &[&str]) -> Arc<Kernel> {
        let mut kernel = Kernel::new();
        kernel.bundles.register(HANDLER_MODULE, SidebarBundle);
        kernel.bundles.register(
            fantastic_kernels::HANDLER_MODULE,
            fantastic_kernels::KernelsBundle,
        );
        kernel.bundles.register(
            fantastic_agents::HANDLER_MODULE,
            fantastic_agents::AgentsBundle,
        );
        let kernel = Arc::new(kernel);
        let root = fantastic_kernel::Agent::new(
            AgentId::from("root"),
            None,
            None,
            Default::default(),
            std::path::PathBuf::new(),
            false,
        );
        fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
        kernel.set_root(root);
        for (id, hm, parent) in [
            ("sidebar", HANDLER_MODULE, "root"),
            ("agents", fantastic_agents::HANDLER_MODULE, "sidebar"),
            ("kernels", fantastic_kernels::HANDLER_MODULE, "sidebar"),
        ]
        .into_iter()
        .filter(|(id, _, _)| *id == "sidebar" || present.contains(id))
        {
            let mut meta = Map::new();
            if id == "sidebar" && !parts.is_null() {
                meta.insert("parts".to_string(), parts.clone());
            }
            fantastic_kernel::test_support::adopt(
                &kernel,
                fantastic_kernel::Agent::new(
                    AgentId::from(id),
                    Some(hm.to_string()),
                    Some(AgentId::from(parent)),
                    meta,
                    std::path::PathBuf::new(),
                    false,
                ),
            );
        }
        kernel
    }

    #[tokio::test]
    async fn reflect_names_its_children_in_its_records_order_and_carries_no_view() {
        let kernel = world(json!(["kernels", "agents"]));
        let r = op(&kernel, "sidebar", json!({"type": "reflect"})).await;
        assert_eq!(r["sentence"], MAN, "{r}");
        assert_eq!(
            r["parts"],
            json!(["kernels", "agents"]),
            "the record's order: {r}"
        );
        assert!(
            r.get("view").is_none(),
            "the sidebar is drawn by its renderer: {r}"
        );
        let kernel = world(json!(["agents", "kernels"]));
        let r = op(&kernel, "sidebar", json!({"type": "reflect"})).await;
        assert_eq!(
            r["parts"],
            json!(["agents", "kernels"]),
            "no order by type: {r}"
        );
    }

    #[tokio::test]
    async fn a_child_it_does_not_name_and_an_id_that_is_not_its_child_are_not_parts() {
        let kernel = world(json!(["agents", "root"]));
        let r = op(&kernel, "sidebar", json!({"type": "reflect"})).await;
        assert_eq!(r["parts"], json!(["agents"]), "{r}");
        let kernel = world(Value::Null);
        let r = op(&kernel, "sidebar", json!({"type": "reflect"})).await;
        assert_eq!(r["parts"], json!([]), "no parts named, none drawn: {r}");
    }

    #[tokio::test]
    async fn each_named_child_is_a_part_while_present_and_not_once_absent() {
        let named = json!(["kernels", "agents"]);
        for (present, want) in [
            (&["agents", "kernels"][..], json!(["kernels", "agents"])),
            (&["agents"][..], json!(["agents"])),
            (&["kernels"][..], json!(["kernels"])),
            (&[][..], json!([])),
        ] {
            let kernel = world_with(named.clone(), present);
            let r = op(&kernel, "sidebar", json!({"type": "reflect"})).await;
            assert_eq!(r["parts"], want, "children {present:?}: {r}");
        }
    }

    /// The sidebar's renderer: an ES module the page mounts, putting each child's renderer in a part.
    #[test]
    fn renderer_is_declared() {
        let source =
            Handler::renderer(&SidebarBundle, &Map::new()).expect("the sidebar has a renderer");
        assert!(
            source.contains("export function mount(ctx)"),
            "an ES module with mount"
        );
        for kept in ["ctx.reflect", "ctx.page.mount"] {
            assert!(source.contains(kept), "the renderer keeps {kept}");
        }
        assert!(!source.contains("fantastic."), "no page global: only ctx");
    }
}
