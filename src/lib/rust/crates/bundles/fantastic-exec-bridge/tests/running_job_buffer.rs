//! A RUNNING JOB HOLDS NO BUFFER OF A LINE'S SIZE.
//!
//! A pipe job's output is read a pipe's worth at a time and a line is put together from
//! those reads, up to 16 MiB. The reader of each of its two pipes held a buffer of that
//! size for as long as the job ran: 32 MiB a running job. The heap is counted (its own
//! test binary, one test).

#![cfg(unix)]

use fantastic_exec_bridge::{ExecBridgeBundle, HANDLER_MODULE};
use fantastic_kernel::{Agent, AgentId, Item, Kernel};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

/// THE LIVE HEAP: every allocation counted in and out.
struct Counting;

static LIVE: AtomicI64 = AtomicI64::new(0);

// SAFETY: every call goes to the system allocator unchanged; only the sizes are
// counted.
unsafe impl std::alloc::GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: std::alloc::Layout) -> *mut u8 {
        LIVE.fetch_add(l.size() as i64, Ordering::Relaxed);
        unsafe { std::alloc::System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: std::alloc::Layout) -> *mut u8 {
        LIVE.fetch_add(l.size() as i64, Ordering::Relaxed);
        unsafe { std::alloc::System.alloc_zeroed(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: std::alloc::Layout) {
        LIVE.fetch_sub(l.size() as i64, Ordering::Relaxed);
        unsafe { std::alloc::System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: std::alloc::Layout, new: usize) -> *mut u8 {
        LIVE.fetch_add(new as i64 - l.size() as i64, Ordering::Relaxed);
        unsafe { std::alloc::System.realloc(p, l, new) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

async fn call(k: &Arc<Kernel>, to: &str, payload: Value) -> Value {
    fantastic_kernel::test_support::send_settled(k, vec![Item::new(AgentId::from(to), payload)])
        .await
        .remove(0)
        .result
}

#[tokio::test]
async fn a_running_pipe_job_holds_no_buffer_of_a_line_s_size() {
    const JOBS: i64 = 4;
    let tmp = tempfile::TempDir::new().unwrap();
    let mut kernel = Kernel::new();
    kernel.bundles.register(HANDLER_MODULE, ExecBridgeBundle);
    let kernel = Arc::new(kernel);
    let root = Agent::new(
        AgentId::from("kernel_state"),
        None,
        None,
        serde_json::Map::new(),
        tmp.path().join(".fantastic"),
        false,
    );
    fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
    kernel.set_root(Arc::clone(&root));
    let made = call(
        &kernel,
        "kernel_state",
        json!({"type": "create_agent", "parent_id": "kernel", "handler_module": HANDLER_MODULE,
               "id": "ex", "cwd": tmp.path().to_string_lossy(), "allowed": [".*"],
               "inherit_env": ["PATH"]}),
    )
    .await;
    assert_eq!(made["id"], "ex", "{made}");
    // one job first: what the first start of a process sets up stays out of the count
    let sleep = json!({"type": "start", "command": "sleep", "args": ["30"]});
    let first = call(&kernel, "ex", sleep.clone()).await;
    assert_eq!(first["status"], "running", "{first}");
    let before = LIVE.load(Ordering::SeqCst);
    for _ in 0..JOBS {
        let ack = call(&kernel, "ex", sleep.clone()).await;
        assert_eq!(ack["status"], "running", "{ack}");
    }
    // each job's pump has opened its two readers once it reads: `status` answers after
    let st = call(&kernel, "ex", json!({"type": "status"})).await;
    assert_eq!(
        st["jobs"].as_array().map(Vec::len),
        Some(JOBS as usize + 1),
        "{st}"
    );
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let each = (LIVE.load(Ordering::SeqCst) - before) / JOBS;
    let stopped = call(&kernel, "ex", json!({"type": "stop"})).await;
    println!("a running pipe job holds {each} bytes; {stopped}");
    assert!(
        each < 1024 * 1024,
        "a running pipe job holds {each} bytes of heap"
    );
}
