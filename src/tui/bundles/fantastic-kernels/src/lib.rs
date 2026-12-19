//! THE KERNEL LIST's agent (`kernels`, #871): this kernel first, then each kernel connected to it
//! (the kernel's peers, `<guid>|<agent>` addressable) — one of the sidebar's two children
//! (`kernels` | `agents`), drawn on the web by its renderer (`kernels_renderer.js`, compiled in,
//! no record field) and in the TUI by the renderer for its `handler_module` (`src/tui/src/ui/left/kernels.rs`).
//! THE AGENT IS THE MODEL: its `reflect` carries the list; from its `boot` it publishes
//! `tree_changed` on its own inbox when a kernel came or went ([`follow`]), and its renderer reads
//! the list again on it. Seeded under `sidebar` by `blueprint.yaml`.
//!
//! A page tab says `hello` with its identity's guid like a kernel does (its in-tab kernel answers
//! `<guid>|kernel`), so it is listed as one until the page stops being a kernel (#842). Selecting
//! a kernel to switch to it waits for the peer lines (#763).

use std::sync::Arc;

use async_trait::async_trait;
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::{AgentId, Kernel};
use serde_json::{json, Map, Value};

/// The `handler_module` this bundle answers to.
pub const HANDLER_MODULE: &str = "kernels.tools";

pub mod follow;
pub mod record;
pub mod verbs;

/// What the bundle is for: its one short man text; how to call it is rendered from its
/// declared verbs (`docs`, `reflect`).
const MAN: &str = include_str!("res/man.txt");

/// THE RENDERER: the ES module the page mounts in the kernel list's frame.
const RENDERER: &str = include_str!("kernels_renderer.js");

/// The list: this kernel `{guid, name, here: true}` (its root's guid and name), then each
/// connected kernel `{guid, via}` — one row per live route, as the root reflect's `peers`.
#[must_use]
pub fn rows(kernel: &Kernel) -> Value {
    let here = kernel.root().map(|r| {
        let guid = r
            .record()
            .meta
            .get("guid")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        json!({"guid": guid, "name": r.name_or_id(), "here": true})
    });
    let peers = kernel.peer_rows();
    Value::Array(
        here.into_iter()
            .chain(peers.as_array().cloned().unwrap_or_default())
            .collect(),
    )
}

/// The bundle.
pub struct KernelsBundle;

#[async_trait]
impl Handler for KernelsBundle {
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
        match call {
            verbs::Call::Boot(_) => {
                follow::start(kernel, agent_id);
                Ok(Some(json!({"following": true})))
            }
            verbs::Call::Reflect(_) => {
                let id = agent_id.as_str();
                Ok(Some(json!({
                    "id": id,
                    "handler_module": HANDLER_MODULE,
                    "sentence": MAN,
                    "kernels": rows(kernel),
                })))
            }
        }
    }

    /// Deleted: it follows the kernel no more.
    async fn on_delete(&self, agent_id: &AgentId, kernel: &Arc<Kernel>) -> Result<(), BundleError> {
        follow::stop(kernel, agent_id);
        Ok(())
    }

    /// The kernel stops: so does the tap.
    async fn on_shutdown(
        &self,
        agent_id: &AgentId,
        kernel: &Arc<Kernel>,
    ) -> Result<(), BundleError> {
        follow::stop(kernel, agent_id);
        Ok(())
    }
}

/// The descriptions of this crate's verb and record schemas, by key (#760).
pub(crate) static SCHEMA_TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/schema.txt"));

#[cfg(test)]
mod tests {
    use super::*;
    use fantastic_kernel::Item;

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

    /// A kernel with its root (guid `g-here`, named `demo`) and the agent `kernels` under it.
    fn world() -> Arc<Kernel> {
        let mut kernel = Kernel::new();
        kernel.bundles.register(HANDLER_MODULE, KernelsBundle);
        let kernel = Arc::new(kernel);
        let meta = json!({"guid": "g-here", "display_name": "demo"})
            .as_object()
            .cloned()
            .unwrap();
        let root = fantastic_kernel::Agent::new(
            AgentId::from("root"),
            None,
            None,
            meta,
            std::path::PathBuf::new(),
            false,
        );
        fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
        kernel.set_root(root);
        fantastic_kernel::test_support::register(
            &kernel,
            fantastic_kernel::Agent::new(
                AgentId::from("kernels"),
                Some(HANDLER_MODULE.to_string()),
                Some(AgentId::from("root")),
                Default::default(),
                std::path::PathBuf::new(),
                false,
            ),
        );
        kernel
    }

    async fn ask(kernel: &Arc<Kernel>, payload: Value) -> Value {
        fantastic_kernel::Bundle::handle_binary(
            &KernelsBundle,
            &AgentId::from("kernels"),
            Arc::new(payload),
            None,
            kernel,
        )
        .await
        .unwrap()
        .0
        .unwrap()
    }

    #[tokio::test]
    async fn reflect_lists_this_kernel_first_and_carries_no_view() {
        let kernel = world();
        let r = op(&kernel, "kernels", json!({"type": "reflect"})).await;
        assert_eq!(
            r["kernels"],
            json!([{"guid": "g-here", "name": "demo", "here": true}]),
            "{r}"
        );
        assert!(
            r.get("view").is_none(),
            "the kernel list is drawn by its renderer: {r}"
        );
        assert_eq!(r["sentence"], MAN);
    }

    /// The kernel list's renderer: an ES module the page mounts, reading its agent's list.
    #[test]
    fn renderer_is_declared() {
        let source =
            Handler::renderer(&KernelsBundle, &Map::new()).expect("the kernel list has a renderer");
        assert!(
            source.contains("export function mount(ctx)"),
            "an ES module with mount"
        );
        for kept in [
            "id=\"strip\"",
            "ctx.agent.reflect()",
            "ctx.agent.on",
            "ctx.bus.post",
            "select_kernel",
        ] {
            assert!(source.contains(kept), "the renderer keeps {kept}");
        }
        assert!(!source.contains("fantastic."), "no page global: only ctx");
        assert!(
            source.contains("// pure\n") && source.contains("// end pure"),
            "the pure block the logic tests read"
        );
    }

    /// A route that carries nothing: only its presence in the kernel's route table matters.
    fn route(via: &str) -> Arc<fantastic_kernel::PeerRoute> {
        fantastic_kernel::PeerRoute::new(
            via,
            |_, _, _, _| Box::pin(async {}),
            |_, _, _| Box::pin(async {}),
        )
    }

    #[tokio::test]
    async fn a_kernel_is_listed_while_the_kernel_holds_a_live_route_to_it_and_not_before_or_after()
    {
        let kernel = world();
        let guids = |kernel: &Arc<Kernel>| -> Vec<String> {
            rows(kernel)
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r["guid"].as_str().unwrap().to_string())
                .collect()
        };
        // no route registered: only this kernel is listed
        assert_eq!(guids(&kernel), ["g-here"]);
        let r = route("web");
        kernel.register_peer("g-peer", &r);
        assert_eq!(
            guids(&kernel),
            ["g-here", "g-peer"],
            "a live route lists it"
        );
        kernel.unregister_peer("g-peer", &r);
        assert_eq!(guids(&kernel), ["g-here"], "the route dropped: gone again");
    }

    #[tokio::test]
    async fn the_kernel_list_answers_its_verbs_and_refuses_the_rest_by_declaration() {
        let kernel = world();
        let r = ask(&kernel, json!({"type": "launch"})).await;
        assert_eq!(r["reason"], "unhandled", "{r}");
        for v in ["reflect", "boot"] {
            let r = ask(&kernel, json!({"type": v, "zzz_unknown": 1})).await;
            assert_eq!(
                (r["reason"].as_str(), r["arg"].as_str()),
                (Some("bad_arg"), Some("zzz_unknown")),
                "{v}: {r}"
            );
        }
    }

    #[tokio::test]
    async fn from_its_boot_it_publishes_each_kernel_that_came_or_went_and_nothing_else() {
        let kernel = world();
        for id in ["web", "c1"] {
            fantastic_kernel::test_support::register(
                &kernel,
                fantastic_kernel::Agent::new(
                    AgentId::from(id),
                    None,
                    Some(AgentId::from("root")),
                    Default::default(),
                    std::path::PathBuf::new(),
                    false,
                ),
            );
        }
        let me = AgentId::from("kernels");
        let mut rx = kernel.ensure_inbox(&me);
        assert_eq!(
            ask(&kernel, json!({"type": "boot"})).await,
            json!({"following": true})
        );
        assert_eq!(
            ask(&kernel, json!({"type": "boot"})).await,
            json!({"following": true}),
            "a second boot: still one tap"
        );
        let emit = |at: &str, p: Value| {
            let kernel = Arc::clone(&kernel);
            let at = AgentId::from(at);
            async move { fantastic_kernel::send::as_operator(kernel.emit(&at, p)).await }
        };
        let next =
            |rx: &mut fantastic_kernel::inbox::InboxReceiver| rx.try_recv().map(|m| m.payload);
        // an agent that came, a chat that moved: the agent list's, not this one's
        kernel.publish_state(json!({"agent_id": "c2", "kind": "added", "parent_id": "root"}));
        emit(
            "c1",
            json!({"type": "status", "source": "c1", "phase": "thinking"}),
        )
        .await;
        for ty in follow::KERNEL_EMITS {
            emit("web", json!({"type": ty, "guid": "g2"})).await;
            // the event is waited for; the timeout only ends a test that would hang
            let got = tokio::time::timeout(std::time::Duration::from_secs(60), rx.recv())
                .await
                .expect("published")
                .expect("open");
            assert_eq!(*got.payload, json!({"type": "tree_changed"}), "{ty}");
        }
        // the follower publishes in order on one task: one more change, read, and
        // nothing may be left behind it, so nothing else was published before it
        emit("web", json!({"type": "peer_connected", "guid": "g9"})).await;
        let last = tokio::time::timeout(std::time::Duration::from_secs(60), rx.recv())
            .await
            .expect("published")
            .expect("open");
        assert_eq!(*last.payload, json!({"type": "tree_changed"}));
        assert!(next(&mut rx).is_none(), "nothing else was published");

        // deleted: it follows no more
        fantastic_kernel::Bundle::on_delete(&KernelsBundle, &me, &kernel)
            .await
            .unwrap();
        emit("web", json!({"type": "peer_connected", "guid": "g3"})).await;
        // the tap is gone; let its task run what it could still hold
        for _ in 0..32 {
            tokio::task::yield_now().await;
        }
        assert!(
            next(&mut rx).is_none(),
            "a deleted kernel list publishes nothing"
        );
    }
}
