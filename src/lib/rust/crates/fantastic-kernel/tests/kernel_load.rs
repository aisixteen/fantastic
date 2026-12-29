//! THE KERNEL LOAD TEST (#850, priority 1): pure message I/O must be cheap.
//!
//! One in-memory kernel (no model, no disk), one stand-in bundle (`load.tools`),
//! and every message path driven hard, one after another. The kernel is
//! STARTED on a stand-in memory store (`load.store`) that takes each flushed
//! batch and keeps nothing, as a store on disk keeps nothing in RAM: what the
//! kernel still holds after a path is the kernel's own. Each path ends with the
//! kernel's flush, inside its measure:
//!
//! - `call_reply`: an agent's batch of calls, each acked, settled and delivered
//!   to its `reply` verb;
//! - `call_gated`: the same from an agent that reaches the targets by a `can`
//!   line, not by position (the grant check on every item);
//! - `call_then`: [`Kernel::call`] with a continuation (ack now, settle later);
//! - `binary_stream`: calls carrying a 4 KiB body whose reply carries it back;
//! - `emit`: agent emits onto readers' inboxes;
//! - `watch_fanout`: emits on one source mirrored to 64 watchers;
//! - `state_stream`: the state stream to 16 taps;
//! - `state_watch_cut`: 16 taps cutting each event per watcher
//!   ([`Kernel::state_watch_event`]);
//! - `ws_frames`: 64 sockets, each cutting every event for its watcher and
//!   encoding the `state_event` frame the web ws subscriber sends (its `name`
//!   fill and `encode_frame`'s `py_json_dumps`), handed to the socket's queue;
//! - `stream_quiet`: quiet `part_delta` emits to a reader and 4 watchers;
//! - `many_agents`: 500 agents calling at once;
//! - `parent_crud`: `create_agent`/`update_agent`/`delete_agent`, each
//!   delivering its lifecycle event (the parent's inbox for a create, the root's
//!   for an update and a delete).
//!
//! It MEASURES, per path: messages per second, process CPU per message
//! (`getrusage`, every thread), the heap memory still held after the path (the
//! live bytes a counting allocator holds after against before: what is kept,
//! not the allocator's high-water mark, which RSS reports), the PEAK live heap
//! above the path's start (sampled), the peak RSS growth, and the execution rows
//! minted per message.
//!
//! NOTHING IS DROPPED, AND NOTHING IS KEPT. Every reader's inbox is
//! counted on its own: each path must hand EXACTLY its share to every reader
//! (an inbox never makes the sender wait, and never evicts). `call_reply` and
//! `watch_fanout` run again four times longer. `watch_fanout`'s peak live heap must
//! stay flat. `call_reply`'s may not (#1153, owner 2026-12-18): NO CALL WAITS FOR THE
//! STORE, so under load the rows the store has not taken yet stay in RAM and the peak
//! grows with the backlog; once the flusher catches up the held rows drain, and the
//! heap the run keeps returns near its 1x level.
//!
//! It FAILS on a BUDGET: CPU per
//! message, a rate, rows per message, a small ABSOLUTE total of heap kept per
//! path (a lean kernel keeps nothing per message once its rows are flushed and
//! its inboxes drained; each path is warmed first at its in-flight window, so
//! the maps it fills have their size), and the peak RSS growth over every path.
//! The budgets are REGRESSION GUARDS set from the measure of the redesigned
//! kernel (#851: compiled grants, ledger off the hot path, shared payloads): about 1.5x its CPU per message and half its rate on the rig,
//! which is shared and varies run to run. A needless loop, a repeated scan of
//! agents or grants, an extra clone of a payload, lock contention or a timer
//! shows up red.
//!
//! Every wait is event-driven (a counter the receiving side bumps). The only
//! deadlines are failure guards: one per path and one for the whole test; a
//! path that hits one (its warm-up included) is reported as STALLED with what
//! was delivered.
//!
//! THE CPU AND RATE BUDGETS NEED A RELEASE BUILD, AND THAT RUN IS MADE BY HAND, before a
//! release, not in CI (#1330, owner 2026-12-29), whose unit tests are a debug build. In
//! `src/lib/rust`:
//!
//! ```sh
//! cargo test --release -p fantastic-kernel --test kernel_load
//! ```
//!
//! Unoptimized code costs a different, unbudgetable multiple per path, and a flat slack
//! would let a several-fold regression pass, so a debug build (`cargo test` default) runs
//! every path at a smaller scale and holds it to every other budget (delivery,
//! rows, heap kept, peak), and says that CPU and rate went unchecked.

use fantastic_kernel::bootstrap::{bootstrap, BootstrapOptions};
use fantastic_kernel::bundle::{BundleError, BundleRegistry, Handler, Reply};
use fantastic_kernel::outcome::{Blob, Item, Outcome};
use fantastic_kernel::test_support::{as_agent, send_settled};
use fantastic_kernel::{AgentId, Kernel};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Notify;

// ─── budgets ───────────────────────────────────────────────────────────────

/// The failure guard of one path (its warm-up and its measure each): a lean
/// kernel finishes each in well under 100 ms in release.
const PATH_GUARD: Duration = Duration::from_secs(1);

/// The failure guard of the whole test, setup excluded: every path at once.
const TEST_GUARD: Duration = Duration::from_secs(20);

/// How much longer the length runs are than their path.
const LONGER: u64 = 4;

/// A length run's peak live heap may exceed its path's by this factor plus
/// [`FLAT_SLACK`] at most: what a run holds does not grow with its length.
const FLAT_FACTOR: f64 = 1.5;
const FLAT_SLACK: i64 = 4 * 1024 * 1024;

/// The length runs whose unstored rows stay in RAM under load (#1153: no call waits for
/// the store; owner 2026-12-18: RAM grows with the backlog). Their peak is not capped;
/// they must DRAIN: no row held once the flusher caught up, and the heap kept back
/// near the 1x run's ([`FLAT_FACTOR`], [`FLAT_SLACK`]).
const BACKLOG_IN_RAM: [&str; 1] = ["call_reply x4"];

/// Flushes a path awaits, at most, for the flusher to catch up with what it minted
/// (each flush takes what is held when it starts; a store that refuses stops it here).
const DRAIN_FLUSHES: usize = 64;

/// Heap a path may still hold once it is over, in all (not per message): room
/// for the runtime's own churn and the one-time growth step the first long run
/// leaves (#851: about 580 KiB after `call_reply x4`, not again after x8).
/// WHAT IT CATCHES, plainly: a leak of more than about 13 bytes per call on
/// `call_reply x4` (80 000 calls; 1 MiB / 80 000), and only of more than about
/// 52 bytes per call on a 1x call path (20 000 calls). A smaller per-call leak
/// passes this guard; the length runs' flat-peak check (a peak that grows with
/// the run) is the other half. A path's readers may add their queues' capacity
/// on top (see [`queue_room`]).
const MEM_KEPT: i64 = 1024 * 1024;

/// Items per reader that a queue's grown capacity may keep (the allowance the
/// budget always had; the queue itself is unbounded).
const QUEUE_ROOM_ITEMS: usize = 256;

/// What the queues of `readers` inboxes may keep once grown: a reader that fell
/// behind has a grown queue, and its capacity stays.
fn queue_room(readers: usize) -> i64 {
    (readers * QUEUE_ROOM_ITEMS * std::mem::size_of::<fantastic_kernel::inbox::InboxItem>()) as i64
}

/// Peak RSS growth over every path, in all: the in-flight windows (a few
/// thousand calls, their payloads and futures, 500 agents' calls at once) and
/// the window of unflushed rows. Set from the measure of the
/// redesigned kernel (#851: 106–120 MiB, the allocator's arenas included) as a
/// guard: a backlog that grows with the run (hundreds of MiB) is far over it.
// no-wait kernel: the in-flight backlog lives in RAM; owner 2026-12-05
const PEAK_GROWTH: i64 = 256 * 1024 * 1024;

/// A path's budget (release).
#[derive(Clone, Copy)]
struct Budget {
    /// Process CPU (user + system, all threads) per message.
    cpu_us: f64,
    /// Messages per second, at least.
    min_rate: f64,
    /// Execution rows minted per message, at most: a call mints its call row, its
    /// settle row and its reply's delivery; an emit or a stream copy mints none.
    rows: f64,
}

const fn b(cpu_us: f64, min_rate: f64, rows: f64) -> Budget {
    Budget {
        cpu_us,
        min_rate,
        rows,
    }
}

// ─── the stand-in bundle ───────────────────────────────────────────────────

fantastic_kernel::stand_in_verbs!(load_verbs {
    Ping "ping" { n: Option<i64> },
    Blob "blob" {},
    ReplyV "reply" {
        re: Option<i64>,
        target: Option<String>,
        verb: Option<String>,
        status: Option<String>,
        result: Option<serde_json::Value>,
    },
});

/// A count the receiving side bumps; the one waiter wakes when the count reaches
/// what it waits for. A bump below that wakes nobody, so the measure carries the
/// receiving side's work, not the harness's wake-ups.
struct Count {
    n: AtomicU64,
    /// The count the waiter waits for (`u64::MAX`: nobody waits).
    want: AtomicU64,
    ev: Notify,
}

impl Default for Count {
    fn default() -> Self {
        Self {
            n: AtomicU64::new(0),
            want: AtomicU64::new(u64::MAX),
            ev: Notify::new(),
        }
    }
}

impl Count {
    fn bump(&self) {
        // SeqCst with `reach`: either the waiter reads this bump, or this bump
        // reads the waiter's `want`.
        let n = self.n.fetch_add(1, Ordering::SeqCst) + 1;
        if n >= self.want.load(Ordering::SeqCst) {
            self.ev.notify_waiters();
        }
    }
    fn get(&self) -> u64 {
        self.n.load(Ordering::SeqCst)
    }
    /// Wait until the count reaches `target`, or the guard passes: whether it did.
    /// One waiter per count at a time.
    async fn reach(&self, target: u64, guard: Instant) -> bool {
        loop {
            let notified = self.ev.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            self.want.store(target, Ordering::SeqCst);
            if self.get() >= target {
                self.want.store(u64::MAX, Ordering::SeqCst);
                return true;
            }
            let left = guard.saturating_duration_since(Instant::now());
            if left.is_zero() || tokio::time::timeout(left, notified).await.is_err() {
                self.want.store(u64::MAX, Ordering::SeqCst);
                return self.get() >= target;
            }
        }
    }
}

/// What the stand-ins saw.
#[derive(Default)]
struct Seen {
    /// Payloads each reader took, by reader id (its own counter).
    readers: std::collections::BTreeMap<String, Arc<Count>>,
    /// `reply` messages taken (every settle delivered to an agent).
    replies: Count,
    /// Payloads read off reader inboxes.
    inbox: Count,
    /// State events read by the taps.
    state: Count,
    /// Continuations run.
    thens: Count,
    /// Lifecycle events (`agent_created`/`agent_updated`/`agent_deleted`) read.
    parent: Count,
    /// Reply bodies that came back whole.
    bodies: Count,
}

struct Load {
    seen: Arc<Seen>,
}

#[async_trait::async_trait]
impl Handler for Load {
    type Call = load_verbs::Call;
    fn name(&self) -> &str {
        "load"
    }
    fn man(&self) -> &'static str {
        "A load-test stand-in."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        load_verbs::VERBS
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
        use load_verbs::Call;
        Ok(match call {
            Call::Ping(a) => Some(json!({"pong": a.n})),
            Call::Blob(_) => Some(json!({"error": "blob rides the binary channel"})),
            Call::ReplyV(_) => {
                self.seen.replies.bump();
                None
            }
            Call::Reflect(_) => Some(json!({"sentence": "load"})),
        })
    }
    async fn handle_binary(
        &self,
        id: &AgentId,
        call: Self::Call,
        body: Option<Blob>,
        kernel: &Arc<Kernel>,
    ) -> Result<(Reply, Option<Blob>), BundleError> {
        use load_verbs::Call;
        match call {
            Call::Blob(_) => {
                let bytes = body.and_then(|b| b.into_at("bytes")).unwrap_or_default();
                Ok((
                    Some(json!({"size": bytes.len()})),
                    Some(Blob::key("bytes", bytes)),
                ))
            }
            Call::ReplyV(_) => {
                if body.is_some() {
                    self.seen.bodies.bump();
                }
                self.seen.replies.bump();
                Ok((None, None))
            }
            other => Ok((self.handle(id, other, kernel).await?, None)),
        }
    }
}

// ─── the stand-in memory store ─────────────────────────────────────────────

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

/// A memory store that takes the kernel's rows and keeps none: reads answer
/// nothing (no call was ever cut by a restart here).
struct Sink;

#[async_trait::async_trait]
impl Handler for Sink {
    type Call = store_verbs::Call;
    fn name(&self) -> &str {
        "store"
    }
    fn man(&self) -> &'static str {
        "A load-test memory store that keeps nothing."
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
            Call::Append(a) => json!({"appended": a.rows.len()}),
            Call::Prune(a) => json!({"pruned": a.ids.len()}),
            Call::Reflect(_) => json!({"sentence": "store"}),
        }))
    }
}

// ─── process measures ──────────────────────────────────────────────────────

/// THE LIVE HEAP: every allocation counted in and out, per thread on its own
/// cache line (no shared counter for the measure to contend on), summed on read.
struct Counting;

const SLOTS: usize = 64;

#[repr(align(64))]
struct Slot(std::sync::atomic::AtomicI64);

static LIVE: [Slot; SLOTS] = [const { Slot(std::sync::atomic::AtomicI64::new(0)) }; SLOTS];
static NEXT_SLOT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

thread_local! {
    static MY_SLOT: std::cell::Cell<usize> = const { std::cell::Cell::new(usize::MAX) };
}

fn count(delta: i64) {
    let i = MY_SLOT
        .try_with(|s| {
            if s.get() == usize::MAX {
                s.set(NEXT_SLOT.fetch_add(1, Ordering::Relaxed) % SLOTS);
            }
            s.get()
        })
        .unwrap_or(0);
    LIVE[i].0.fetch_add(delta, Ordering::Relaxed);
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

/// Live heap bytes now.
fn heap_now() -> i64 {
    LIVE.iter().map(|s| s.0.load(Ordering::Relaxed)).sum()
}

/// The highest live heap the sampler saw since the last [`peak_reset`].
static PEAK_HEAP: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

/// THE PEAK SAMPLER: one thread reading the live heap every 2 ms while the test
/// runs (its few loads a tick are inside every measure, as a constant).
fn peak_sampler(stop: Arc<std::sync::atomic::AtomicBool>) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            PEAK_HEAP.fetch_max(heap_now(), Ordering::Relaxed);
            std::thread::sleep(Duration::from_millis(2));
        }
    })
}

fn peak_reset() {
    PEAK_HEAP.store(heap_now(), Ordering::Relaxed);
}

fn peak_heap() -> i64 {
    PEAK_HEAP.load(Ordering::Relaxed).max(heap_now())
}

fn cpu_secs() -> f64 {
    let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: `ru` is a valid out-pointer for the call.
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut ru) };
    let tv = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
    tv(ru.ru_utime) + tv(ru.ru_stime)
}

/// Peak RSS so far, bytes.
fn peak_rss() -> i64 {
    let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: as above.
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut ru) };
    let kb = ru.ru_maxrss as i64;
    if cfg!(target_os = "macos") {
        kb
    } else {
        kb * 1024
    }
}

struct Measured {
    path: &'static str,
    msgs: u64,
    delivered: u64,
    expected: u64,
    /// The warm-up's (delivered, expected).
    warm: (u64, u64),
    wall: Duration,
    cpu_us: f64,
    rate: f64,
    /// Heap still held after the path, bytes in all.
    mem_kept: i64,
    /// The readers the path delivered to.
    readers: usize,
    /// Peak live heap above the path's start.
    peak_heap: i64,
    /// Execution rows still held in RAM once the flusher caught up.
    held_after: usize,
    /// Executions the ledger still holds in RAM then.
    ledger_after: usize,
    peak_growth: i64,
    /// Readers that did not take exactly their share, and what else a path
    /// found wrong.
    wrong: Vec<String>,
    rows_per_msg: f64,
    budget: Budget,
}

struct Probe {
    t: Instant,
    cpu: f64,
    heap: i64,
    peak: i64,
    rows: i64,
}

fn probe(k: &Kernel) -> Probe {
    peak_reset();
    Probe {
        t: Instant::now(),
        cpu: cpu_secs(),
        heap: heap_now(),
        peak: peak_rss(),
        rows: k.rows.next_id(),
    }
}

#[allow(clippy::too_many_arguments)]
fn finish(
    path: &'static str,
    k: &Kernel,
    p: Probe,
    msgs: u64,
    delivered: u64,
    expected: u64,
    warm: (u64, u64),
    readers: usize,
    wrong: Vec<String>,
    budget: Budget,
) -> Measured {
    let wall = p.t.elapsed();
    let cpu = cpu_secs() - p.cpu;
    let n = msgs.max(1) as f64;
    Measured {
        path,
        msgs,
        delivered,
        expected,
        warm,
        wall,
        cpu_us: cpu * 1e6 / n,
        rate: n / wall.as_secs_f64().max(1e-9),
        mem_kept: heap_now() - p.heap,
        readers,
        peak_heap: peak_heap() - p.heap,
        held_after: k.rows.len(),
        ledger_after: k.ledger.entries().len(),
        peak_growth: peak_rss() - p.peak,
        wrong,
        rows_per_msg: (k.rows.next_id() - p.rows) as f64 / n,
        budget,
    }
}

// ─── fixture ───────────────────────────────────────────────────────────────

const TARGETS: usize = 16;
const WATCHERS: usize = 64;
const TAPS: usize = 16;
const SOCKETS: usize = 64;
const PAIRS: usize = 500;

struct Fixture {
    k: Arc<Kernel>,
    seen: Arc<Seen>,
    /// Scale of every path's message count (smaller in a debug build).
    scale: f64,
}

impl Fixture {
    fn n(&self, release: u64) -> u64 {
        ((release as f64 * self.scale) as u64).max(100)
    }
}

async fn create(k: &Arc<Kernel>, items: Vec<Value>) {
    for chunk in items.chunks(200) {
        let batch = chunk
            .iter()
            .map(|p| Item::new("kernel", p.clone()))
            .collect::<Vec<_>>();
        for o in send_settled(k, batch).await {
            assert!(
                o.result.get("error").is_none(),
                "setup create refused: {}",
                o.result
            );
        }
    }
}

fn agent(id: &str, parent: &str) -> Value {
    json!({"type": "create_agent", "parent_id": parent, "handler_module": "load.tools", "id": id})
}

/// A reader draining `id`'s inbox, bumping its own count and `count` per
/// payload.
fn drain(
    k: &Arc<Kernel>,
    id: &str,
    count: impl Fn(&Seen, &Value) + Send + 'static,
    seen: &Arc<Seen>,
) {
    let mut rx = k.ensure_inbox(&AgentId::from(id));
    let seen = Arc::clone(seen);
    let mine = Arc::clone(&seen.readers[id]);
    tokio::spawn(async move {
        while let Some(item) = rx.recv().await {
            mine.bump();
            count(&seen, &item.payload);
        }
    });
}

/// What each reader is owed by a path: `(reader, payloads)`.
type Owed = Vec<(String, u64)>;

/// Each target reader's share of `n` messages sent round-robin over the targets.
fn targets_owed(n: u64) -> Owed {
    (0..TARGETS as u64)
        .map(|t| {
            (
                format!("t{t}"),
                n / TARGETS as u64 + u64::from(t < n % TARGETS as u64),
            )
        })
        .collect()
}

/// Wait until every reader in `owed` took its share on top of `base`, then say
/// which did not take EXACTLY it (one short or one over is a lost or a doubled
/// payload).
async fn settle_readers(
    seen: &Seen,
    base: &std::collections::BTreeMap<String, u64>,
    owed: &Owed,
    guard: Instant,
) -> Vec<String> {
    let mut wrong = Vec::new();
    for (r, want) in owed {
        let c = &seen.readers[r];
        c.reach(base[r] + want, guard).await;
        let got = c.get() - base[r];
        if got != *want {
            wrong.push(format!("{r} {got}/{want}"));
        }
    }
    wrong
}

/// What one path did: delivered against expected, what each reader is owed,
/// and what a path checked on its own and found wrong.
struct Ran {
    delivered: u64,
    expected: u64,
    owed: Owed,
    wrong: Vec<String>,
}

fn ran(delivered: u64, expected: u64, owed: Owed) -> Ran {
    Ran {
        delivered,
        expected,
        owed,
        wrong: Vec::new(),
    }
}

fn reader_counts(seen: &Seen) -> std::collections::BTreeMap<String, u64> {
    seen.readers
        .iter()
        .map(|(r, c)| (r.clone(), c.get()))
        .collect()
}

async fn fixture(scale: f64) -> Fixture {
    let mut seen = Seen::default();
    let ids = (0..TARGETS)
        .map(|i| format!("t{i}"))
        .chain((0..WATCHERS).map(|i| format!("w{i}")))
        .chain(["src".to_string(), "crud_parent".to_string()]);
    for id in ids {
        seen.readers.insert(id, Arc::default());
    }
    let seen = Arc::new(seen);
    let mut reg = BundleRegistry::new();
    reg.register(
        "load.tools",
        Load {
            seen: Arc::clone(&seen),
        },
    );
    reg.register("load.store", Sink);
    fantastic_kernel::test_support::register_root_loader(&mut reg);
    let k = Arc::clone(
        &bootstrap(reg, BootstrapOptions::in_memory())
            .expect("boot")
            .kernel,
    );

    // STARTED, on the sink store: the kernel flushes its execution rows out of RAM
    let root = k.root().expect("root").id.0.clone();
    create(
        &k,
        vec![json!({"type": "create_agent", "parent_id": "kernel", "handler_module": "load.store", "id": "memory"})],
    )
    .await;
    create(
        &k,
        vec![json!({"type": "update_agent", "id": root, "memory_store_id": "memory"})],
    )
    .await;
    let started = fantastic_kernel::send::as_operator(k.start(false)).await;
    assert_eq!(
        started.get("started"),
        Some(&json!(true)),
        "kernel_start: {started}"
    );

    // the items of one batch run at once: a parent is created a batch before
    // its children
    create(
        &k,
        ["hub", "peer", "crud_parent", "swarm"]
            .iter()
            .map(|id| agent(id, "kernel"))
            .collect(),
    )
    .await;
    // `src` sits in `hub`'s tree: `hub` emits onto it by position
    let mut items = vec![agent("src", "hub")];
    items.extend((0..TARGETS).map(|i| agent(&format!("t{i}"), "hub")));
    items.extend((0..WATCHERS).map(|i| agent(&format!("w{i}"), "hub")));
    items.extend((0..PAIRS).map(|i| agent(&format!("a{i}"), "swarm")));
    create(&k, items).await;
    let leaves = (0..PAIRS)
        .map(|i| agent(&format!("b{i}"), &format!("a{i}")))
        .collect();
    create(&k, leaves).await;

    for i in 0..TARGETS {
        fantastic_kernel::test_support::grant(
            &k,
            "peer",
            &format!("t{i}"),
            json!({"call": ["ping"]}),
        );
        drain(&k, &format!("t{i}"), |s, _| s.inbox.bump(), &seen);
    }
    for i in 0..WATCHERS {
        drain(&k, &format!("w{i}"), |s, _| s.inbox.bump(), &seen);
    }
    drain(&k, "src", |s, _| s.inbox.bump(), &seen);
    // a created agent is told to its PARENT's inbox; an update and a delete go to
    // the root's (each fanned out to the watchers it holds)
    let parent_events = |s: &Seen, p: &Value| {
        if matches!(
            p.get("type").and_then(Value::as_str),
            Some("agent_created" | "agent_updated" | "agent_deleted")
        ) {
            s.parent.bump();
        }
    };
    drain(&k, "crud_parent", parent_events, &seen);
    let mut root_rx = k.ensure_inbox(&AgentId::from(root.as_str()));
    let on_root = Arc::clone(&seen);
    tokio::spawn(async move {
        while let Some(item) = root_rx.recv().await {
            parent_events(&on_root, &item.payload);
        }
    });
    Fixture { k, seen, scale }
}

fn target(i: u64) -> String {
    format!("t{}", i as usize % TARGETS)
}

// ─── the paths ─────────────────────────────────────────────────────────────

const BATCH: u64 = 100;
/// Calls in flight at most: a lean kernel needs no more to stay busy.
const WINDOW: u64 = 2_000;

/// `who` sends `n` calls in batches, at most [`WINDOW`] unsettled; each settle is
/// one `reply`. Answers (delivered, expected).
async fn calls(
    f: &Fixture,
    who: &str,
    n: u64,
    payload: impl Fn(u64) -> Value,
    body: Option<usize>,
    guard: Instant,
) -> Ran {
    let k = &f.k;
    let base = f.seen.replies.get();
    let mut sent = 0;
    while sent < n {
        if !f
            .seen
            .replies
            .reach(base + sent.saturating_sub(WINDOW), guard)
            .await
        {
            break;
        }
        let batch: Vec<Item> = (sent..(sent + BATCH).min(n))
            .map(|i| {
                let it = Item::new(target(i), payload(i));
                match body {
                    Some(len) => it.with_binary_key("bytes", vec![7u8; len]),
                    None => it,
                }
            })
            .collect();
        let len = batch.len() as u64;
        let acks = as_agent(who, k.send(batch)).await;
        assert!(
            acks.iter()
                .all(|a| a.status == fantastic_kernel::Status::Accepted),
            "{who}: a call was refused: {}",
            acks.iter()
                .find(|a| a.status != fantastic_kernel::Status::Accepted)
                .map_or(Value::Null, |a| a.result.clone())
        );
        sent += len;
    }
    f.seen.replies.reach(base + sent, guard).await;
    // every call's payload is mirrored to its target's reader
    ran(f.seen.replies.get() - base, n, targets_owed(sent))
}

async fn path_call_reply(f: &Fixture, n: u64, guard: Instant) -> Ran {
    calls(
        f,
        "hub",
        n,
        |i| json!({"type": "ping", "n": i}),
        None,
        guard,
    )
    .await
}

async fn path_call_gated(f: &Fixture, n: u64, guard: Instant) -> Ran {
    calls(
        f,
        "peer",
        n,
        |i| json!({"type": "ping", "n": i}),
        None,
        guard,
    )
    .await
}

async fn path_binary(f: &Fixture, n: u64, guard: Instant) -> Ran {
    let base = f.seen.bodies.get();
    let r = calls(f, "hub", n, |_| json!({"type": "blob"}), Some(4096), guard).await;
    let whole = f.seen.bodies.get() - base;
    assert_eq!(whole, r.delivered, "a reply body was lost on the way back");
    r
}

async fn path_call_then(f: &Fixture, n: u64, guard: Instant) -> Ran {
    let k = &f.k;
    let base = f.seen.thens.get();
    let mut sent = 0;
    while sent < n {
        if !f
            .seen
            .thens
            .reach(base + sent.saturating_sub(WINDOW), guard)
            .await
        {
            break;
        }
        let end = (sent + BATCH).min(n);
        as_agent("hub", async {
            for i in sent..end {
                let seen = Arc::clone(&f.seen);
                let ack = k
                    .call(
                        Item::new(target(i), json!({"type": "ping", "n": i})),
                        move |_o: Outcome| async move {
                            seen.thens.bump();
                        },
                    )
                    .await;
                assert_eq!(
                    ack.status,
                    fantastic_kernel::Status::Accepted,
                    "{}",
                    ack.result
                );
            }
        })
        .await;
        sent = end;
    }
    f.seen.thens.reach(base + sent, guard).await;
    ran(f.seen.thens.get() - base, n, targets_owed(sent))
}

async fn path_emit(f: &Fixture, n: u64, guard: Instant) -> Ran {
    let k = &f.k;
    let base = f.seen.inbox.get();
    let window = (TARGETS as u64) * 128;
    let mut sent = 0;
    while sent < n {
        if !f
            .seen
            .inbox
            .reach(base + sent.saturating_sub(window), guard)
            .await
        {
            break;
        }
        let end = (sent + BATCH).min(n);
        as_agent("hub", async {
            for i in sent..end {
                k.emit(&AgentId::from(target(i)), json!({"type": "tick", "n": i}))
                    .await;
            }
        })
        .await;
        sent = end;
    }
    f.seen.inbox.reach(base + sent, guard).await;
    ran(f.seen.inbox.get() - base, n, targets_owed(sent))
}

/// `emits` emits onto `src`, each mirrored to every watcher: one message = one
/// copy a watcher reads (the source's own reader counted too).
async fn watched_emits(
    f: &Fixture,
    emits: u64,
    quiet: bool,
    watchers: usize,
    guard: Instant,
) -> Ran {
    let k = &f.k;
    let src = AgentId::from("src");
    fantastic_kernel::send::as_operator(async {
        for w in 0..watchers {
            assert!(k
                .watch(&src, AgentId::from(format!("w{w}")))
                .await
                .is_none());
        }
    })
    .await;
    let per = watchers as u64 + 1;
    let base = f.seen.inbox.get();
    let mut sent = 0;
    while sent < emits {
        if !f
            .seen
            .inbox
            .reach(base + sent.saturating_sub(128) * per, guard)
            .await
        {
            break;
        }
        let end = (sent + BATCH.min(64)).min(emits);
        as_agent("hub", async {
            for i in sent..end {
                let p = json!({"type": "part_delta", "n": i, "text": "token"});
                if quiet {
                    k.emit_quiet(&src, p).await;
                } else {
                    k.emit(&src, p).await;
                }
            }
        })
        .await;
        sent = end;
    }
    f.seen.inbox.reach(base + sent * per, guard).await;
    fantastic_kernel::send::as_operator(async {
        for w in 0..watchers {
            k.unwatch(&src, &AgentId::from(format!("w{w}"))).await;
        }
    })
    .await;
    let owed = std::iter::once("src".to_string())
        .chain((0..watchers).map(|w| format!("w{w}")))
        .map(|r| (r, sent))
        .collect();
    ran(f.seen.inbox.get() - base, emits * per, owed)
}

/// How a state tap takes each event.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tap {
    /// Counts it.
    Plain,
    /// Cuts it for the watcher `hub` watching its own subtree.
    Cut,
    /// A ws socket: cuts it, builds the `state_event` frame the web ws subscriber
    /// sends (`type` first, the `name` filled from the record) and encodes it as
    /// `encode_frame` does, onto the socket's queue (a reader counts it).
    Ws,
}

/// The `state_event` frame of the cut event `ev`, as the web ws subscriber
/// builds and encodes it.
fn ws_frame(k: &Kernel, ev: serde_json::Map<String, Value>) -> String {
    let mut frame = serde_json::Map::new();
    frame.insert("type".to_string(), Value::String("state_event".into()));
    for (key, v) in ev {
        frame.insert(key, v);
    }
    if !frame.contains_key("name") {
        if let Some(aid) = frame.get("agent_id").and_then(Value::as_str) {
            let name = k
                .resolve_target(aid)
                .and_then(|a| {
                    a.record()
                        .meta
                        .get("display_name")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(Value::from)
                })
                .unwrap_or_else(|| Value::String(aid.to_string()));
            frame.insert("name".into(), name);
        }
    }
    fantastic_bundle::py_json_dumps(&Value::Object(frame), true, None)
}

/// `taps` state taps of kind `tap`. One message = one event a tap read (for a
/// socket, one frame its reader took).
async fn state_taps(f: &Fixture, emits: u64, tap: Tap, taps: usize, guard: Instant) -> Ran {
    let k = &f.k;
    let mut tokens = Vec::new();
    // each tap's own count: every tap reads every event, exactly once
    let mine: Vec<Arc<Count>> = (0..taps).map(|_| Arc::default()).collect();
    for one in &mine {
        let one = Arc::clone(one);
        let seen = Arc::clone(&f.seen);
        let weak = Arc::downgrade(k);
        let node = AgentId::from("hub");
        let sock = (tap == Tap::Ws).then(|| {
            // unbounded: the socket queue the harness stands in must not drop
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
            let seen = Arc::clone(&seen);
            let one = Arc::clone(&one);
            tokio::spawn(async move {
                while rx.recv().await.is_some() {
                    one.bump();
                    seen.state.bump();
                }
            });
            tx
        });
        tokens.push(
            k.add_state_subscriber(Arc::new(move |ev: &Value, _| match tap {
                Tap::Plain => {
                    one.bump();
                    seen.state.bump();
                }
                Tap::Cut => {
                    if let Some(k) = weak.upgrade() {
                        if k.state_watch_event(&node, &node, ev).is_some() {
                            one.bump();
                            seen.state.bump();
                        }
                    }
                }
                Tap::Ws => {
                    if let (Some(k), Some(tx)) = (weak.upgrade(), sock.as_ref()) {
                        if let Some(Value::Object(ev)) = k
                            .state_watch_event(&node, &node, ev)
                            .map(std::borrow::Cow::into_owned)
                        {
                            let _ = tx.send(ws_frame(&k, ev));
                        }
                    }
                }
            })),
        );
    }
    // each emit publishes ONE traffic event: its target's (no `t*` is watched)
    let base = f.seen.state.get();
    let inbox = f.seen.inbox.get();
    let window = (TARGETS as u64) * 128;
    let mut sent = 0;
    while sent < emits {
        // a window of emits in flight: the readers keep pace with the taps
        if !f
            .seen
            .inbox
            .reach(inbox + sent.saturating_sub(window), guard)
            .await
        {
            break;
        }
        let end = (sent + BATCH).min(emits);
        as_agent("hub", async {
            for i in sent..end {
                k.emit(&AgentId::from(target(i)), json!({"type": "tick", "n": i}))
                    .await;
            }
        })
        .await;
        sent = end;
    }
    f.seen.state.reach(base + sent * taps as u64, guard).await;
    // the `t*` readers have taken every emit too: none is left in flight into the
    // next path's count
    f.seen.inbox.reach(inbox + sent, guard).await;
    let got = f.seen.state.get() - base;
    for t in tokens {
        k.remove_state_subscriber(t);
    }
    let mut r = ran(got, emits * taps as u64, targets_owed(sent));
    for (t, c) in mine.iter().enumerate() {
        if c.get() != sent {
            r.wrong.push(format!("tap{t} {}/{sent}", c.get()));
        }
    }
    r
}

async fn path_watch_fanout(f: &Fixture, n: u64, g: Instant) -> Ran {
    watched_emits(f, n, false, WATCHERS, g).await
}

async fn path_stream_quiet(f: &Fixture, n: u64, g: Instant) -> Ran {
    watched_emits(f, n, true, 4, g).await
}

async fn path_state_stream(f: &Fixture, n: u64, g: Instant) -> Ran {
    state_taps(f, n, Tap::Plain, TAPS, g).await
}

async fn path_state_watch_cut(f: &Fixture, n: u64, g: Instant) -> Ran {
    state_taps(f, n, Tap::Cut, TAPS, g).await
}

async fn path_ws_frames(f: &Fixture, n: u64, g: Instant) -> Ran {
    state_taps(f, n, Tap::Ws, SOCKETS, g).await
}

/// `n` calls in all, spread over the `PAIRS` agents.
async fn path_many_agents(f: &Fixture, n: u64, guard: Instant) -> Ran {
    let per_agent = (n / PAIRS as u64).max(1);
    let k = &f.k;
    let base = f.seen.replies.get();
    let total = per_agent * PAIRS as u64;
    let mut tasks = Vec::new();
    for a in 0..PAIRS {
        let k = Arc::clone(k);
        tasks.push(tokio::spawn(async move {
            let me = format!("a{a}");
            let child = format!("b{a}");
            let mut sent = 0;
            while sent < per_agent {
                let end = (sent + 10).min(per_agent);
                let batch = (sent..end)
                    .map(|i| Item::new(child.as_str(), json!({"type": "ping", "n": i})))
                    .collect();
                let acks = as_agent(me.as_str(), k.send(batch)).await;
                assert!(acks
                    .iter()
                    .all(|a| a.status == fantastic_kernel::Status::Accepted));
                sent = end;
            }
        }));
    }
    for t in tasks {
        t.await.expect("sender");
    }
    f.seen.replies.reach(base + total, guard).await;
    ran(f.seen.replies.get() - base, total, Vec::new())
}

/// One message = one CRUD call; each delivers one parent event. Answers the
/// events read against the calls made, so a stall in the calls themselves shows
/// as one too.
async fn path_parent_crud(f: &Fixture, agents: u64, guard: Instant) -> Ran {
    let k = &f.k;
    let base = f.seen.parent.get();
    let ids: Vec<String> = (0..agents).map(|i| format!("c{i}")).collect();
    let mut done = 0;
    'verbs: for verb in ["create", "update", "delete"] {
        for chunk in ids.chunks(BATCH as usize) {
            if Instant::now() > guard {
                break 'verbs;
            }
            let batch = chunk
                .iter()
                .map(|id| {
                    let p = match verb {
                        "create" => agent(id, "crud_parent"),
                        "update" => json!({"type": "update_agent", "id": id, "note": "n"}),
                        _ => json!({"type": "delete_agent", "id": id}),
                    };
                    Item::new("kernel", p)
                })
                .collect();
            for o in send_settled(k, batch).await {
                assert!(o.result.get("error").is_none(), "{verb}: {}", o.result);
            }
            done += chunk.len() as u64;
        }
    }
    f.seen.parent.reach(base + done, guard).await;
    let got = f.seen.parent.get() - base;
    if done < agents * 3 {
        eprintln!(
            "parent_crud: {done} of {} calls settled before the guard",
            agents * 3
        );
    }
    ran(got.min(done), agents * 3, Vec::new())
}

// ─── the test ──────────────────────────────────────────────────────────────

#[test]
fn kernel_message_io_stays_within_budget() {
    let debug = cfg!(debug_assertions);
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .expect("runtime");
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let sampler = peak_sampler(Arc::clone(&stop));
    let results = rt.block_on(async {
        let setup = Instant::now();
        let f = fixture(if debug { 0.1 } else { 1.0 }).await;
        eprintln!(
            "kernel_load: {} build, setup {:.0} ms ({} agents)",
            if debug { "debug" } else { "release" },
            setup.elapsed().as_secs_f64() * 1e3,
            5 + TARGETS + WATCHERS + 2 * PAIRS
        );
        let mut out = Vec::new();
        let rss_start = peak_rss();
        let test_guard = Instant::now() + TEST_GUARD;
        let guard_of = |longer: u64| (Instant::now() + PATH_GUARD * longer as u32).min(test_guard);
        macro_rules! run {
            ($name:literal, $budget:expr, $n:expr, $body:expr) => {
                run!(
                    $name,
                    $budget,
                    $n,
                    $body,
                    1,
                    ($n / 4).max(($n).min(WINDOW + 48))
                )
            };
            ($name:literal, $budget:expr, $n:expr, $body:expr, $longer:expr, $warm:expr) => {{
                // warm the path outside the measure, past its in-flight window and
                // the rows the kernel holds unflushed, so what it fills has its
                // size before the heap is read
                let base = reader_counts(&f.seen);
                let g = guard_of(1);
                let warm: Ran = $body(&f, $warm, g).await;
                let mut wrong = settle_readers(&f.seen, &base, &warm.owed, g).await;
                wrong.iter_mut().for_each(|w| w.insert_str(0, "warm-up "));
                wrong.extend(warm.wrong);
                fantastic_kernel::send::as_operator(f.k.flush_executions()).await;
                let base = reader_counts(&f.seen);
                let p = probe(&f.k);
                let g = guard_of($longer);
                let r: Ran = $body(&f, $n, g).await;
                // every reader took its share, inside the measure
                wrong.extend(settle_readers(&f.seen, &base, &r.owed, g).await);
                wrong.extend(r.wrong);
                // the rows the path minted leave RAM, inside the measure: each flush is
                // awaited (its end is the event), until the flusher caught up
                for _ in 0..DRAIN_FLUSHES {
                    fantastic_kernel::send::as_operator(f.k.flush_executions()).await;
                    if f.k.rows.is_empty() {
                        break;
                    }
                }
                // a stalled path is measured on what it got through
                let msgs = if r.delivered < r.expected {
                    r.delivered
                } else {
                    r.expected
                };
                out.push(finish(
                    $name,
                    &f.k,
                    p,
                    msgs,
                    r.delivered,
                    r.expected,
                    (warm.delivered, warm.expected),
                    r.owed.len(),
                    wrong,
                    $budget,
                ));
            }};
        }
        // at least past the window of unflushed rows the kernel holds (the rows of a flush window, 3
        // per call), so a debug build's 1x run fills it as its length run does and
        // the two peaks compare like with like
        let n_call = f.n(20_000).max(4_000);
        run!(
            "call_reply",
            b(45.0, 50_000.0, 3.0),
            n_call,
            path_call_reply
        );
        run!(
            "call_gated",
            b(45.0, 50_000.0, 3.0),
            n_call,
            path_call_gated
        );
        run!("call_then", b(45.0, 50_000.0, 3.0), n_call, path_call_then);
        run!(
            "binary_stream",
            b(60.0, 45_000.0, 3.0),
            f.n(10_000),
            path_binary
        );
        run!("emit", b(8.0, 300_000.0, 0.0), f.n(100_000), path_emit);
        // message = one copy read (source + 64 watchers per emit)
        run!(
            "watch_fanout",
            b(1.5, 1_600_000.0, 0.0),
            f.n(2_000),
            path_watch_fanout
        );
        // message = one event a tap read
        run!(
            "state_stream",
            b(0.6, 2_500_000.0, 0.0),
            f.n(10_000),
            path_state_stream
        );
        run!(
            "state_watch_cut",
            b(0.75, 1_600_000.0, 0.0),
            f.n(10_000),
            path_state_watch_cut
        );
        // message = one frame a socket's reader took (64 sockets per emit)
        run!(
            "ws_frames",
            b(8.5, 170_000.0, 0.0),
            f.n(2_000),
            path_ws_frames
        );
        // message = one delta copy read (reader + 4 watchers)
        run!(
            "stream_quiet",
            b(2.0, 1_100_000.0, 0.0),
            f.n(20_000),
            path_stream_quiet
        );
        // message = one call, from 500 agents at once (nothing windows them:
        // the warm-up is the whole path)
        run!(
            "many_agents",
            b(45.0, 50_000.0, 3.0),
            n_call,
            path_many_agents,
            1,
            n_call
        );
        // message = one CRUD call. Each batch of BATCH calls waits for its settles
        // (released at once: no call waits for the store); a flush mints no row of
        // its own
        run!(
            "parent_crud",
            b(60.0, 7_000.0, 3.02),
            f.n(2_000),
            path_parent_crud
        );
        // THE LENGTH RUNS: the same paths, four times longer
        run!(
            "call_reply x4",
            b(45.0, 50_000.0, 3.0),
            n_call * LONGER,
            path_call_reply,
            LONGER,
            n_call
        );
        run!(
            "watch_fanout x4",
            b(1.5, 1_600_000.0, 0.0),
            f.n(2_000) * LONGER,
            path_watch_fanout,
            LONGER,
            f.n(2_000)
        );
        (out, peak_rss() - rss_start)
    });
    drop(rt);
    stop.store(true, Ordering::Relaxed);
    sampler.join().expect("sampler");
    let (results, peak_growth) = results;

    // the per-message figures divide by `msgs`: what each path sent, or what it
    // delivered when it stalled.
    if debug {
        eprintln!("kernel_load: DEBUG BUILD: cpu and rate are NOT checked (cargo test --release -p fantastic-kernel --test kernel_load)");
    }
    let mut over = Vec::new();
    eprintln!(
        "{:<16} {:>8} {:>9} {:>8} {:>11} {:>10} {:>9} {:>10} {:>9} {:>10} {:>6}  verdict",
        "path",
        "msgs",
        "delivered",
        "wall ms",
        "msgs/s",
        "cpu us/msg",
        "kept KiB",
        "heap^ KiB",
        "peak +KiB",
        "rows/msg",
        ""
    );
    for m in &results {
        let bud = m.budget;
        let mut why = Vec::new();
        if m.warm.0 < m.warm.1 {
            why.push(format!("STALLED in warm-up {}/{}", m.warm.0, m.warm.1));
        }
        if m.delivered < m.expected {
            why.push(format!("STALLED {}/{}", m.delivered, m.expected));
        }
        if !debug && m.cpu_us > bud.cpu_us {
            why.push(format!("cpu {:.2} > {:.2} us", m.cpu_us, bud.cpu_us));
        }
        if !debug && m.rate < bud.min_rate {
            why.push(format!("rate {:.0} < {:.0}/s", m.rate, bud.min_rate));
        }
        if m.rows_per_msg > bud.rows + 0.01 {
            why.push(format!("rows {:.2} > {:.2}/msg", m.rows_per_msg, bud.rows));
        }
        let kept = MEM_KEPT + queue_room(m.readers);
        if m.mem_kept > kept {
            why.push(format!(
                "kept {} > {} KiB ({} rows, {} executions still held)",
                m.mem_kept / 1024,
                kept / 1024,
                m.held_after,
                m.ledger_after
            ));
        }
        if !m.wrong.is_empty() {
            why.push(format!("NOT EXACT {}", m.wrong.join(", ")));
        }
        // a length run holds what its path held: nothing grows with the run. Except the
        // stored call path (#1153): no call waits for the store, so its PEAK grows with the
        // backlog of rows not stored yet; what it must do is drain — every held row gone
        // once the flusher caught up, and the heap it keeps near the 1x run's
        let short = m
            .path
            .strip_suffix(" x4")
            .and_then(|p| results.iter().find(|r| r.path == p));
        if let Some(short) = short.filter(|_| BACKLOG_IN_RAM.contains(&m.path)) {
            if m.held_after > 0 {
                why.push(format!(
                    "NOT DRAINED: {} rows still held once the flusher caught up",
                    m.held_after
                ));
            }
            let near = (short.mem_kept.max(0) as f64 * FLAT_FACTOR) as i64 + FLAT_SLACK;
            if m.mem_kept > near {
                why.push(format!(
                    "DID NOT RETURN: kept {} KiB > {} KiB ({} KiB at 1x)",
                    m.mem_kept / 1024,
                    near / 1024,
                    short.mem_kept / 1024
                ));
            }
        } else if let Some(short) = short {
            let cap = (short.peak_heap.max(0) as f64 * FLAT_FACTOR) as i64 + FLAT_SLACK;
            if m.peak_heap > cap {
                why.push(format!(
                    "GROWS WITH LENGTH: peak heap {} KiB > {} KiB ({} KiB at 1x)",
                    m.peak_heap / 1024,
                    cap / 1024,
                    short.peak_heap / 1024
                ));
            }
        }
        eprintln!(
            "{:<16} {:>8} {:>9} {:>8.1} {:>11.0} {:>10.2} {:>9.0} {:>10} {:>9} {:>10.2} {:>6}  {}",
            m.path,
            m.msgs,
            m.delivered,
            m.wall.as_secs_f64() * 1e3,
            m.rate,
            m.cpu_us,
            m.mem_kept / 1024,
            m.peak_heap / 1024,
            m.peak_growth / 1024,
            m.rows_per_msg,
            "",
            if why.is_empty() {
                "ok".to_string()
            } else {
                why.join("; ")
            }
        );
        if !why.is_empty() {
            over.push(format!("{}: {}", m.path, why.join("; ")));
        }
    }
    eprintln!(
        "kernel_load: peak RSS growth over every path {} KiB (budget {} KiB)",
        peak_growth / 1024,
        PEAK_GROWTH / 1024
    );
    if peak_growth > PEAK_GROWTH {
        over.push(format!(
            "peak RSS growth {} > {} KiB",
            peak_growth / 1024,
            PEAK_GROWTH / 1024
        ));
    }
    assert!(over.is_empty(), "over budget:\n  {}", over.join("\n  "));
}
