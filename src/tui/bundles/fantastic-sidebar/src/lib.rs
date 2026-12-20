//! THE SIDEBAR's agent (`sidebar`, #871): the left column as a CONTAINER of its children — the
//! kernel list (`kernels`) beside the agent list (`agents`), each an agent of its own type with
//! its own renderer. Its children sit under it in the tree (`blueprint.yaml` seeds them), and
//! they are its parts by position (#920): it names none of them; the order is the kernel's
//! child order (a restart keeps it: the loader rehydrates children in the order they were created).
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

/// The ids of the sidebar's children, left to right: its children in the kernel's child order.
fn parts(agent_id: &AgentId, kernel: &Kernel) -> Vec<String> {
    kernel
        .resolve_target(agent_id.as_str())
        .map(|me| me.child_ids().into_iter().map(|c| c.0).collect())
        .unwrap_or_default()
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

    /// A root, `sidebar` under it, and its children `present` in that order.
    fn world_with(present: &[&str]) -> Arc<Kernel> {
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
        let hm = |id: &str| match id {
            "agents" => fantastic_agents::HANDLER_MODULE,
            _ => fantastic_kernels::HANDLER_MODULE,
        };
        let mut all = vec![("sidebar", HANDLER_MODULE, "root")];
        all.extend(present.iter().map(|id| (*id, hm(id), "sidebar")));
        for (id, hm, parent) in all {
            fantastic_kernel::test_support::adopt(
                &kernel,
                fantastic_kernel::Agent::new(
                    AgentId::from(id),
                    Some(hm.to_string()),
                    Some(AgentId::from(parent)),
                    Map::new(),
                    std::path::PathBuf::new(),
                    false,
                ),
            );
        }
        kernel
    }

    /// #920: the parts are the sidebar's children by position, in the kernel's child order;
    /// it names none of them.
    #[tokio::test]
    async fn reflect_names_its_children_in_their_order_and_carries_no_view() {
        let kernel = world_with(&["kernels", "agents"]);
        let r = op(&kernel, "sidebar", json!({"type": "reflect"})).await;
        assert_eq!(r["sentence"], MAN, "{r}");
        assert_eq!(r["parts"], json!(["kernels", "agents"]), "{r}");
        assert!(
            r.get("view").is_none(),
            "the sidebar is drawn by its renderer: {r}"
        );
        let kernel = world_with(&["agents", "kernels"]);
        let r = op(&kernel, "sidebar", json!({"type": "reflect"})).await;
        assert_eq!(
            r["parts"],
            json!(["agents", "kernels"]),
            "no order by type: {r}"
        );
    }

    #[tokio::test]
    async fn each_child_is_a_part_while_present_and_not_once_absent() {
        for (present, want) in [
            (&["kernels", "agents"][..], json!(["kernels", "agents"])),
            (&["agents"][..], json!(["agents"])),
            (&["kernels"][..], json!(["kernels"])),
            (&[][..], json!([])),
        ] {
            let kernel = world_with(present);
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
