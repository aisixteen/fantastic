//! A `read` HOLDS ITS PAGE, NOT THE FILE.
//!
//! A page of a text file is answered from a file of any size: the file is read a piece
//! at a time for its version, its line count and whether it is text, and only the
//! page's lines are kept. The heap is counted (its own test binary, one test): the most
//! a `read` of a 32 MiB file holds at once must be small next to the file.

use fantastic_file::{FileBundle, HANDLER_MODULE};
use fantastic_kernel::{Agent, AgentId, Item, Kernel};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

/// THE LIVE HEAP and the most it ever was: every allocation counted in and out.
struct Counting;

static LIVE: AtomicI64 = AtomicI64::new(0);
static MOST: AtomicI64 = AtomicI64::new(0);

fn count(by: i64) {
    let now = LIVE.fetch_add(by, Ordering::Relaxed) + by;
    MOST.fetch_max(now, Ordering::Relaxed);
}

// SAFETY: every call goes to the system allocator unchanged; only the sizes are
// counted.
unsafe impl std::alloc::GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: std::alloc::Layout) -> *mut u8 {
        count(l.size() as i64);
        unsafe { std::alloc::System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: std::alloc::Layout) -> *mut u8 {
        count(l.size() as i64);
        unsafe { std::alloc::System.alloc_zeroed(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: std::alloc::Layout) {
        count(-(l.size() as i64));
        unsafe { std::alloc::System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: std::alloc::Layout, new: usize) -> *mut u8 {
        count(new as i64 - l.size() as i64);
        unsafe { std::alloc::System.realloc(p, l, new) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

/// A kernel with one file_bridge `fb` on `tmp/served`.
async fn mk(tmp: &tempfile::TempDir) -> Arc<Kernel> {
    let mut kernel = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
        state_dir: tmp.path().join(".fantastic"),
        work_dir: tmp.path().to_path_buf(),
    });
    kernel
        .bundles
        .register(HANDLER_MODULE, FileBundle::default());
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
    let create = json!({
        "type": "create_agent", "parent_id": "kernel",
        "handler_module": HANDLER_MODULE, "id": "fb",
        "root": tmp.path().join("served").display().to_string(),
        "allow": ["."],
    });
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from("kernel_state"), create)],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["id"], "fb", "{r}");
    kernel
}

async fn call(k: &Arc<Kernel>, payload: Value) -> Value {
    fantastic_kernel::test_support::send_settled(k, vec![Item::new(AgentId::from("fb"), payload)])
        .await
        .remove(0)
        .result
}

/// The most the heap grew over its size at the start of `run`, in bytes.
async fn most_held<T>(run: impl std::future::Future<Output = T>) -> (T, i64) {
    let before = LIVE.load(Ordering::SeqCst);
    MOST.store(before, Ordering::SeqCst);
    let out = run.await;
    (out, MOST.load(Ordering::SeqCst) - before)
}

#[tokio::test]
async fn a_page_of_a_large_file_is_read_without_holding_the_file() {
    const MIB: i64 = 1024 * 1024;
    // 64-byte lines, 32 MiB
    const LINES: usize = 512 * 1024;
    let tmp = tempfile::TempDir::new().unwrap();
    std::fs::create_dir(tmp.path().join("served")).unwrap();
    let line = format!("{}\n", "0123456789abcdef".repeat(4).split_at(63).0);
    std::fs::write(tmp.path().join("served/big.txt"), line.repeat(LINES)).unwrap();
    std::fs::write(tmp.path().join("served/small.txt"), line.repeat(4)).unwrap();
    let k = mk(&tmp).await;
    // what a read costs by itself
    let (r, small) = most_held(call(&k, json!({"type": "read", "path": "small.txt"}))).await;
    assert_eq!(r["total"], 4, "{r}");
    let page = json!({"type": "read", "path": "big.txt", "offset": LINES - 2, "limit": 5});
    let (r, held) = most_held(call(&k, page)).await;
    assert_eq!(r["total"], LINES, "{r}");
    assert_eq!(r["eof"], true, "{r}");
    assert_eq!(r["lines"].as_array().map(Vec::len), Some(2), "{r}");
    assert_eq!(r["lines"][1]["n"], LINES, "{r}");
    assert_eq!(r["lines"][1]["text"], line.trim_end(), "{r}");
    println!("a read of 4 lines held {small} bytes; a page of a 32 MiB file held {held} bytes");
    assert!(
        held < 4 * MIB,
        "a page of a 32 MiB file held {held} bytes at once (a read of 4 lines: {small})"
    );
}
