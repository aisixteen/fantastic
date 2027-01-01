//! THE JOBS OF AN EXEC AGENT, as the agent list tells its view of them (#1522): a job that
//! started or ended, and none of what it prints. So the view holds no watch on the exec agent,
//! and a terminal is paused only for a viewer that reads it.
#![cfg(unix)]

use std::sync::Arc;
use std::time::Duration;

use fantastic_agents::{AgentsBundle, HANDLER_MODULE};
use fantastic_exec_bridge::{test_support::started, ExecBridgeBundle};
use fantastic_kernel::inbox::InboxReceiver;
use fantastic_kernel::{test_support, Agent, AgentId, Item, Kernel};
use serde_json::{json, Map, Value};

const PRINTED: usize = 500_000;

fn kernel() -> Arc<Kernel> {
    let mut kernel = Kernel::new();
    kernel.bundles.register(HANDLER_MODULE, AgentsBundle);
    kernel
        .bundles
        .register(fantastic_exec_bridge::HANDLER_MODULE, ExecBridgeBundle);
    let kernel = Arc::new(kernel);
    let mut exec = Map::new();
    exec.insert("allowed".into(), json!([".*"]));
    exec.insert("cwd".into(), json!(std::env::temp_dir()));
    exec.insert("env".into(), json!({"PATH": "/usr/bin:/bin"}));
    for (id, bundle, parent, meta) in [
        ("root", None, None, Map::new()),
        ("agents", Some(HANDLER_MODULE), Some("root"), Map::new()),
        (
            "box",
            Some(fantastic_exec_bridge::HANDLER_MODULE),
            Some("root"),
            exec,
        ),
    ] {
        let agent = Agent::new(
            AgentId::from(id),
            bundle.map(str::to_string),
            parent.map(AgentId::from),
            meta,
            std::path::PathBuf::new(),
            false,
        );
        test_support::register(&kernel, Arc::clone(&agent));
        if id == "root" {
            kernel.set_root(agent);
        }
    }
    kernel
}

async fn call(kernel: &Arc<Kernel>, id: &str, p: Value) -> Value {
    test_support::send_settled(kernel, vec![Item::new(AgentId::from(id), p)])
        .await
        .remove(0)
        .result
}

/// A reader of `of`'s events, as a page's watch is one.
async fn watch(kernel: &Arc<Kernel>, of: &str, reader: &str) -> InboxReceiver {
    let rx = kernel.ensure_inbox(&AgentId::from(reader));
    let refused = fantastic_kernel::send::as_operator(
        kernel.watch(&AgentId::from(of), AgentId::from(reader)),
    )
    .await;
    assert_eq!(refused, None);
    rx
}

/// The next event that is not a copy of a call; the bound only ends a test that would hang.
async fn next(rx: &mut InboxReceiver) -> Value {
    tokio::time::timeout(Duration::from_secs(20), rx.recv())
        .await
        .expect("an event came")
        .expect("the inbox is open")
        .into_payload()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_list_tells_a_job_that_started_or_ended_and_nothing_it_prints() {
    let k = kernel();
    assert_eq!(
        call(&k, "agents", json!({"type": "boot"})).await,
        json!({"following": true})
    );
    let mut page = watch(&k, "agents", "page").await;
    let _view = watch(&k, "box", "view").await;
    let told = |phase: &str| json!({"type": "status_changed", "agent": "box", "phase": phase});

    let print = format!("read go; head -c {PRINTED} /dev/zero | tr '\\0' x; echo LAST");
    let job = started(
        &k,
        &AgentId::from("box"),
        json!({"type": "start", "command": "/bin/sh", "args": ["-c", print],
               "pty": {"cols": 80, "rows": 24}}),
    )
    .await["job_id"]
        .clone();
    assert_eq!(next(&mut page).await, told("running"));
    // the terminal's view reads it, then it is closed: the list is the only one left
    call(&k, "box", json!({"type": "ack", "job_id": job, "chars": 0})).await;
    k.unwatch(&AgentId::from("box"), &AgentId::from("view"))
        .await;
    let mut other = watch(&k, "box", "other").await;
    call(
        &k,
        "box",
        json!({"type": "write", "job_id": job, "data": "go\n"}),
    )
    .await;
    // the program goes on to its end, far past what an unread viewer may owe
    assert_eq!(next(&mut page).await, told("done"));

    // a watcher of the exec agent itself takes all of it
    let mut printed = 0;
    loop {
        let ev = next(&mut other).await;
        match ev["type"].as_str() {
            Some("output") => printed += ev["data"].as_str().unwrap().len(),
            Some("job_done") => break,
            _ => {}
        }
    }
    assert!(printed > PRINTED, "{printed}");
    while let Some(ev) = page.try_recv() {
        panic!("the page was told more: {}", ev.payload);
    }
    // an exec agent has no state of a chat
    assert_eq!(
        call(&k, "agents", json!({"type": "reflect"})).await["phases"],
        json!({})
    );
}
