//! What a bundle asks of the disk about a record's fields (`Handler::validate_in`) holds up
//! the create or update that named them, and no other call.

use fantastic_kernel::test_support::{no_verbs, register, send_settled, NoCall};
use fantastic_kernel::{Agent, AgentId, Item, Kernel};
use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};

/// Judges a record's place only when told, or by itself after a while (a place in
/// `late`). A field `at: "far"` is refused.
struct Slow {
    told: Mutex<Receiver<()>>,
    late: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl fantastic_kernel::Handler for Slow {
    type Call = NoCall;
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn name(&self) -> &str {
        "slow"
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        no_verbs()
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    fn validate_in(&self, _kernel: &Kernel, meta: &Map<String, Value>) -> Option<String> {
        let told = self.told.lock().unwrap();
        if told
            .recv_timeout(std::time::Duration::from_secs(3))
            .is_err()
        {
            self.late.fetch_add(1, Ordering::SeqCst);
        }
        (meta.get("at") == Some(&json!("far"))).then(|| "too far".to_string())
    }
    async fn handle(
        &self,
        _id: &AgentId,
        _call: Self::Call,
        _kernel: &Arc<Kernel>,
    ) -> Result<fantastic_kernel::Reply, Box<dyn std::error::Error + Send + Sync>> {
        Ok(Some(json!({"ok": true})))
    }
}

async fn call(kernel: Arc<Kernel>, payload: Value) -> Value {
    let item = Item::new(AgentId::from("kernel"), payload);
    send_settled(&kernel, vec![item]).await.remove(0).result
}

#[tokio::test]
async fn a_place_the_disk_does_not_judge_holds_up_no_other_call() {
    let (tell, told) = channel();
    let late = Arc::new(AtomicUsize::new(0));
    let mut kernel = Kernel::new();
    kernel.bundles.register(
        "slow.tools",
        Slow {
            told: Mutex::new(told),
            late: Arc::clone(&late),
        },
    );
    let kernel = Arc::new(kernel);
    let root = Agent::new(
        AgentId::from("kernel_state"),
        None,
        None,
        Map::new(),
        std::path::PathBuf::new(),
        false,
    );
    register(&kernel, Arc::clone(&root));
    kernel.set_root(root);
    let make = |id: &str, at: &str| {
        json!({"type": "create_agent", "handler_module": "slow.tools",
               "parent_id": "kernel_state", "id": id, "at": at})
    };
    let change = json!({"type": "update_agent", "id": "near", "at": "far"});
    // (the call that waits, whether it is refused)
    for (waits, refused) in [
        (make("near", "here"), false),
        (make("away", "far"), true),
        (change, true),
    ] {
        let slow = tokio::spawn(call(Arc::clone(&kernel), waits.clone()));
        tokio::task::yield_now().await;
        let r = call(Arc::clone(&kernel), json!({"type": "reflect"})).await;
        assert!(r.get("error").is_none(), "{r}");
        assert!(!slow.is_finished(), "{waits} did not wait");
        tell.send(()).unwrap();
        let r = slow.await.unwrap();
        assert_eq!(r["error"].is_string(), refused, "{waits}: {r}");
        assert_eq!(late.load(Ordering::SeqCst), 0, "{waits} held up the other");
    }
    // the refused create left nothing, the refused change changed nothing
    assert!(kernel.resolve_target("away").is_none());
    let near = kernel.resolve_target("near").expect("made");
    assert_eq!(near.record().meta.get("at"), Some(&json!("here")));
}
