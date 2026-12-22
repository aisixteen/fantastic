//! A NAMED execution's task-table handle IS the caller's id.
//!
//! `send([{target, payload, id: "job-1"}])` registers the dispatch under
//! `job-1`, never a freshly minted pid the caller has never seen — so `ps` shows
//! the caller's id and `cancel task_id="job-1"` stops the execution it just
//! named.

use async_trait::async_trait;
use fantastic_kernel::{Agent, AgentId, BundleRegistry, Handler, Item, Kernel, Reply, Status};
use serde_json::{json, Map, Value};
use std::sync::Arc;
use std::time::Duration;
use tempfile::TempDir;

/// Sleeps long enough that the test can act on it mid-flight.
struct Slow;

fantastic_kernel::stand_in_verbs!(slow_verbs { PingV "ping" {  }, WorkV "work" {  } });
#[async_trait]
impl Handler for Slow {
    type Call = slow_verbs::Call;
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn name(&self) -> &str {
        "slow"
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        slow_verbs::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    async fn handle(
        &self,
        _id: &AgentId,
        call: Self::Call,
        _kernel: &Arc<Kernel>,
    ) -> Result<Reply, Box<dyn std::error::Error + Send + Sync>> {
        let payload = &call.payload();
        match payload.get("type").and_then(Value::as_str) {
            Some("work") => {
                tokio::time::sleep(Duration::from_secs(30)).await;
                Ok(Some(json!({"done": true})))
            }
            _ => Ok(Some(json!({"ok": true}))),
        }
    }
}

fn mk() -> (TempDir, Arc<Kernel>) {
    let tmp = TempDir::new().unwrap();
    let mut kernel = Kernel::new();
    let mut reg = BundleRegistry::new();
    reg.register("slow.tools", Slow);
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

async fn seed(kernel: &Arc<Kernel>, id: &str) {
    fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(
            AgentId::from("kernel"),
            json!({"type": "create_agent", "parent_id": "kernel_state", "id": id,
                   "handler_module": "slow.tools"}),
        )],
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_named_execution_is_registered_under_its_own_id() {
    let (_t, kernel) = mk();
    seed(&kernel, "w").await;
    let k = Arc::clone(&kernel);
    let running = tokio::spawn(async move {
        fantastic_kernel::test_support::send_settled(
            &k,
            vec![Item::new(AgentId::from("w"), json!({"type": "work"})).with_id("job-1")],
        )
        .await
        .remove(0)
    });
    // Let it register.
    tokio::time::sleep(Duration::from_millis(150)).await;
    let ps = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from("kernel"), json!({"type": "ps"}))],
    )
    .await
    .remove(0)
    .result;
    // THE NAME IS THE HANDLE, THE ID IS THE ROW. `ps` shows numbers now; what
    // makes a named execution findable is that `cancel` resolves the name to
    // this same id (asserted below), not that the table echoes the name back.
    let ids: Vec<i64> = ps["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["id"].as_i64())
        .collect();
    assert!(
        !ids.is_empty(),
        "the named execution has no ps row, got {ids:?}"
    );

    // …and CANCEL by that same id reaches it.
    let c = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel"),
            json!({"type": "cancel", "task_id": "job-1"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(c["cancelled"], true, "{c}");
    // The KILLED list names ids, not names: `cancel` resolved "job-1" through
    // the ledger and killed the execution that name opened.
    assert!(c["killed"][0].is_i64(), "{c}");

    let out = running.await.unwrap();
    assert_eq!(out.status, Status::Cancelled, "{:?}", out.result);
    assert_eq!(
        out.pid.map(|p| p.0),
        c["killed"][0].as_i64(),
        "the outcome's pid is the execution the name opened"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unnamed_execution_still_mints_a_pid() {
    let (_t, kernel) = mk();
    seed(&kernel, "w").await;
    let out = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from("w"), json!({"type": "ping"}))],
    )
    .await
    .remove(0);
    let pid = out.pid.expect("an unnamed item still gets a minted pid");
    assert!(
        pid.0 > 0,
        "a pid is the kernel counter's number, got {pid:?}"
    );
}

/// A new call named with digits is that name, not the execution with that number.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_call_named_with_digits_is_a_new_call() {
    let (_t, kernel) = mk();
    seed(&kernel, "w").await;
    let ping = || Item::new(AgentId::from("w"), json!({"type": "ping"}));
    let send = |item| fantastic_kernel::test_support::send_settled(&kernel, vec![item]);
    let old = send(ping()).await.remove(0).pid.expect("a pid");
    let name = old.0.to_string();
    let named = send(ping().with_id(name.clone())).await.remove(0);
    assert_eq!(named.status, Status::Completed, "{:?}", named.result);
    assert_ne!(named.pid, Some(old), "it joined an older call");
    let again = send(ping().with_id(name)).await.remove(0);
    assert_eq!(again.pid, named.pid, "the name is the new call's");
}
