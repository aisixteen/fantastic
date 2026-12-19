//! #1000: what a FLUSHED call row keeps of its payload. An unnamed call that did not
//! die keeps a `{type, bytes}` digest; a named call and a dead letter keep the whole
//! payload. The kernel is never started, so nothing flushes until the test calls
//! `flush_executions` — after the calls settled, with their outcome stamped.

use fantastic_kernel::bootstrap::{bootstrap, BootstrapOptions};
use fantastic_kernel::{AgentId, BundleError, BundleRegistry, Handler, Item, Kernel, Reply};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fantastic_kernel::stand_in_verbs!(work_verbs {
    Ping "ping" { text: Option<String> },
    Work "work" { text: Option<String> },
});

struct Work;

#[async_trait::async_trait]
impl Handler for Work {
    type Call = work_verbs::Call;
    fn name(&self) -> &str {
        "work"
    }
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        work_verbs::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    async fn handle(
        &self,
        _id: &AgentId,
        call: Self::Call,
        _k: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        use work_verbs::Call;
        Ok(Some(match call {
            Call::Work(_) => {
                tokio::time::sleep(Duration::from_secs(30)).await;
                json!({"done": true})
            }
            Call::Ping(_) => json!({"ok": true}),
            Call::Reflect(_) => json!({"sentence": "work"}),
        }))
    }
}

fantastic_kernel::stand_in_verbs!(store_verbs {
    Read "read" {
        limit: Option<i64>,
        after: Option<serde_json::Value>,
        kinds: Option<serde_json::Value>,
        ids: Option<serde_json::Value>,
        r#match: Option<serde_json::Value>,
    },
    Append "append" { rows: Vec<serde_json::Value> },
    Prune "prune" { ids: Vec<serde_json::Value> },
});

/// A memory store that keeps the rows it was given, as the kernel wrote them.
struct Keep(Arc<Mutex<Vec<Value>>>);

#[async_trait::async_trait]
impl Handler for Keep {
    type Call = store_verbs::Call;
    fn name(&self) -> &str {
        "store"
    }
    fn man(&self) -> &'static str {
        "A test store that remembers what it was handed."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        store_verbs::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    async fn handle(
        &self,
        _id: &AgentId,
        call: Self::Call,
        _k: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        use store_verbs::Call;
        Ok(Some(match call {
            Call::Read(_) => json!({"rows": [], "next": null}),
            Call::Append(a) => {
                let n = a.rows.len();
                self.0.lock().unwrap().extend(a.rows);
                json!({"appended": n})
            }
            Call::Prune(a) => json!({"pruned": a.ids.len()}),
            Call::Reflect(_) => json!({"sentence": "store"}),
        }))
    }
}

async fn create(k: &Arc<Kernel>, payload: Value) {
    let out = fantastic_kernel::test_support::send_settled(k, vec![Item::new("kernel", payload)])
        .await
        .remove(0);
    assert!(out.result.get("error").is_none(), "{}", out.result);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_flushed_call_row_keeps_a_digest_unless_named_or_dead() {
    let kept = Arc::new(Mutex::new(Vec::new()));
    let mut reg = BundleRegistry::new();
    reg.register("work.tools", Work);
    reg.register("keep.store", Keep(Arc::clone(&kept)));
    fantastic_kernel::test_support::register_root_loader(&mut reg);
    let k = Arc::clone(
        &bootstrap(reg, BootstrapOptions::in_memory())
            .expect("boot")
            .kernel,
    );
    create(&k, json!({"type": "create_agent", "parent_id": "kernel", "handler_module": "keep.store", "id": "memory"})).await;
    create(&k, json!({"type": "create_agent", "parent_id": "kernel", "handler_module": "work.tools", "id": "w"})).await;
    fantastic_kernel::test_support::use_memory_store(&k, &AgentId::from("memory"));
    let big = "x".repeat(5000);
    let ping = json!({"type": "ping", "text": big});
    let sent = |item: Item| fantastic_kernel::test_support::send_settled(&k, vec![item]);
    let plain = sent(Item::new("w", ping.clone())).await.remove(0);
    assert_eq!(plain.result, json!({"ok": true}));
    sent(Item::new("w", ping.clone()).with_id("job-1")).await;
    let dead = sent(Item::new("w", json!({"type": "work", "text": big})).with_timeout(0.05))
        .await
        .remove(0);
    assert_eq!(dead.status.as_str(), "timed_out", "{}", dead.result);

    let flushed = k.flush_executions().await;
    assert!(flushed.get("error").is_none(), "{flushed}");
    let rows = kept.lock().unwrap().clone();
    let call_of = |verb: &str, name: Option<&str>| {
        rows.iter()
            .find(|r| {
                r["kind"] == "call"
                    && r["agent"] == "w"
                    && r["verb"] == verb
                    && r.get("name").and_then(Value::as_str) == name
            })
            .unwrap_or_else(|| {
                panic!(
                    "no flushed {verb} call row named {name:?} in {}",
                    Value::Array(rows.clone())
                )
            })
            .clone()
    };
    // the length the settle rows count by: `py_json_dumps` separators (", " and ": ")
    let bytes = fantastic_bundle::py_json_dumps_len(&ping, true);
    assert_eq!(bytes, serde_json::to_string(&ping).unwrap().len() + 3);
    // unnamed, completed: a digest
    let unnamed = call_of("ping", None);
    assert_eq!(
        unnamed["payload"],
        json!({"type": "ping", "bytes": bytes}),
        "{unnamed}"
    );
    // named: the whole payload (dedup reads it back)
    assert_eq!(call_of("ping", Some("job-1"))["payload"], ping);
    // dead at the flush (this kernel is not started: the flush runs after the settle):
    // the whole payload. A started kernel's flusher can write the row before the settle.
    assert_eq!(
        call_of("work", None)["payload"],
        json!({"type": "work", "text": big})
    );
}
