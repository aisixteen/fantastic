//! #1153: A FLUSH KEEPS NO COPY OF WHAT IT HANDS THE STORE.
//!
//! No call waits for the store, so the flusher's batches are as big as the backlog,
//! and the rows leave RAM as soon as the store took them. The flush renders each batch
//! and hands it over: while the store writes it, the flush holds no rendered copy of
//! its own, so once the rows are gone from the table nothing of them is left with the
//! flush either (a copy would outlive the rows for as long as the flush runs on).
//!
//! The heap is counted (its own test binary, one test): inside the store's `append`,
//! what the flush still holds once the store let go of the rows it was handed must be
//! small next to those rows.

use fantastic_kernel::bootstrap::{bootstrap, BootstrapOptions};
use fantastic_kernel::bundle::{BundleError, BundleRegistry, Handler, Reply};
use fantastic_kernel::outcome::Item;
use fantastic_kernel::{AgentId, Kernel};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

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

/// What one `append` saw: the live heap with the rows it was handed, then once it
/// let go of them, and how many rows they were.
#[derive(Clone, Copy, Debug)]
struct Seen {
    with: i64,
    without: i64,
    rows: usize,
}

/// A memory store that keeps nothing, and measures the heap around the rows of
/// each `append`.
struct Measuring {
    seen: Arc<Mutex<Vec<Seen>>>,
}

#[async_trait::async_trait]
impl Handler for Measuring {
    type Call = store_verbs::Call;
    fn name(&self) -> &str {
        "store"
    }
    fn man(&self) -> &'static str {
        "A test memory store that keeps nothing."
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
        _kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        use store_verbs::Call;
        Ok(Some(match call {
            Call::Read(_) => json!({"rows": [], "next": null}),
            Call::Append(a) => {
                let with = LIVE.load(Ordering::SeqCst);
                let rows = a.rows.len();
                drop(a);
                let without = LIVE.load(Ordering::SeqCst);
                self.seen.lock().unwrap().push(Seen {
                    with,
                    without,
                    rows,
                });
                json!({"appended": rows})
            }
            Call::Prune(a) => json!({"pruned": a.ids.len()}),
            Call::Reflect(_) => json!({"sentence": "store"}),
        }))
    }
}

/// An agent that answers every call with nothing.
struct Quiet;

#[async_trait::async_trait]
impl Handler for Quiet {
    type Call = fantastic_kernel::test_support::NoCall;
    fn name(&self) -> &str {
        "quiet"
    }
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        fantastic_kernel::test_support::no_verbs()
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    async fn handle(
        &self,
        _id: &AgentId,
        _call: Self::Call,
        _kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        Ok(None)
    }
}

async fn create(k: &Arc<Kernel>, items: Vec<Value>) {
    let items = items
        .into_iter()
        .map(|p| Item::new(AgentId::from("kernel"), p))
        .collect();
    for o in fantastic_kernel::test_support::send_settled(k, items).await {
        assert!(
            o.result.get("error").is_none(),
            "setup refused: {}",
            o.result
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_flush_holds_no_rendered_copy_of_the_rows_it_hands_the_store() {
    let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
    let mut reg = BundleRegistry::new();
    reg.register("quiet.tools", Quiet);
    reg.register(
        "measuring.store",
        Measuring {
            seen: Arc::clone(&seen),
        },
    );
    fantastic_kernel::test_support::register_root_loader(&mut reg);
    let k = Arc::clone(
        &bootstrap(reg, BootstrapOptions::in_memory())
            .expect("boot")
            .kernel,
    );
    let root = k.root().expect("root").id.0.clone();
    create(&k, vec![json!({"type": "create_agent", "parent_id": "kernel", "handler_module": "measuring.store", "id": "memory"})]).await;
    create(
        &k,
        vec![json!({"type": "update_agent", "id": root, "memory_store_id": "memory"})],
    )
    .await;
    create(&k, vec![json!({"type": "create_agent", "parent_id": "kernel", "handler_module": "quiet.tools", "id": "q"})]).await;

    // NOT STARTED YET: no flusher runs, so the rows of these calls stay held; the
    // start's flush takes them in one batch
    let calls: Vec<Item> = (0..2_000)
        .map(|i| Item::new(AgentId::from("q"), json!({"type": "ping", "n": i})))
        .collect();
    fantastic_kernel::test_support::send_settled(&k, calls).await;
    let held = k.rows.len();
    assert!(held >= 2_000, "the calls' rows are held: {held}");

    let before = LIVE.load(Ordering::SeqCst);
    let started = fantastic_kernel::send::as_operator(k.start(false)).await;
    assert_eq!(
        started.get("started"),
        Some(&json!(true)),
        "kernel_start: {started}"
    );
    // each flush is awaited (its end is the event) until the rows left RAM
    for _ in 0..16 {
        if k.rows.is_empty() {
            break;
        }
        let out = fantastic_kernel::send::as_operator(k.flush_executions()).await;
        assert!(out.get("error").is_none(), "flush: {out}");
    }
    assert!(
        k.rows.is_empty(),
        "the flushes took every row: {} left",
        k.rows.len()
    );

    let seen = seen.lock().unwrap().clone();
    let big = seen
        .iter()
        .max_by_key(|s| s.rows)
        .copied()
        .expect("the store was written");
    assert!(
        big.rows >= held,
        "one batch carried the rows: {big:?}, {held} held"
    );
    // the rendered rows the store was handed, and what the flush holds besides them
    let handed = big.with - big.without;
    let kept = big.without - before;
    assert!(
        kept * 4 < handed,
        "while the store writes, the flush holds {kept} bytes besides the {handed} bytes of rows it \
         handed over ({} rows): a rendered copy of its own outlives the rows once they leave RAM",
        big.rows
    );
}
