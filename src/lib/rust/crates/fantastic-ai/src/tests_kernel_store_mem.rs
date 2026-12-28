//! #1000: the kernel's own store (a `ram_store`) holds what a flushed call row keeps of
//! its payload. The chat here runs over a provider agent (its `complete` call carries
//! the whole `messages`), its history ~1 MB, 200 passes; the live heap is read through a
//! counting global allocator after a warm-up and again at the end. An unnamed call keeps
//! a `{type, bytes}` digest, so the growth stays under 128 KiB per pass (it was ~1.5 MB
//! per pass while the row kept the whole payload).
//! A counter counts only the threads of the runtime its test builds ([`counted`]), so the lib's
//! other tests, running in parallel on their own threads, do not move the reading.

use super::*;
use fantastic_kernel::test_support::as_agent;
use fantastic_kernel::{AgentId, Item, Kernel};
use serde_json::{json, Value};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::Arc;
use tempfile::TempDir;

/// The system allocator, counting per counter the bytes live and the bytes ever taken on the
/// threads that set `COUNTED` (0 = not counted, `n` = counter `n - 1`): each test's runtime has
/// its own.
struct Counting;
const COUNTERS: usize = 2;
static LIVE: [AtomicIsize; COUNTERS] = [const { AtomicIsize::new(0) }; COUNTERS];
static TAKEN: [AtomicIsize; COUNTERS] = [const { AtomicIsize::new(0) }; COUNTERS];

thread_local! {
    static COUNTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// This thread's counter in `of`.
fn counter(of: &'static [AtomicIsize; COUNTERS]) -> Option<&'static AtomicIsize> {
    match COUNTED.try_with(std::cell::Cell::get).unwrap_or(0) {
        0 => None,
        n => Some(&of[n - 1]),
    }
}

/// `bytes` more (or fewer) are live on this thread's counter; more are taken too.
fn count(bytes: isize) {
    if let Some(c) = counter(&LIVE) {
        c.fetch_add(bytes, Ordering::Relaxed);
    }
    if let Some(c) = counter(&TAKEN).filter(|_| bytes > 0) {
        c.fetch_add(bytes, Ordering::Relaxed);
    }
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        count(l.size() as isize);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        count(-(l.size() as isize));
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        count(n as isize - l.size() as isize);
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

fn read(of: &'static [AtomicIsize; COUNTERS]) -> isize {
    let c = counter(of).expect("read on a counted thread");
    c.load(Ordering::Relaxed) / 1024
}

fn live_kb() -> isize {
    read(&LIVE)
}

/// What this test's runtime took since it began (KiB), given back or not.
pub(super) fn taken_kb() -> isize {
    read(&TAKEN)
}

/// The lowest reading of a short while: a pass that settled holds its request (some MB) for a
/// few more milliseconds, and a reading in them says nothing of what stays.
pub(super) async fn standing_kb() -> isize {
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

/// `run` on a runtime whose worker and blocking threads are counted by `counter` (1 or 2, one
/// per test); the test thread only waits, so the future and everything it allocates run on
/// counted threads.
pub(super) fn counted<T: Send + 'static>(
    counter: usize,
    run: impl std::future::Future<Output = T> + Send + 'static,
) -> T {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .on_thread_start(move || COUNTED.with(|c| c.set(counter)))
        .build()
        .unwrap();
    rt.block_on(async move { tokio::spawn(run).await.unwrap() })
}

/// A chat `chat_mem` with ~1 MB of history on an echo provider, under a kernel whose own
/// store is `handler_module`.
async fn chat_with_history(handler_module: &'static str) -> (TempDir, Arc<Kernel>, AgentId) {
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
    (tmp, kernel, ai)
}

/// The live heap (KiB) after pass `WARMUP` and after the last pass, for a kernel whose
/// own store is `handler_module`.
async fn heap_over(handler_module: &'static str) -> (isize, isize) {
    let (_tmp, kernel, ai) = chat_with_history(handler_module).await;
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
    let (warm, end) = counted(1, heap_over(fantastic_ram_store::HANDLER_MODULE));
    let per_pass = (end - warm) / (PASSES - WARMUP) as isize;
    assert!(per_pass < 128, "live heap grew {per_pass} KiB per pass");
}

/// Every pass that ended gives the memory it freed back to the system: glibc keeps it
/// otherwise, and a long chat's process grows by a part of its request at every pass
/// (measured: about 250 kB of resident memory a pass over a 1 MB chat, with 24 KiB of
/// it live).
#[tokio::test(flavor = "multi_thread")]
async fn a_pass_that_ended_gives_freed_memory_back() {
    use crate::life::GIVEN_BACK;
    let (_tmp, kernel, ai) = chat_with_history(fantastic_ram_store::HANDLER_MODULE).await;
    let before = GIVEN_BACK.load(Ordering::Relaxed);
    for i in 0..3 {
        let _ = fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(
                ai.clone(),
                json!({"type": "send", "client_id": "cli", "text": format!("go {i}")}),
            )],
        )
        .await;
        assert!(crate::tests::settle(&kernel).await);
    }
    let given = GIVEN_BACK.load(Ordering::Relaxed) - before;
    assert!(
        given >= 3,
        "3 passes ended, memory was given back {given} times"
    );
}

/// A deleted chat's memory goes back to the system too, once its rows are purged: the
/// process of a kernel whose long chat was deleted held that chat's memory until some
/// other chat's pass ended.
#[tokio::test(flavor = "multi_thread")]
async fn a_deleted_chat_gives_freed_memory_back() {
    use crate::life::GIVEN_BACK;
    let (_tmp, kernel, ai) = chat_with_history(fantastic_ram_store::HANDLER_MODULE).await;
    assert!(crate::tests::settle(&kernel).await);
    let before = GIVEN_BACK.load(Ordering::Relaxed);
    let gone = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "delete_agent", "id": ai.as_str()}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(gone["deleted"], true, "{gone}");
    // the give-back follows the purge of the rows, beside the delete
    let end = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    while GIVEN_BACK.load(Ordering::Relaxed) == before {
        assert!(
            tokio::time::Instant::now() < end,
            "the chat was deleted and no memory was given back"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}
