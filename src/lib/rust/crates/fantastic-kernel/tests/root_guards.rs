//! Guards on the ROOT and on the record fields that name substrate wiring.
//!
//! Python-canonical, ported:
//!
//! - `delete_agent id=<root>` is refused — cascading the whole tree would leave
//!   a process with no control surface.
//! - `update_agent` refuses `handler_module` and the reserved keys instead of
//!   dropping them and answering success.
//! - A verb an agent cannot answer is a CODED refusal — a reason-less
//!   `{error: …}` would be decorated by `apply_reflect_flags` with
//!   `kernel_verbs`/`tree`/`more`, a refusal wearing a reflect's clothes.

use async_trait::async_trait;
use fantastic_kernel::{Agent, AgentId, BundleRegistry, Handler, Item, Kernel, Reply};
use serde_json::{json, Map, Value};
use std::sync::Arc;
use tempfile::TempDir;

struct Noop;

fantastic_kernel::stand_in_verbs!(noop_verbs { NoSuchVerbAtAllV "no_such_verb_at_all" {  }, PersistBlobV "persist_blob" { agent_id: Option<String>, name: Option<String>, content: Option<String> } });
#[async_trait]
impl Handler for Noop {
    type Call = noop_verbs::Call;
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn name(&self) -> &str {
        "noop"
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        noop_verbs::VERBS
    }
    fn dynamic_verbs(&self, agent: &fantastic_kernel::Agent) -> Vec<fantastic_kernel::DynVerb> {
        noop_verbs::dynamic_verbs(agent)
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    async fn handle(
        &self,
        _id: &AgentId,
        _call: Self::Call,
        _kernel: &Arc<Kernel>,
    ) -> Result<Reply, Box<dyn std::error::Error + Send + Sync>> {
        Ok(Some(json!({"ok": true})))
    }
}

fn mk() -> (TempDir, Arc<Kernel>) {
    let tmp = TempDir::new().unwrap();
    let mut kernel = Kernel::new();
    let mut reg = BundleRegistry::new();
    reg.register("noop.tools", Noop);
    kernel.bundles = reg;
    let kernel = Arc::new(kernel);
    let root = Agent::new(
        AgentId::from("kernel_state"),
        None,
        None,
        Map::new(),
        tmp.path().join(".fantastic"),
        false,
    );
    fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
    kernel.set_root(Arc::clone(&root));
    (tmp, kernel)
}

async fn call(kernel: &Arc<Kernel>, target: &str, payload: Value) -> Value {
    fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(AgentId::from(target), payload)],
    )
    .await
    .remove(0)
    .result
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn delete_agent_refuses_the_root() {
    let (_t, kernel) = mk();
    call(
        &kernel,
        "kernel",
        json!({"type": "create_agent", "parent_id": "kernel_state", "id": "child",
               "handler_module": "noop.tools"}),
    )
    .await;
    let r = call(
        &kernel,
        "kernel",
        json!({"type": "delete_agent", "id": "kernel_state"}),
    )
    .await;
    assert_eq!(r["reason"], "bad_arg", "{r}");
    assert_eq!(r["arg"], "id", "{r}");
    assert_eq!(r["deleted"], false, "{r}");
    // The tree is intact.
    assert!(kernel.exists("kernel_state"));
    assert!(kernel.exists("child"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn update_agent_refuses_handler_module_and_reserved_keys() {
    let (_t, kernel) = mk();
    call(
        &kernel,
        "kernel",
        json!({"type": "create_agent", "parent_id": "kernel_state", "id": "upd",
               "handler_module": "noop.tools"}),
    )
    .await;
    for (key, value) in [
        ("handler_module", json!("other.tools")),
        ("root_path", json!("/tmp/elsewhere")),
        ("ctx", json!("x")),
        ("parent", json!("y")),
    ] {
        let mut p = json!({"type": "update_agent", "id": "upd"});
        p[key] = value;
        let r = call(&kernel, "kernel", p).await;
        assert_eq!(r["reason"], "bad_arg", "{key}: {r}");
        assert_eq!(r["arg"], key, "{key}: {r}");
    }
    // handler_module unchanged.
    let rec = kernel.resolve_target("upd").unwrap();
    assert_eq!(rec.handler_module.as_deref(), Some("noop.tools"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn create_agent_refuses_reserved_keys() {
    let (_t, kernel) = mk();
    let r = call(
        &kernel,
        "kernel",
        json!({"type": "create_agent", "parent_id": "kernel_state", "id": "reserved",
               "handler_module": "noop.tools", "root_path": "/tmp/elsewhere"}),
    )
    .await;
    assert_eq!(r["reason"], "bad_arg", "{r}");
    assert_eq!(r["arg"], "root_path", "{r}");
    assert!(!kernel.exists("reserved"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_verb_a_bare_agent_cannot_answer_is_coded() {
    let (_t, kernel) = mk();
    let r = call(&kernel, "kernel", json!({"type": "no_such_verb_at_all"})).await;
    assert_eq!(r["reason"], "unhandled", "{r}");
    assert_eq!(r["verb"], "no_such_verb_at_all", "{r}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refusal_is_not_decorated_into_a_reflect() {
    // A record may name a bundle THIS runtime does not have (the browser's own
    // agents persist here). The call is refused with a code — and is not dressed
    // up with kernel_verbs/tree/more, which made it read like a healthy reflect.
    let (_t, kernel) = mk();
    // `create_agent` refuses a handler that is not installed (issue #642), so the
    // foreign record is one the kernel LOADED: registered as the load path does.
    let refused = call(
        &kernel,
        "kernel",
        json!({"type": "create_agent", "parent_id": "kernel_state", "id": "foreign",
               "handler_module": "frontend_view.tools"}),
    )
    .await;
    assert_eq!(refused["reason"], "bad_arg", "{refused}");
    assert_eq!(refused["arg"], "handler_module", "{refused}");
    assert!(kernel.resolve_target("foreign").is_none());
    let foreign = Agent::new(
        AgentId::from("foreign"),
        Some("frontend_view.tools".to_string()),
        Some(AgentId::from("kernel_state")),
        Map::new(),
        std::path::PathBuf::from("/nowhere/foreign"),
        true,
    );
    fantastic_kernel::test_support::register(&kernel, foreign);
    let r = call(&kernel, "foreign", json!({"type": "reflect"})).await;
    assert_eq!(r["reason"], "unhandled", "{r}");
    assert_eq!(r["verb"], "reflect", "{r}");
    for decoration in ["kernel_verbs", "tree", "more"] {
        assert!(r.get(decoration).is_none(), "{decoration} in {r}");
    }
}

/// `persist_blob`/`load_blob` are not kernel verbs, so they take the gate like
/// any verb. A grandchild holding exactly `kernel_state: {call: [persist_blob]}`
/// is refused when its parent holds no such line: the line is outside the
/// parent's tree, so the parent caps it.
#[tokio::test]
async fn a_grandchilds_line_on_the_root_is_capped_by_its_parent() {
    let (_tmp, kernel) = mk();
    // A direct child with no line, then a grandchild under it holding the line.
    for (id, parent, can) in [
        ("mid", "kernel", Value::Null),
        (
            "leaf",
            "mid",
            json!({"kernel_state": {"call": ["persist_blob"]}}),
        ),
    ] {
        let mut p = json!({
            "type": "create_agent", "parent_id": parent,
            "handler_module": "noop.tools", "id": id,
        });
        if !can.is_null() {
            p["can"] = can;
        }
        let _ = fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(AgentId::from("kernel"), p)],
        )
        .await;
    }
    let denial = fantastic_kernel::test_support::as_agent(AgentId::from("leaf"), async {
        fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(
                AgentId::from("kernel"),
                json!({"type": "persist_blob", "agent_id": "leaf", "name": "s.yaml", "content": "x"}),
            )])
            .await
            .remove(0)
            .result
    })
    .await;
    assert_eq!(
        denial,
        fantastic_kernel::unknown_agent("kernel"),
        "{denial}"
    );
}
