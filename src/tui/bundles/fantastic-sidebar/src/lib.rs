//! THE SIDEBAR's agent (`sidebar`, #871): the left column as a CONTAINER of its children — the
//! kernel list (`kernels`) beside the agent list (`agents`), each an agent of its own type with
//! its own renderer. It holds its children BY THE TREE (they sit under it, `blueprint.yaml` seeds
//! them), so it names no id. Left to right: the kernel list, then the agent list, then any other
//! child in the kernel's child order ([`rank`]); the kernel's child order alone is not the layout,
//! since a restart rebuilds it from the disk walk (alphabetical).
//!
//! On the web its renderer (`sidebar_renderer.js`, compiled in) mounts each child's own renderer
//! side by side, in the order its `reflect` gives as `parts` (the children's ids, ranked). In the
//! TUI the left pane draws it: each child by the renderer for its `handler_module`
//! (`ui/frame.rs`).

use std::sync::Arc;

use async_trait::async_trait;
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::{AgentId, Kernel};
use serde_json::{json, Map, Value};

/// The `handler_module` this bundle answers to.
pub const HANDLER_MODULE: &str = "sidebar.tools";

/// A child's place, left to right: the kernel list, then the agent list, then the rest
/// (kernels | agents | content, #871). Sort by it with a stable sort.
#[must_use]
pub fn rank(handler_module: Option<&str>) -> u8 {
    match handler_module {
        Some(fantastic_kernels::HANDLER_MODULE) => 0,
        Some(fantastic_agents::HANDLER_MODULE) => 1,
        _ => 2,
    }
}

pub mod record;
pub mod verbs;

/// What the bundle is for: its one short man text.
const MAN: &str = "The sidebar: its children (the kernel list, then the agent list), side by side. Its `reflect` names them, in that order, as `parts`.";

/// THE RENDERER: the ES module the page mounts in the sidebar's frame.
const RENDERER: &str = include_str!("sidebar_renderer.js");

/// The ids of the sidebar's children, left to right ([`rank`]).
fn parts(agent_id: &AgentId, kernel: &Kernel) -> Vec<String> {
    let mut children = kernel.resolve_target(agent_id.as_str()).map(|a| a.child_ids()).unwrap_or_default();
    children.sort_by_key(|c| rank(kernel.resolve_target(c.as_str()).and_then(|a| a.handler_module.clone()).as_deref()));
    children.iter().map(|c| c.as_str().to_string()).collect()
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

    fn dynamic_verbs(&self, agent: &fantastic_kernel::Agent) -> Vec<fantastic_kernel::DynVerb> {
        verbs::dynamic_verbs(agent)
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

#[cfg(test)]
mod tests {
    use super::*;
    use fantastic_kernel::Item;

    /// A test call as the operator: the settle's reply.
    async fn op(kernel: &Arc<Kernel>, target: &str, payload: Value) -> Value {
        fantastic_kernel::send::as_operator(fantastic_kernel::test_support::settled(kernel, vec![Item::new(AgentId::from(target), payload)]))
            .await
            .remove(0)
            .result
    }

    /// A root, `sidebar` under it, and its children `agents` then `kernels` (the disk walk's
    /// alphabetical order): the parts still list the kernel list first.
    fn world() -> Arc<Kernel> {
        let mut kernel = Kernel::new();
        kernel.bundles.register(HANDLER_MODULE, SidebarBundle);
        kernel.bundles.register(fantastic_kernels::HANDLER_MODULE, fantastic_kernels::KernelsBundle);
        kernel.bundles.register(fantastic_agents::HANDLER_MODULE, fantastic_agents::AgentsBundle);
        let kernel = Arc::new(kernel);
        let root = fantastic_kernel::Agent::new(AgentId::from("root"), None, None, Default::default(), std::path::PathBuf::new(), false);
        fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
        kernel.set_root(root);
        for (id, hm, parent) in [
            ("sidebar", HANDLER_MODULE, "root"),
            ("agents", fantastic_agents::HANDLER_MODULE, "sidebar"),
            ("kernels", fantastic_kernels::HANDLER_MODULE, "sidebar"),
        ] {
            fantastic_kernel::test_support::adopt(&kernel, fantastic_kernel::Agent::new(
                AgentId::from(id),
                Some(hm.to_string()),
                Some(AgentId::from(parent)),
                Default::default(),
                std::path::PathBuf::new(),
                false,
            ));
        }
        kernel
    }

    #[tokio::test]
    async fn reflect_names_its_children_in_order_and_carries_no_view() {
        let kernel = world();
        let r = op(&kernel, "sidebar", json!({"type": "reflect"})).await;
        assert_eq!(r["sentence"], MAN, "{r}");
        assert_eq!(r["parts"], json!(["kernels", "agents"]), "the kernel list first: {r}");
        assert!(r.get("view").is_none(), "the sidebar is drawn by its renderer: {r}");
    }

    /// The sidebar's renderer: an ES module the page mounts, putting each child's renderer in a part.
    #[test]
    fn renderer_is_declared() {
        let source = Handler::renderer(&SidebarBundle, &Map::new()).expect("the sidebar has a renderer");
        assert!(source.contains("export function mount(ctx)"), "an ES module with mount");
        for kept in ["ctx.reflect", "ctx.page.mount"] {
            assert!(source.contains(kept), "the renderer keeps {kept}");
        }
        assert!(!source.contains("fantastic."), "no page global: only ctx");
    }
}
