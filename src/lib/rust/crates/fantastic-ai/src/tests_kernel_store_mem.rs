//! #1000: the kernel's own store (a `ram_store`) holds what a flushed call row keeps of
//! its payload. The chat here runs over a provider agent (its `complete` call carries
//! the whole `messages`), its history ~1 MB, 200 passes; the live heap is read through a
//! counting global allocator after a warm-up and again at the end. An unnamed call keeps
//! a `{type, bytes}` digest, so the growth stays under 128 KiB per pass (it was ~1.5 MB
//! per pass while the row kept the whole payload).
//! The counter counts only the threads of the runtime the test builds, so the lib's other
//! tests, running in parallel on their own threads, do not move the reading.

use super::*;
use fantastic_kernel::test_support::as_agent;
use fantastic_kernel::{AgentId, Item, Kernel};
use serde_json::{json, Value};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::Arc;
use tempfile::TempDir;

/// The system allocator, counting the bytes live per counter on the threads that set
/// `COUNTED` (0 = not counted, `n` = counter `n - 1`): each test's runtime has its own.
struct Counting;
const COUNTERS: usize = 1;
static LIVE: [AtomicIsize; COUNTERS] = [const { AtomicIsize::new(0) }; COUNTERS];

thread_local! {
    static COUNTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn counter() -> Option<&'static AtomicIsize> {
    match COUNTED.try_with(std::cell::Cell::get).unwrap_or(0) {
        0 => None,
        n => Some(&LIVE[n - 1]),
    }
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        if let Some(c) = counter() {
            c.fetch_add(l.size() as isize, Ordering::Relaxed);
        }
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        if let Some(c) = counter() {
            c.fetch_sub(l.size() as isize, Ordering::Relaxed);
        }
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        if let Some(c) = counter() {
            c.fetch_add(n as isize - l.size() as isize, Ordering::Relaxed);
        }
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

fn live_kb() -> isize {
    counter()
        .expect("read on a counted thread")
        .load(Ordering::Relaxed)
        / 1024
}

/// The lowest reading of a short while: a pass that settled holds its request (some MB) for a
/// few more milliseconds, and a reading in them says nothing of what stays.
async fn standing_kb() -> isize {
    let mut low = live_kb();
    for _ in 0..8 {
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        low = low.min(live_kb());
    }
    low
}

const PASSES: usize = 200;
const WARMUP: usize = 20;

/// Make `kmem` (of `handler_module`) the kernel's own store and start the kernel on it.
async fn kernel_store(kernel: &Arc<Kernel>, handler_module: &str) {
    let create = json!({"type": "create_agent", "parent_id": "kernel_state", "handler_module": handler_module, "id": "kmem"});
    let made = fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(AgentId::from("kernel_state"), create)],
    )
    .await
    .remove(0)
    .result;
    assert!(made.get("error").is_none(), "{made}");
    let set = fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(
            AgentId::from("kernel"),
            json!({"type": "update_agent", "id": "kernel_state", "memory_store_id": "kmem"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert!(set.get("error").is_none(), "{set}");
    let started = kernel.start(false).await;
    assert!(started.get("error").is_none(), "{started}");
}

/// `heap_over` on a runtime whose worker and blocking threads are counted; the test thread
/// only waits (`counter` is 1 or 2), so the future and everything it allocates run on counted threads.
fn heap_counted(handler_module: &'static str, counter: usize) -> (isize, isize) {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .on_thread_start(move || COUNTED.with(|c| c.set(counter)))
        .build()
        .unwrap();
    rt.block_on(async move { tokio::spawn(heap_over(handler_module)).await.unwrap() })
}

/// The live heap (KiB) after pass `WARMUP` and after the last pass, for a kernel whose
/// own store is `handler_module`.
async fn heap_over(handler_module: &'static str) -> (isize, isize) {
    let tmp = TempDir::new().unwrap();
    let kernel = base_kernel(&tmp, |k| {
        k.bundles
            .register("echo_provider.tools", crate::tests::EchoProvider);
        k.bundles.register(
            crate::chat::test_chat::HANDLER_MODULE,
            crate::chat::test_chat::TestChat,
        );
    })
    .await;
    kernel_store(&kernel, handler_module).await;
    let prov = "prov_mem";
    crate::tests::make_provider(&kernel, prov, json!({}), Some("m-mem")).await;
    let memory = fantastic_ram_store::test_support::memory_meta(
        &kernel,
        "chat_mem",
        json!({"cli": {"call": ["*"]}, prov: {"call": ["complete", "watch"]}}),
    )
    .await;
    let mut create = json!({"type": "create_agent", "parent_id": "kernel", "handler_module": "ai_chat.tools",
                            "id": "chat_mem", "provider_id": prov, "model": "m-mem", "context_window": 1_000_000, "output_reserve": 0});
    for (k, v) in memory {
        create[k] = v;
    }
    let made = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from("kernel_state"), create)],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(made["id"], "chat_mem", "{made}");
    let ai = AgentId::from("chat_mem");
    // ~1 MB of history: 300 rows of ~4 KB
    let rows: Vec<Value> = (0..300)
        .map(|i| json!({"role": if i % 2 == 0 {"user"} else {"assistant"}, "content": format!("row {i} {}", "word ".repeat(800))}))
        .collect();
    as_agent(ai.clone(), crate::memory::save_history(&ai, &kernel, &rows))
        .await
        .expect("seed");
    let mut warm = 0;
    for i in 0..PASSES {
        let _ = fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(
                ai.clone(),
                json!({"type": "send", "client_id": "cli", "text": format!("go {i}")}),
            )],
        )
        .await;
        assert!(crate::tests::settle(&kernel).await);
        let _ = kernel.flush_executions().await;
        if i + 1 == WARMUP {
            warm = standing_kb().await;
        }
    }
    let end = standing_kb().await;
    eprintln!("kernel store {handler_module}: live heap {warm} KiB after {WARMUP} passes, {end} KiB after {PASSES}");
    (warm, end)
}

/// A flushed unnamed call keeps a digest of its payload: the live heap of a `ram_store`
/// kernel store grows under 128 KiB per pass over a ~1 MB chat.
#[test]
fn ram_kernel_store_keeps_the_heap_bounded() {
    let (warm, end) = heap_counted(fantastic_ram_store::HANDLER_MODULE, 1);
    let per_pass = (end - warm) / (PASSES - WARMUP) as isize;
    assert!(per_pass < 128, "live heap grew {per_pass} KiB per pass");
}
