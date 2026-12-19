//! The `renderer` kernel verb: an agent's page script, for whoever holds a line on it.

use async_trait::async_trait;
use fantastic_kernel::{Agent, AgentId, BundleRegistry, Handler, Item, Kernel, Reply};
use serde_json::{json, Map, Value};
use std::path::Path;
use std::sync::Arc;

const SCRIPT: &str = "export function mount(ctx) {}";

/// A bundle that draws itself (`drawn`) or does not (`plain`).
struct Stand(bool);
const VIEW: &str = r#"{"blocks":[]}"#;

fantastic_kernel::stand_in_verbs!(stand_verbs { WorkV "work" {} });
#[async_trait]
impl Handler for Stand {
    type Call = stand_verbs::Call;
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn name(&self) -> &str {
        if self.0 {
            "drawn"
        } else {
            "plain"
        }
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        stand_verbs::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    fn renderer(&self, _record: &Map<String, Value>) -> Option<String> {
        self.0.then(|| SCRIPT.to_string())
    }
    fn ratatui(&self, _record: &Map<String, Value>) -> Option<String> {
        self.0.then(|| VIEW.to_string())
    }
    async fn handle(
        &self,
        _id: &AgentId,
        _call: Self::Call,
        _k: &Arc<Kernel>,
    ) -> Result<Reply, Box<dyn std::error::Error + Send + Sync>> {
        Ok(Some(json!({"ok": true})))
    }
}

async fn send(k: &Arc<Kernel>, target: &str, payload: Value) -> Value {
    fantastic_kernel::test_support::send_settled(k, vec![Item::new(AgentId::from(target), payload)])
        .await
        .remove(0)
        .result
}

async fn kernel() -> Arc<Kernel> {
    let mut kernel = Kernel::new();
    let mut reg = BundleRegistry::new();
    fantastic_kernel::test_support::register_root_loader(&mut reg);
    reg.register("drawn.tools", Stand(true));
    reg.register("plain.tools", Stand(false));
    kernel.bundles = reg;
    let k = Arc::new(kernel);
    let root = Agent::new(
        AgentId::from("kernel_state"),
        Some("kernel_state.tools".into()),
        None,
        Map::new(),
        Path::new("/tmp/nowhere").to_path_buf(),
        false,
    );
    fantastic_kernel::test_support::register(&k, Arc::clone(&root));
    k.set_root(root);
    for (id, hm, can) in [
        ("a", "drawn.tools", json!({})),
        ("b", "plain.tools", json!({})),
        ("reader", "plain.tools", json!({"a": {"call": ["work"]}})),
        ("stranger", "plain.tools", json!({})),
    ] {
        let r = send(&k, "kernel", json!({"type": "create_agent", "parent_id": "kernel_state", "id": id, "handler_module": hm, "can": can})).await;
        assert_eq!(r["id"], json!(id), "{r}");
    }
    k
}

#[tokio::test]
async fn the_operator_reads_a_renderer_and_a_bundle_with_none_answers_null() {
    let k = kernel().await;
    assert_eq!(
        send(&k, "kernel", json!({"type": "renderer", "id": "a"})).await,
        json!({"id": "a", "source": SCRIPT, "ratatui": VIEW})
    );
    assert_eq!(
        send(&k, "kernel", json!({"type": "renderer", "id": "b"})).await,
        json!({"id": "b", "source": null, "ratatui": null})
    );
}

#[tokio::test]
async fn a_line_on_the_agent_reads_its_renderer_and_no_line_sees_no_agent() {
    let k = kernel().await;
    let ask = |who: &'static str| {
        let k = Arc::clone(&k);
        fantastic_kernel::test_support::as_agent(AgentId::from(who), async move {
            send(&k, "kernel", json!({"type": "renderer", "id": "a"})).await
        })
    };
    let r = ask("reader").await;
    assert_eq!(r["source"], json!(SCRIPT));
    assert_eq!(r["ratatui"], json!(VIEW));
    let r = ask("stranger").await;
    assert_eq!(r["reason"], json!("unknown_agent"), "{r}");
    assert!(
        r.get("source").is_none() && r.get("ratatui").is_none(),
        "{r}"
    );
}

/// A bundle with a ratatui view and no page renderer answers `source` null and the view.
struct ViewOnly;
fantastic_kernel::stand_in_verbs!(view_verbs { WorkV "work" {} });
#[async_trait]
impl Handler for ViewOnly {
    type Call = view_verbs::Call;
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn name(&self) -> &str {
        "view_only"
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        view_verbs::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    fn ratatui(&self, _record: &Map<String, Value>) -> Option<String> {
        Some(VIEW.to_string())
    }
    async fn handle(
        &self,
        _id: &AgentId,
        _call: Self::Call,
        _k: &Arc<Kernel>,
    ) -> Result<Reply, Box<dyn std::error::Error + Send + Sync>> {
        Ok(Some(json!({"ok": true})))
    }
}

#[tokio::test]
async fn a_bundle_with_only_a_ratatui_view_answers_it_with_a_null_source() {
    let mut kernel = Kernel::new();
    let mut reg = BundleRegistry::new();
    fantastic_kernel::test_support::register_root_loader(&mut reg);
    reg.register("view_only.tools", ViewOnly);
    kernel.bundles = reg;
    let k = Arc::new(kernel);
    let root = Agent::new(
        AgentId::from("kernel_state"),
        Some("kernel_state.tools".into()),
        None,
        Map::new(),
        Path::new("/tmp/nowhere").to_path_buf(),
        false,
    );
    fantastic_kernel::test_support::register(&k, Arc::clone(&root));
    k.set_root(root);
    let r = send(&k, "kernel", json!({"type": "create_agent", "parent_id": "kernel_state", "id": "v", "handler_module": "view_only.tools"})).await;
    assert_eq!(r["id"], json!("v"), "{r}");
    assert_eq!(
        send(&k, "kernel", json!({"type": "renderer", "id": "v"})).await,
        json!({"id": "v", "source": null, "ratatui": VIEW})
    );
}

/// A record's own `view.ratatui` is answered when its bundle ships no ratatui view, and
/// the bundle's own view wins over it.
#[tokio::test]
async fn a_record_view_ratatui_is_answered_when_the_bundle_ships_none() {
    let k = kernel().await;
    let view = json!({"layout": {"direction": "Vertical", "constraints": []}, "blocks": []});
    let r = send(
        &k,
        "kernel",
        json!({"type": "update_agent", "id": "b", "view": {"ratatui": view}}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
    let r = send(&k, "kernel", json!({"type": "renderer", "id": "b"})).await;
    assert_eq!(r["source"], json!(null));
    assert_eq!(
        serde_json::from_str::<Value>(r["ratatui"].as_str().expect("a JSON text")).expect("JSON"),
        view
    );
    let r = send(
        &k,
        "kernel",
        json!({"type": "update_agent", "id": "a", "view": {"ratatui": view}}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
    assert_eq!(
        send(&k, "kernel", json!({"type": "renderer", "id": "a"})).await["ratatui"],
        json!(VIEW)
    );
}
