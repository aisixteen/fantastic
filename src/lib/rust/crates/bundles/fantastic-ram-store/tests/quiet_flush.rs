//! The kernel's own service loops, against the real `ram_store` — the twin of
//! python `tests/kernel/test_hook_identity_service_tasks_quiet_flush.py`.
//!
//! - `cancel` refuses the execution flusher; `ps` still lists it and it
//!   keeps flushing.
//! - The kernel's own ledger-flush send publishes NOTHING on the state
//!   stream (its rows stay recorded by the flush row) — a long-poll waiter is not
//!   woken; an id block reserved inside the flush is quiet too.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fantastic_kernel::bootstrap::{bootstrap, BootstrapOptions};
use fantastic_kernel::bundle::BundleRegistry;
use fantastic_kernel::test_support::register_root_loader;
use fantastic_kernel::{AgentId, Item, Kernel, Outcome};
use fantastic_ram_store::RamStoreBundle;
use serde_json::{json, Map, Value};

fn seeded() -> Arc<Kernel> {
    let mut reg = BundleRegistry::new();
    register_root_loader(&mut reg);
    reg.register(
        fantastic_ram_store::HANDLER_MODULE,
        RamStoreBundle::default(),
    );
    bootstrap(reg, BootstrapOptions::in_memory())
        .expect("boot")
        .kernel
}

async fn call(k: &Arc<Kernel>, target: &str, payload: Value) -> Outcome {
    fantastic_kernel::test_support::send_settled(k, vec![Item::new(AgentId::from(target), payload)])
        .await
        .remove(0)
}

fn root_id(k: &Arc<Kernel>) -> String {
    k.root().unwrap().id.0.clone()
}

/// A ram_store `memory` under the root, named by the root; the kernel started.
async fn started() -> Arc<Kernel> {
    let k = seeded();
    let r = call(
        &k,
        "kernel",
        json!({
            "type": "create_agent", "parent_id": root_id(&k), "id": "memory",
            "handler_module": "ram_store.tools",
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
    k
}

fn flusher_id(k: &Arc<Kernel>) -> i64 {
    k.tasks
        .rows()
        .into_iter()
        .find(|t| t["verb"] == json!("flush_executions"))
        .expect("the flusher is listed")["id"]
        .as_i64()
        .unwrap()
}

#[tokio::test]
async fn cancel_refuses_the_flusher_and_it_keeps_flushing() {
    let k = started().await;
    let fid = flusher_id(&k);
    let out = call(&k, "kernel", json!({"type": "cancel", "task_id": fid})).await;
    assert_eq!(out.status.as_str(), "errored");
    assert_eq!(
        out.result,
        json!({
            "error": format!("cancel: task {fid} (flush_executions) is a kernel service task — not cancellable"),
            "reason": "bad_arg",
            "hint": "it runs for the life of the kernel and stays listed in ps; kernel_stop ends it",
            "arg": "task_id",
        })
    );
    let ps = call(&k, "kernel", json!({"type": "ps"})).await.result;
    assert!(
        ps["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == json!(fid)),
        "still listed"
    );
    // and still flushing: a new row leaves RAM
    let pid = call(&k, "kernel", json!({"type": "list_agents"}))
        .await
        .pid
        .unwrap()
        .get();
    for _ in 0..100 {
        if !k.rows.contains(pid) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!k.rows.contains(pid), "the flusher kept writing");
}

type Seen = Arc<Mutex<Vec<Value>>>;

fn tap(k: &Arc<Kernel>, seen: &Seen, woken: &Arc<AtomicBool>) -> fantastic_kernel::SubscriberToken {
    let (seen, woken) = (Arc::clone(seen), Arc::clone(woken));
    k.add_state_subscriber(Arc::new(move |v: &Value, _| {
        seen.lock().unwrap().push(v.clone());
        woken.store(true, Ordering::SeqCst); // a long-poll `events` waiter
    }))
}

#[tokio::test]
async fn the_ledger_flush_publishes_nothing_on_the_state_stream() {
    let k = started().await;
    k.flush_executions().await; // start from an empty RAM
    let seen: Seen = Arc::default();
    let woken = Arc::new(AtomicBool::new(false));
    let token = tap(&k, &seen, &woken);
    // the call is answered once its rows are in the store: the flusher has written
    // them (it writes at once); what it left is written by the flush below
    call(&k, "kernel", json!({"type": "list_agents"})).await;
    k.flush_executions().await;
    // the flush wrote to the store and published NOTHING about it: no event names
    // the store (the call's own traffic names the kernel)
    assert!(
        seen.lock().unwrap().iter().all(|e| e["agent_id"] != json!("memory")),
        "{:?}",
        seen.lock().unwrap()
    );
    // the flush is recorded: its own flush row is in the store
    let dump = call(&k, "memory", json!({"type": "dump"})).await.result;
    assert!(dump["tables"]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["row"]["kind"] == json!("flush")));
    seen.lock().unwrap().clear();
    woken.store(false, Ordering::SeqCst);
    // traffic outside the flush still publishes
    call(&k, "kernel", json!({"type": "list_agents"})).await;
    assert!(
        !seen.lock().unwrap().is_empty(),
        "the stream is not muted, only the flush"
    );
    k.remove_state_subscriber(token);
}

#[tokio::test]
async fn an_id_block_reserved_inside_the_flush_is_quiet() {
    let k = started().await;
    k.flush_executions().await;
    let seen: Seen = Arc::default();
    let woken = Arc::new(AtomicBool::new(false));
    let token = tap(&k, &seen, &woken);
    call(&k, "kernel", json!({"type": "list_agents"})).await;
    // the block is spent: the flush row's id — the flush's one mint (its store
    // write is bookkeeping, no call row) — crosses the bound inside the silent
    // flush
    while k.rows.next_id() < k.rows.id_reserved() {
        k.mint_id();
    }
    let before = k.rows.id_reserved();
    // the next call's mints cross the bound (in the call or in the flusher's
    // write, which runs at once)
    call(&k, "kernel", json!({"type": "list_agents"})).await;
    k.flush_executions().await;
    assert!(k.rows.id_reserved() > before);
    // the reservation published nothing about the store
    assert!(
        seen.lock().unwrap().iter().all(|e| e["agent_id"] != json!("memory")),
        "{:?}",
        seen.lock().unwrap()
    );
    // the bound is on the root record (the loader's writer queues it directly)
    assert_eq!(
        k.root().unwrap().record().meta["next_id"],
        json!(k.rows.id_reserved())
    );
    k.remove_state_subscriber(token);
}

/// What reached a watcher's inbox so far: the payload types, in order.
fn drained(rx: &mut fantastic_kernel::inbox::InboxReceiver) -> Vec<String> {
    let mut out = Vec::new();
    while let Some(item) = rx.try_recv() {
        out.push(item.payload["type"].as_str().unwrap_or_default().to_string());
    }
    out
}

#[tokio::test]
async fn a_store_view_s_reflect_does_not_come_back_as_appended() {
    // A view watching the kernel's store reads it; its read is a call, the call rows,
    // the kernel flushes the rows into this store. Were the flush's `appended` to reach
    // the view, it would read again, and loop.
    let k = started().await;
    k.flush_executions().await;
    let view = AgentId::from("_ws_store_view");
    let mut rx = k.ensure_inbox(&view);
    assert!(fantastic_kernel::send::as_operator(k.watch(&AgentId::from("memory"), view.clone())).await.is_none());
    call(&k, "memory", json!({"type": "reflect"})).await;
    k.flush_executions().await;
    assert!(k.rows.is_empty(), "the rows were flushed into the store");
    let got = drained(&mut rx);
    assert!(!got.is_empty() && got.iter().all(|t| t == "reflect"), "only copies of the view's own read: {got:?}");
    // a write that is not the kernel's own still publishes its rows
    call(&k, "memory", json!({"type": "append", "rows": [{"text": "a"}]})).await;
    let got = drained(&mut rx);
    assert!(got.contains(&"appended".to_string()), "{got:?}");
}
