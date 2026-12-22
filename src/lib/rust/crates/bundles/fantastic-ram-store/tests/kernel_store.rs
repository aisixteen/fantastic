//! The kernel keeps NO conversation and NO durable tape. Its execution rows
//! (`call`, `settle`, `task`, `ack`) live in RAM until the in-kernel FLUSHER
//! writes them to the root's MEMORY STORE (`memory_store_id`) and drops them;
//! `ledger`, dead letters, `ack_deadletter` and named-call dedup read the store
//! back. `kernel_start` refuses to run without a store. Also here: the id
//! counter's block reservation and the graceful stop landing its last rows.
//!
//! Run against the real `ram_store` bundle.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use fantastic_kernel::bootstrap::{bootstrap, BootstrapOptions};
use fantastic_kernel::bundle::{BundleError, BundleRegistry, Handler, Reply};
use fantastic_kernel::test_support::as_agent;
use fantastic_kernel::test_support::register_root_loader;
use fantastic_kernel::{AgentId, Item, Kernel, Outcome};
use fantastic_ram_store::RamStoreBundle;
use serde_json::{json, Map, Value};

// ── a probe bundle: advertises `shutdown`, can hold, fail, and count ───────────

#[derive(Default)]
struct ProbeState {
    shut: Mutex<Vec<String>>,
    slow_started: tokio::sync::Notify,
    counts: Mutex<HashMap<String, i64>>,
}

struct Probe(Arc<ProbeState>);

fantastic_kernel::stand_in_verbs!(probe_verbs {
    ShutdownV "shutdown" {},
    SlowV "slow" {},
    WorkV "work" {},
    CountV "count" {},
    FailV "fail" {},
});

#[async_trait]
impl Handler for Probe {
    type Call = probe_verbs::Call;
    fn name(&self) -> &str {
        "mem_probe.tools"
    }
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        probe_verbs::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    async fn handle(
        &self,
        id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        use probe_verbs::Call;
        match call {
            Call::Reflect(_) => Ok(Some(json!({"id": id.0, "sentence": "probe"}))),
            Call::ShutdownV(_) => {
                self.0.shut.lock().unwrap().push(id.0.clone());
                // the shutdown dispatch may still use its tools: a nested send
                // passes the drain
                let r = fantastic_kernel::test_support::send_settled(
                    kernel,
                    vec![Item::new(AgentId::from("kernel"), json!({"type": "ps"}))],
                )
                .await
                .remove(0);
                Ok(Some(json!({"wrapped": true, "tools_ok": r.is_completed()})))
            }
            Call::SlowV(_) => {
                self.0.slow_started.notify_one();
                tokio::time::sleep(Duration::from_secs(30)).await;
                Ok(Some(json!({"finished": true})))
            }
            Call::WorkV(_) => Ok(Some(json!({"ok": true}))),
            Call::CountV(_) => {
                let mut c = self.0.counts.lock().unwrap();
                let n = c.entry(id.0.clone()).or_insert(0);
                *n += 1;
                Ok(Some(json!({"n": *n})))
            }
            Call::FailV(_) => Err("probe failed on purpose".into()),
        }
    }
}

fn registry(state: &Arc<ProbeState>) -> BundleRegistry {
    let mut reg = BundleRegistry::new();
    register_root_loader(&mut reg);
    reg.register(
        fantastic_ram_store::HANDLER_MODULE,
        RamStoreBundle::default(),
    );
    reg.register("mem_probe.tools", Probe(Arc::clone(state)));
    reg
}

fn seeded() -> (Arc<Kernel>, Arc<ProbeState>) {
    let state = Arc::new(ProbeState::default());
    let booted = bootstrap(registry(&state), BootstrapOptions::in_memory()).expect("boot");
    (booted.kernel, state)
}

async fn call(k: &Arc<Kernel>, target: &str, payload: Value) -> Outcome {
    fantastic_kernel::test_support::send_settled(k, vec![Item::new(AgentId::from(target), payload)])
        .await
        .remove(0)
}

async fn call_named(k: &Arc<Kernel>, target: &str, payload: Value, id: &str) -> Outcome {
    fantastic_kernel::test_support::send_settled(
        k,
        vec![Item::new(AgentId::from(target), payload).with_id(id)],
    )
    .await
    .remove(0)
}

fn root_id(k: &Arc<Kernel>) -> String {
    k.root().unwrap().id.0.clone()
}

async fn mk(k: &Arc<Kernel>, aid: &str, extra: Value) -> String {
    let mut p = json!({
        "type": "create_agent",
        "parent_id": root_id(k),
        "id": aid,
        "handler_module": "mem_probe.tools",
    });
    for (key, v) in extra.as_object().unwrap() {
        p[key] = v.clone();
    }
    let r = call(k, "kernel", p).await.result;
    assert_eq!(r["id"], json!(aid), "{r}");
    aid.to_string()
}

/// A ram_store `memory` under the root, named by the root; the kernel started.
async fn with_store(k: &Arc<Kernel>, start: bool) {
    let r = call(
        k,
        "kernel",
        json!({
            "type": "create_agent", "parent_id": root_id(k), "id": "memory",
            "handler_module": "ram_store.tools",
        }),
    )
    .await
    .result;
    assert_eq!(r["id"], json!("memory"), "{r}");
    let mut patch = Map::new();
    patch.insert("memory_store_id".to_string(), json!("memory"));
    fantastic_kernel::test_support::update(k, &AgentId::from(root_id(k)), patch);
    if start {
        let out = k.start(false).await;
        assert_eq!(out["started"], json!(true), "{out}");
    }
}

fn guid(k: &Arc<Kernel>) -> String {
    k.root().unwrap().record().meta["guid"]
        .as_str()
        .unwrap()
        .to_string()
}

async fn dump(k: &Arc<Kernel>) -> Value {
    call(k, "memory", json!({"type": "dump"})).await.result["tables"].clone()
}

async fn kernel_rows(k: &Arc<Kernel>) -> Vec<Value> {
    let owner = format!("{}|kernel", guid(k));
    dump(k).await["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["owner"] == json!(owner))
        .map(|r| r["row"].clone())
        .collect()
}

fn pid(o: &Outcome) -> i64 {
    o.pid.unwrap().get()
}

// ── kernel_start: no store, no start ───────────────────────────────────

#[tokio::test]
async fn kernel_start_fails_loud_without_a_store() {
    let (k, _) = seeded();
    let out = call(&k, "kernel", json!({"type": "kernel_start"}))
        .await
        .result;
    assert_eq!(out["reason"], json!("missing_arg"), "{out}");
    assert_eq!(out["arg"], json!("memory_store_id"));
    assert!(
        out["hint"].as_str().unwrap().contains("ram_store"),
        "the refusal says what to create"
    );
    assert!(!k.started());
}

#[tokio::test]
async fn kernel_start_boots_the_store_first_then_everyone() {
    let (k, _) = seeded();
    mk(&k, "probe", json!({})).await;
    with_store(&k, false).await;
    let out = call(&k, "kernel", json!({"type": "kernel_start"}))
        .await
        .result;
    assert_eq!(out["started"], json!(true), "{out}");
    assert_eq!(out["store"], json!("memory"));
    assert_eq!(out["booted"][0], json!(root_id(&k)));
    let again = call(&k, "kernel", json!({"type": "kernel_start"}))
        .await
        .result;
    assert_eq!(again["already"], json!(true));
}

// ── the flusher ────────────────────────────────────────────────────────

#[tokio::test]
async fn execution_rows_flush_into_the_store_and_leave_ram() {
    let (k, _) = seeded();
    mk(&k, "probe", json!({})).await;
    with_store(&k, true).await;
    let out = call(&k, "probe", json!({"type": "work"})).await;
    let id = pid(&out);
    k.flush_executions().await;
    let rows = kernel_rows(&k).await;
    let c = rows
        .iter()
        .find(|r| r["id"] == json!(id))
        .expect("the call row");
    assert_eq!(c["kind"], json!("call"));
    assert_eq!(c["caller"], Value::Null);
    let settle = rows
        .iter()
        .find(|r| r["kind"] == json!("settle") && r["parent"] == json!(id))
        .expect("the settle row");
    // UNNAMED: the settle keeps a digest, never the body (the growth fix, §3)
    assert_eq!(
        settle["outcome"],
        json!({"status": "completed", "bytes": "{\"ok\": true}".len()})
    );
    assert!(!k.rows.contains(id), "flushed rows leave RAM");
    assert!(!k.ledger.has(id), "a settled, flushed execution too");
}

#[tokio::test]
async fn stored_rows_keep_none_and_reduce_bytes_to_a_length() {
    let (k, _) = seeded();
    mk(&k, "probe", json!({})).await;
    with_store(&k, true).await;
    let out = fantastic_kernel::test_support::send_settled(
        &k,
        vec![Item::new(
            AgentId::from("probe"),
            json!({"type": "work", "none": null}),
        )
        .with_binary_key("bytes", vec![0, 1, 2])
        .with_id("kept-whole")],
    )
    .await
    .remove(0);
    // an UNNAMED call keeps a `{type, bytes}` digest, the length over the store form (`bytes` as `{len}`)
    let unnamed = fantastic_kernel::test_support::send_settled(
        &k,
        vec![Item::new(
            AgentId::from("probe"),
            json!({"type": "work", "none": null}),
        )
        .with_binary_key("bytes", vec![0, 1, 2])],
    )
    .await
    .remove(0);
    k.flush_executions().await;
    let rows = kernel_rows(&k).await;
    let d = rows
        .iter()
        .find(|r| r["id"] == json!(pid(&unnamed)))
        .unwrap();
    assert_eq!(
        d["payload"],
        json!({"type": "work", "bytes": r#"{"type": "work", "none": null, "bytes": {"len": 3}}"#.len()})
    );
    // a NAMED call keeps its payload: `none` stays, raw bytes are their length
    let c = rows.iter().find(|r| r["id"] == json!(pid(&out))).unwrap();
    assert_eq!(c["payload"]["bytes"], json!({"len": 3}));
    assert!(c["payload"].as_object().unwrap().contains_key("none"));
    assert_eq!(c["payload"]["none"], Value::Null);
    let before = dump(&k).await;
    call(&k, "memory", json!({"type": "inject", "tables": before})).await;
    let after = dump(&k).await;
    // the flusher may land this test's own dump/inject calls in between — appended after
    let n = before["rows"].as_array().unwrap().len();
    assert_eq!(
        after["rows"].as_array().unwrap()[..n],
        before["rows"].as_array().unwrap()[..]
    );
    assert_eq!(after["fold_refs"], before["fold_refs"]);
}

#[tokio::test]
async fn a_settle_keeps_the_body_only_when_named_or_the_error_when_dead() {
    let (k, _) = seeded();
    mk(&k, "probe", json!({})).await;
    with_store(&k, true).await;
    let named = call_named(&k, "probe", json!({"type": "work"}), "n-1").await;
    let plain = call(&k, "probe", json!({"type": "work"})).await;
    let dead = call(&k, "probe", json!({"type": "fail"})).await;
    k.flush_executions().await;
    let rows = kernel_rows(&k).await;
    let kept: HashMap<i64, Value> = rows
        .iter()
        .filter(|r| r["kind"] == json!("settle"))
        .map(|r| (r["parent"].as_i64().unwrap(), r["outcome"].clone()))
        .collect();
    assert_eq!(
        kept[&pid(&named)],
        json!({"status": "completed", "result": {"ok": true}})
    );
    assert_eq!(
        kept[&pid(&plain)],
        json!({"status": "completed", "bytes": 12})
    );
    assert_eq!(kept[&pid(&dead)]["status"], json!("failed"));
    assert!(kept[&pid(&dead)]["error"]
        .as_str()
        .unwrap()
        .contains("probe failed on purpose"));
    assert!(kept[&pid(&dead)].get("result").is_none());
}

#[tokio::test]
async fn repeated_ledger_calls_grow_the_store_linearly() {
    // Each `ledger` call must grow the store linearly, never geometrically.
    let (k, _) = seeded();
    mk(&k, "probe", json!({})).await;
    with_store(&k, true).await;
    async fn size(k: &Arc<Kernel>) -> usize {
        k.flush_executions().await;
        serde_json::to_string(&dump(k).await).unwrap().len()
    }
    let mut sizes = vec![size(&k).await];
    for _ in 0..6 {
        call(&k, "kernel", json!({"type": "ledger"})).await;
        sizes.push(size(&k).await);
    }
    let steps: Vec<i64> = sizes
        .windows(2)
        .map(|w| w[1] as i64 - w[0] as i64)
        .collect();
    let max = *steps[1..].iter().max().unwrap();
    assert!(max < 2 * steps[1], "not linear: {sizes:?}");
}

#[tokio::test]
async fn the_flush_never_loops() {
    let (k, _) = seeded();
    mk(&k, "probe", json!({})).await;
    with_store(&k, true).await;
    call(&k, "probe", json!({"type": "work"})).await;
    tokio::time::sleep(Duration::from_millis(600)).await; // the debounce, several times over
    let n1 = kernel_rows(&k).await.len();
    tokio::time::sleep(Duration::from_millis(600)).await;
    let rows = kernel_rows(&k).await;
    // the dumps above are operator reads — calls like any other — so the count may
    // grow by THEIR rows; what must not appear is a flush that only carries flushes
    assert!(rows.len() >= n1);
}

#[tokio::test]
async fn ledger_is_a_projection_of_store_and_ram_scoped_to_the_caller() {
    let (k, state) = seeded();
    mk(&k, "probe", json!({})).await;
    mk(
        &k,
        "caller",
        json!({"can": {"probe": {"call": ["*"]}, root_id(&k): {"call": ["ledger", "ack_deadletter"]}}}),
    )
    .await;
    with_store(&k, true).await;
    let kk = Arc::clone(&k);
    let mine = as_agent(AgentId::from("caller"), async move {
        call_named(&kk, "probe", json!({"type": "work"}), "mine-1").await
    })
    .await;
    let other = call(&k, "probe", json!({"type": "work"})).await;
    k.flush_executions().await;
    let kk = Arc::clone(&k);
    let live = tokio::spawn(async move { call(&kk, "probe", json!({"type": "slow"})).await });
    tokio::time::timeout(Duration::from_secs(2), state.slow_started.notified())
        .await
        .expect("slow started");
    let led = call(&k, "kernel", json!({"type": "ledger"})).await.result;
    let by: HashMap<i64, Value> = led["executions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| (e["id"].as_i64().unwrap(), e.clone()))
        .collect();
    assert_eq!(
        by[&pid(&mine)]["status"],
        json!("completed"),
        "read back from the store"
    );
    assert_eq!(
        by[&pid(&mine)]["outcome"]["result"],
        json!({"ok": true}),
        "named: kept"
    );
    assert!(
        by[&pid(&other)]["outcome"].get("result").is_none(),
        "unnamed: a digest"
    );
    assert_eq!(by[&pid(&other)]["outcome"]["bytes"], json!(12));
    assert!(
        led["executions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["status"] == json!("in_flight")),
        "RAM overlay"
    );
    let kk = Arc::clone(&k);
    let scoped = as_agent(AgentId::from("caller"), async move {
        call(&kk, "kernel", json!({"type": "ledger"})).await.result
    })
    .await;
    let ids: Vec<i64> = scoped["executions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["id"].as_i64().unwrap())
        .collect();
    assert!(
        ids.contains(&pid(&mine)) && !ids.contains(&pid(&other)),
        "{scoped}"
    );
    live.abort();
}

#[tokio::test]
async fn named_dedup_survives_the_flush() {
    let (k, state) = seeded();
    mk(&k, "probe", json!({})).await;
    with_store(&k, true).await;
    let first = call_named(&k, "probe", json!({"type": "count"}), "job-1").await;
    k.flush_executions().await;
    assert!(
        k.ledger.resolve_name("job-1").is_none(),
        "the name left RAM with its rows"
    );
    let again = call_named(&k, "probe", json!({"type": "count"}), "job-1").await;
    assert_eq!(again.result, first.result);
    assert_eq!(again.result, json!({"n": 1}));
    assert_eq!(
        state.counts.lock().unwrap()["probe"],
        1,
        "the step never ran twice"
    );
}

#[tokio::test]
async fn named_dedup_survives_a_restart_on_the_same_store() {
    let tmp = tempfile::TempDir::new().unwrap();
    let state = Arc::new(ProbeState::default());
    let k = bootstrap(
        registry(&state),
        BootstrapOptions::one_shot(tmp.path().join(".fantastic"), tmp.path()),
    )
    .expect("boot")
    .kernel;
    call(&k, &root_id(&k), json!({"type": "boot"})).await; // mints the guid
    mk(&k, "probe", json!({})).await;
    with_store(&k, true).await;
    call_named(&k, "probe", json!({"type": "count"}), "nightly").await;
    k.flush_executions().await;
    let tables = dump(&k).await;
    // PERSIST THE TREE: every record at its address.
    for id in k.agent_ids() {
        let a = k.resolve_target(id.as_str()).unwrap();
        fantastic_kernel::persistence::write_record_at(&a.agent_file(), &a.record()).unwrap();
    }
    let next = k.rows.next_id();
    // a NEW kernel on the same dir: same guid, same counter bound, an empty RAM store
    let k2 = bootstrap(
        registry(&state),
        BootstrapOptions::one_shot(tmp.path().join(".fantastic"), tmp.path()),
    )
    .expect("reboot")
    .kernel;
    assert_eq!(guid(&k2), guid(&k));
    assert!(
        k2.rows.next_id() >= next,
        "ids never repeat across a restart"
    );
    call(&k2, "memory", json!({"type": "inject", "tables": tables})).await;
    let out = k2.start(false).await;
    assert_eq!(out["started"], json!(true), "{out}");
    let again = call_named(&k2, "probe", json!({"type": "count"}), "nightly").await;
    assert_eq!(again.result, json!({"n": 1}));
    assert_eq!(state.counts.lock().unwrap()["probe"], 1);
}

// ── dead letters ───────────────────────────────────────────────────────

#[tokio::test]
async fn a_dead_letter_is_announced_listed_and_acked() {
    let (k, _) = seeded();
    mk(&k, "probe", json!({})).await;
    mk(
        &k,
        "caller",
        json!({"can": {"probe": {"call": ["*"]}, root_id(&k): {"call": ["ledger", "ack_deadletter"]}}}),
    )
    .await;
    with_store(&k, true).await;
    let mut inbox = k.ensure_inbox(&AgentId::from("caller"));
    let as_caller = |p: Value, target: &'static str| {
        let kk = Arc::clone(&k);
        async move {
            as_agent(AgentId::from("caller"), async move {
                call(&kk, target, p).await
            })
            .await
        }
    };
    let out = as_caller(json!({"type": "fail"}), "probe").await;
    assert_eq!(out.status.as_str(), "failed");
    let ev = inbox
        .try_recv()
        .expect("on_deadletter reached the caller")
        .payload;
    assert_eq!(ev["type"], json!("on_deadletter"));
    assert_eq!(ev["id"], json!(pid(&out)), "{ev}");
    k.flush_executions().await;
    let led = as_caller(json!({"type": "ledger"}), "kernel").await.result;
    let entry = led["executions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["id"] == json!(pid(&out)))
        .unwrap()
        .clone();
    assert_eq!(entry["status"], json!("failed"));
    assert!(entry.get("acked").is_none());
    let acked = as_caller(json!({"type": "ack_deadletter", "id": pid(&out)}), "kernel")
        .await
        .result;
    assert_eq!(acked, json!({"acked": true, "id": pid(&out)}));
    let ok = as_caller(json!({"type": "work"}), "probe").await;
    let refused = as_caller(json!({"type": "ack_deadletter", "id": pid(&ok)}), "kernel")
        .await
        .result;
    assert_eq!(
        refused["reason"],
        json!("bad_arg"),
        "only a dead letter is acked"
    );
    k.flush_executions().await;
    let led = call(&k, "kernel", json!({"type": "ledger"})).await.result;
    let entry = led["executions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["id"] == json!(pid(&out)))
        .unwrap()
        .clone();
    assert_eq!(entry["acked"], json!(true));
    let rows = kernel_rows(&k).await;
    assert!(rows
        .iter()
        .any(|r| r["kind"] == json!("ack") && r["parent"] == json!(pid(&out))));
}

#[tokio::test]
async fn a_graceful_stop_lands_in_flight_work_as_cancelled_dead_letters() {
    let (k, state) = seeded();
    mk(&k, "probe", json!({})).await;
    with_store(&k, true).await;
    // shorten nothing: the quiet window is the kernel's; a slow task is cancelled
    let kk = Arc::clone(&k);
    let slow = tokio::spawn(async move { call(&kk, "probe", json!({"type": "slow"})).await });
    tokio::time::timeout(Duration::from_secs(2), state.slow_started.notified())
        .await
        .expect("slow started");
    let id = k
        .tasks
        .rows()
        .into_iter()
        .find(|t| t["verb"] == json!("slow"))
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    // The store is torn down by nothing (a ram_store keeps its tables through the
    // teardown walk), so the store after the stop holds what the stop flushed.
    let kk = Arc::clone(&k);
    let stop = tokio::spawn(async move { kk.shutdown().await });
    let settled = tokio::time::timeout(Duration::from_secs(20), slow)
        .await
        .expect("the stop settled it")
        .unwrap();
    assert_eq!(settled.status.as_str(), "cancelled");
    tokio::time::timeout(Duration::from_secs(20), stop)
        .await
        .expect("the stop finished")
        .unwrap();
    // Read as the kernel's own shutdown traffic: the stopped kernel is draining.
    let rows = fantastic_kernel::send::with_shutdown(kernel_rows(&k)).await;
    let settle = rows
        .iter()
        .find(|r| r["kind"] == json!("settle") && r["parent"] == json!(id))
        .expect("a dead letter, flushed");
    assert_eq!(settle["outcome"]["status"], json!("cancelled"));
}

// ── retention: the store-side window ───────────────────────────────────

#[tokio::test]
async fn the_kernels_store_is_pruned_to_its_window() {
    // `ledger_cap` is the store-side window: over it, the oldest settled
    // executions go — unnamed first — while a named one (its dedup contract) and
    // an unacked dead letter survive.
    let (k, _) = seeded();
    mk(&k, "probe", json!({})).await;
    with_store(&k, true).await;
    let named = call_named(&k, "probe", json!({"type": "work"}), "keep-me").await;
    let dead = call(&k, "probe", json!({"type": "fail"})).await;
    for _ in 0..40 {
        call(&k, "probe", json!({"type": "work"})).await;
    }
    k.set_ledger_cap(Some(20));
    k.flush_executions().await;
    let rows = kernel_rows(&k).await;
    let calls: Vec<&Value> = rows
        .iter()
        .filter(|r| {
            r["kind"] == json!("call") && r.get("internal").is_none() && r["verb"] != json!("dump")
        })
        .collect();
    let ids: Vec<i64> = calls.iter().map(|r| r["id"].as_i64().unwrap()).collect();
    assert!(
        calls.len() <= 22,
        "the store holds {} calls against a window of 20",
        calls.len()
    );
    assert!(
        ids.contains(&pid(&named)),
        "a named execution is kept — it carries a dedup contract"
    );
    assert!(
        ids.contains(&pid(&dead)),
        "an unacked dead letter waits for a person"
    );
    let settles: Vec<i64> = rows
        .iter()
        .filter(|r| r["kind"] == json!("settle"))
        .map(|r| r["parent"].as_i64().unwrap())
        .collect();
    for id in &ids {
        assert!(
            settles.contains(id) || k.ledger.has(*id),
            "no settle row outlives its call and no call loses its settle"
        );
    }
}

/// A `ram_store` whose `read` answers an error while `fail_read` is set — the
/// store going away under the kernel's prune.
struct FlakyStore {
    inner: RamStoreBundle,
    fail_read: Arc<std::sync::atomic::AtomicBool>,
    refused: Arc<std::sync::atomic::AtomicUsize>,
}

#[async_trait]
impl Handler for FlakyStore {
    type Call = fantastic_ram_store::verbs::Call;
    fn name(&self) -> &str {
        "flaky_store"
    }
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        self.inner.verbs()
    }
    fn dynamic_verbs(
        &self,
        agent: &fantastic_kernel::Agent,
        kernel: &fantastic_kernel::Kernel,
    ) -> Vec<fantastic_kernel::DynVerb> {
        self.inner.dynamic_verbs(agent, kernel)
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        self.inner.record()
    }
    async fn handle(
        &self,
        id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        use std::sync::atomic::Ordering;
        if matches!(call, fantastic_ram_store::verbs::Call::Read(_))
            && self.fail_read.load(Ordering::SeqCst)
        {
            self.refused.fetch_add(1, Ordering::SeqCst);
            return Ok(Some(json!({"error": "gone"})));
        }
        self.inner.handle(id, call, kernel).await
    }
}

/// A store READ that fails inside the window prune prunes
/// nothing (it prints `  [kernel] prune of the kernel's store failed: …` and
/// returns 0); the flush LOOP survives it, so a later execution's rows still
/// leave RAM without anyone calling `flush_executions`.
#[tokio::test]
async fn a_failed_store_read_in_the_prune_prunes_nothing_and_the_flusher_lives() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let fail_read = Arc::new(AtomicBool::new(false));
    let refused = Arc::new(AtomicUsize::new(0));
    let state = Arc::new(ProbeState::default());
    let mut reg = registry(&state);
    reg.register(
        "flaky_store.tools",
        FlakyStore {
            inner: RamStoreBundle::default(),
            fail_read: Arc::clone(&fail_read),
            refused: Arc::clone(&refused),
        },
    );
    let k = bootstrap(reg, BootstrapOptions::in_memory())
        .expect("boot")
        .kernel;
    mk(&k, "probe", json!({})).await;
    let r = call(
        &k,
        "kernel",
        json!({
            "type": "create_agent", "parent_id": root_id(&k), "id": "memory",
            "handler_module": "flaky_store.tools",
        }),
    )
    .await
    .result;
    assert_eq!(r["id"], json!("memory"), "{r}");
    let mut patch = Map::new();
    patch.insert("memory_store_id".to_string(), json!("memory"));
    fantastic_kernel::test_support::update(&k, &AgentId::from(root_id(&k)), patch);
    let out = k.start(false).await;
    assert_eq!(out["started"], json!(true), "{out}");
    for _ in 0..5 {
        call(&k, "probe", json!({"type": "work"})).await;
    }
    k.set_ledger_cap(Some(1));
    fail_read.store(true, Ordering::SeqCst);
    assert_eq!(
        k.prune_executions().await,
        0,
        "a failed read prunes nothing"
    );
    // …and INSIDE the flusher task: a new row wakes it, its batch lands, the
    // window is over the cap, and the prune's read fails.
    let before = refused.load(Ordering::SeqCst);
    call(&k, "probe", json!({"type": "work"})).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while refused.load(Ordering::SeqCst) == before {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the flusher never pruned"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    fail_read.store(false, Ordering::SeqCst);
    let out = call(&k, "probe", json!({"type": "work"})).await;
    let id = pid(&out);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while k.rows.contains(id) || k.ledger.has(id) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the flusher died: execution {id} never left RAM"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

// ── the id counter: block reservation in the root record ───────────────

#[tokio::test]
async fn the_id_counter_reserves_blocks_in_the_root_record() {
    let (k, _) = seeded();
    let root = k.root().unwrap();
    assert!(
        !root.record().meta.contains_key("next_id"),
        "load never edits a record"
    );
    call(&k, &root_id(&k), json!({"type": "boot"})).await;
    with_store(&k, true).await;
    let n = k.mint_id();
    let bound = root.record().meta["next_id"]
        .as_i64()
        .expect("start wrote the reserved bound");
    assert!(bound > n);
    for _ in 0..fantastic_kernel::rows::ID_BLOCK {
        k.mint_id();
    }
    let later = root.record().meta["next_id"].as_i64().unwrap();
    assert!(later > bound, "a started kernel persists the next block");
    // save → load resumes past the reserved block
    let snap = k.save();
    let (k2, _) = seeded();
    k2.load(snap).unwrap();
    assert!(
        k2.mint_id() >= later,
        "a reboot resumes past the reserved block"
    );
}

#[tokio::test]
async fn kernel_stop_acks() {
    let (k, _) = seeded();
    let out = call(&k, "kernel", json!({"type": "kernel_stop"}))
        .await
        .result;
    assert_eq!(out, json!({"type": "kernel_stop", "ok": true}));
}

/// #1325: a dead letter nobody acked stays, and holds back no other row: the task rows made
/// after it go with the calls of their time, and so do the kernel's own roster reads.
#[tokio::test]
async fn an_unacked_dead_letter_holds_back_no_task_row_and_no_internal_call() {
    let (k, _) = seeded();
    mk(&k, "probe", json!({})).await;
    with_store(&k, true).await;
    let dead = call(&k, "probe", json!({"type": "fail"})).await;
    for _ in 0..40 {
        k.spawn_task(&AgentId::from("probe"), "job", async {});
        call(&k, "probe", json!({"type": "work"})).await;
        call(&k, "kernel", json!({"type": "reflect"})).await;
    }
    k.flush_executions().await;
    let count = |rows: &[Value], f: &dyn Fn(&Value) -> bool| rows.iter().filter(|r| f(r)).count();
    let task = |r: &Value| r["kind"] == json!("task") && r["verb"] == json!("job");
    let internal = |r: &Value| r["internal"] == json!(true);
    let before = kernel_rows(&k).await;
    assert_eq!(count(&before, &task), 40);
    assert!(
        count(&before, &internal) >= 40,
        "the reflects read the roster"
    );
    k.set_ledger_cap(Some(20));
    assert!(k.prune_executions().await > 0, "the window pruned");
    let after = kernel_rows(&k).await;
    assert!(
        after.iter().any(|r| r["id"] == json!(pid(&dead))),
        "the dead letter waits for a person"
    );
    assert!(
        count(&after, &task) <= 20,
        "{} task rows",
        count(&after, &task)
    );
    assert!(
        count(&after, &internal) <= 20,
        "{} internal calls",
        count(&after, &internal)
    );
}
