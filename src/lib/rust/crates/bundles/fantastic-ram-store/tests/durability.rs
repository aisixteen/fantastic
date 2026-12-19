//! #851 / #1153 DURABILITY WITHOUT WAITS: NO CALL EVER WAITS FOR THE STORE. A call's
//! row is in the kernel's row table (RAM) before the call acts; the call acts and
//! settles at once — its reply, its continuation, its joiners, a re-send by name —
//! and the flusher stores the call and settle rows in the background. A store that
//! refuses, or whose write never returns, holds no call: the rows stay in RAM and
//! land once it takes them. A kernel that dies before the store took a settle row
//! has its call cut by the next start.
//!
//! The store here is a ram_store behind a GATE that records what each `append`
//! carried, can refuse it, or can park it (a crash in the middle of the write).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use fantastic_kernel::bootstrap::{bootstrap, BootstrapOptions};
use fantastic_kernel::bundle::{BundleError, BundleRegistry, Handler, Reply};
use fantastic_kernel::executions::cut_by_restart;
use fantastic_kernel::test_support::{as_agent, grant, register_root_loader, send_settled};
use fantastic_kernel::verbs::Parse;
use fantastic_kernel::{AgentId, Item, Kernel, Outcome, Status};
use fantastic_ram_store::{verbs, RamStoreBundle};
use serde_json::{json, Map, Value};
use tokio::sync::{Notify, Semaphore};

/// How long a test waits for an event before it fails (never a pacing sleep).
const GUARD: Duration = Duration::from_secs(10);

/// One row of an `append`, as the gate saw it: `(id, kind, parent)`.
type Seen = (i64, String, Option<i64>);

/// The gate in front of the store.
#[derive(Default)]
struct Gate {
    /// Refuse every `append`.
    refuse: AtomicBool,
    /// Refuse every newest-first `read` (the window a start reads to settle the calls
    /// a kill cut).
    refuse_read: AtomicBool,
    /// Refuse an `append` holding a settle row of this execution: its first settle only
    /// (`false`), or every one, a replacement too (`true`).
    refuse_settle: Mutex<Option<(i64, bool)>>,
    /// Park every `append` until lifted.
    hold: AtomicBool,
    /// The hold was lifted.
    lifted: Notify,
    /// Every `append` tried, in order (refused, parked and accepted alike).
    tried: Mutex<Vec<Vec<Seen>>>,
    /// The batches the store ACCEPTED, in order.
    accepted: Mutex<Vec<Vec<Seen>>>,
    /// Something above changed.
    ev: Notify,
}

impl Gate {
    fn tried(&self) -> Vec<Vec<Seen>> {
        self.tried.lock().unwrap().clone()
    }
    fn accepted(&self) -> Vec<Vec<Seen>> {
        self.accepted.lock().unwrap().clone()
    }
    /// Are execution `pid`'s call row and its settle row in the store?
    fn stored(&self, pid: i64) -> bool {
        let acc = self.accepted.lock().unwrap();
        let rows = || acc.iter().flatten();
        rows().any(|(id, kind, _)| *id == pid && kind == "call")
            && rows().any(|(_, kind, parent)| kind == "settle" && *parent == Some(pid))
    }
    fn lift(&self) {
        self.hold.store(false, Ordering::SeqCst);
        self.lifted.notify_waiters();
    }
}

/// A ram_store behind a [`Gate`].
struct GatedStore {
    inner: Arc<RamStoreBundle>,
    gate: Arc<Gate>,
}

#[async_trait]
impl Handler for GatedStore {
    type Call = verbs::Call;
    fn name(&self) -> &str {
        "ram_store"
    }
    fn man(&self) -> &'static str {
        "A ram_store behind a test gate."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        Handler::verbs(&*self.inner)
    }
    fn dynamic_verbs(
        &self,
        agent: &fantastic_kernel::Agent,
        kernel: &fantastic_kernel::Kernel,
    ) -> Vec<fantastic_kernel::DynVerb> {
        Handler::dynamic_verbs(&*self.inner, agent, kernel)
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        Handler::record(&*self.inner)
    }
    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        if matches!(&call, verbs::Call::Read(r) if r.order.is_some())
            && self.gate.refuse_read.load(Ordering::SeqCst)
        {
            return Ok(Some(
                json!({"error": "gate: the store refuses this read", "reason": "unavailable"}),
            ));
        }
        let verbs::Call::Append(a) = &call else {
            return Handler::handle(&*self.inner, agent_id, call, kernel).await;
        };
        let rows: Vec<Seen> = a
            .rows
            .iter()
            .map(|r| {
                (
                    r.id.map_or(0, |n| n.get() as i64),
                    r.rest
                        .get("kind")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    r.rest.get("parent").and_then(Value::as_i64),
                )
            })
            .collect();
        self.gate.tried.lock().unwrap().push(rows.clone());
        self.gate.ev.notify_waiters();
        if self.gate.refuse.load(Ordering::SeqCst) {
            return Ok(Some(
                json!({"error": "gate: the store refuses this append", "reason": "unavailable"}),
            ));
        }
        loop {
            let lifted = self.gate.lifted.notified();
            tokio::pin!(lifted);
            lifted.as_mut().enable();
            if !self.gate.hold.load(Ordering::SeqCst) {
                break;
            }
            lifted.await;
        }
        let refuse_settle = *self.gate.refuse_settle.lock().unwrap();
        if let Some((pid, every)) = refuse_settle {
            let hit = a.rows.iter().any(|r| {
                r.rest.get("kind").and_then(Value::as_str) == Some("settle")
                    && r.rest.get("parent").and_then(Value::as_i64) == Some(pid)
                    && (every
                        || r.rest.get("outcome").and_then(|o| o.get("status"))
                            != Some(&json!("failed")))
            });
            if hit {
                return Ok(Some(
                    json!({"error": format!("gate: the settle row of {pid} cannot be stored")}),
                ));
            }
        }
        let out = Handler::handle(&*self.inner, agent_id, call, kernel).await?;
        if out.as_ref().is_some_and(|o| o.get("error").is_none()) {
            self.gate.accepted.lock().unwrap().push(rows);
            self.gate.ev.notify_waiters();
        }
        Ok(out)
    }
}

/// What the stand-in agents saw.
struct Agents {
    /// `ping`s run.
    pings: AtomicU64,
    /// `wait`s run.
    waits: AtomicU64,
    /// Each `reply` taken: `(re, were its call and settle rows in the store yet)`.
    replies: Mutex<Vec<(i64, bool)>>,
    /// Permits for `wait` to answer.
    go: Semaphore,
    ev: Notify,
}

impl Default for Agents {
    fn default() -> Self {
        Self {
            pings: AtomicU64::new(0),
            waits: AtomicU64::new(0),
            replies: Mutex::default(),
            go: Semaphore::new(0),
            ev: Notify::new(),
        }
    }
}

struct Rec {
    agents: Arc<Agents>,
    gate: Arc<Gate>,
}

fantastic_kernel::stand_in_verbs!(rec_verbs {
    PingV "ping" {  },
    WaitV "wait" {  },
    ReplyV "reply" {
        re: Option<i64>,
        target: Option<String>,
        verb: Option<String>,
        status: Option<String>,
        result: Option<serde_json::Value>,
    },
});

#[async_trait]
impl Handler for Rec {
    type Call = rec_verbs::Call;
    fn name(&self) -> &str {
        "rec.tools"
    }
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        rec_verbs::VERBS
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
        let p = call.payload();
        match p["type"].as_str() {
            Some("ping") => {
                self.agents.pings.fetch_add(1, Ordering::SeqCst);
            }
            Some("wait") => {
                self.agents.waits.fetch_add(1, Ordering::SeqCst);
                self.agents.go.acquire().await.expect("go").forget();
            }
            Some("reply") => {
                // whether the store holds both rows yet: a reply never waits for it
                let re = p["re"].as_i64().unwrap_or(0);
                let stored = self.gate.stored(re);
                self.agents.replies.lock().unwrap().push((re, stored));
                self.agents.ev.notify_waiters();
                return Ok(None);
            }
            _ => {}
        }
        Ok(Some(json!({"ok": true})))
    }
}

/// Wait (event-driven, guarded) until `cond` holds.
async fn until(ev: &Notify, what: &str, cond: impl Fn() -> bool) {
    let guard = Instant::now() + GUARD;
    loop {
        let n = ev.notified();
        tokio::pin!(n);
        n.as_mut().enable();
        if cond() {
            return;
        }
        let left = guard.saturating_duration_since(Instant::now());
        assert!(!left.is_zero(), "timed out waiting for: {what}");
        let _ = tokio::time::timeout(left, n).await;
    }
}

/// [`until`] for a state that has no event of its own: yields to the other tasks
/// between looks, ended by the guard.
async fn until_polled(what: &str, cond: impl Fn() -> bool) {
    let guard = Instant::now() + GUARD;
    while !cond() {
        assert!(Instant::now() < guard, "timed out waiting for: {what}");
        tokio::task::yield_now().await;
    }
}

struct World {
    k: Arc<Kernel>,
    gate: Arc<Gate>,
    store: Arc<RamStoreBundle>,
    agents: Arc<Agents>,
}

fn registry(gate: &Arc<Gate>, store: &Arc<RamStoreBundle>, agents: &Arc<Agents>) -> BundleRegistry {
    let mut reg = BundleRegistry::new();
    register_root_loader(&mut reg);
    reg.register(
        fantastic_ram_store::HANDLER_MODULE,
        GatedStore {
            inner: Arc::clone(store),
            gate: Arc::clone(gate),
        },
    );
    reg.register(
        "rec.tools",
        Rec {
            agents: Arc::clone(agents),
            gate: Arc::clone(gate),
        },
    );
    reg
}

fn root_id(k: &Arc<Kernel>) -> String {
    k.root().unwrap().id.0.clone()
}

async fn op(k: &Arc<Kernel>, target: &str, payload: Value) -> Outcome {
    send_settled(k, vec![Item::new(AgentId::from(target), payload)])
        .await
        .remove(0)
}

/// A kernel on `dir`: `a` may call `b`, both `rec.tools`; `memory` the gated
/// store. Started when `start`.
async fn world(dir: &std::path::Path, start: bool) -> World {
    let (gate, store, agents) = (
        Arc::<Gate>::default(),
        Arc::<RamStoreBundle>::default(),
        Arc::<Agents>::default(),
    );
    let k = bootstrap(
        registry(&gate, &store, &agents),
        BootstrapOptions::one_shot(dir.join(".fantastic"), dir),
    )
    .expect("boot")
    .kernel;
    op(&k, &root_id(&k), json!({"type": "boot"})).await;
    for (id, hm) in [
        ("a", "rec.tools"),
        ("b", "rec.tools"),
        ("memory", "ram_store.tools"),
    ] {
        let r = op(
            &k,
            "kernel",
            json!({"type": "create_agent", "parent_id": root_id(&k), "id": id, "handler_module": hm}),
        )
        .await
        .result;
        assert_eq!(r["id"], json!(id), "{r}");
    }
    grant(&k, "a", "b", json!({"call": ["*"]}));
    let mut patch = Map::new();
    patch.insert("memory_store_id".to_string(), json!("memory"));
    fantastic_kernel::test_support::update(&k, &AgentId::from(root_id(&k)), patch);
    if start {
        assert_eq!(k.start(false).await["started"], json!(true));
    }
    World {
        k,
        gate,
        store,
        agents,
    }
}

/// THE CRASH: what the store of `w` holds NOW — a parked `append` never landed —
/// becomes the store of a second kernel on the same dir, which then starts. The
/// first kernel is dead from here on: nothing it does later reaches that store.
async fn restart(w: &World, dir: &std::path::Path) -> World {
    restart_with(w, dir, Arc::<Gate>::default()).await
}

/// [`restart`] with the second kernel's store behind `gate`.
async fn restart_with(w: &World, dir: &std::path::Path, gate: Arc<Gate>) -> World {
    let dump =
        <verbs::Call as Parse>::parse("memory", &json!({"type": "dump"}), &[]).expect("dump");
    let tables = Handler::handle(&*w.store, &AgentId::from("memory"), dump, &w.k)
        .await
        .expect("dump")
        .expect("tables")["tables"]
        .clone();
    for id in w.k.agent_ids() {
        let a = w.k.resolve_target(id.as_str()).unwrap();
        fantastic_kernel::persistence::write_record_at(&a.agent_file(), &a.record()).unwrap();
    }
    let (store, agents) = (Arc::<RamStoreBundle>::default(), Arc::<Agents>::default());
    let k = bootstrap(
        registry(&gate, &store, &agents),
        BootstrapOptions::one_shot(dir.join(".fantastic"), dir),
    )
    .expect("reboot")
    .kernel;
    op(&k, "memory", json!({"type": "inject", "tables": tables})).await;
    assert_eq!(k.start(false).await["started"], json!(true));
    World {
        k,
        gate,
        store,
        agents,
    }
}

/// `a` sends `items` (each settles to `a`'s `reply`): the pids.
async fn send_as_a(k: &Arc<Kernel>, items: Vec<Item>) -> Vec<i64> {
    let acks = as_agent(AgentId::from("a"), k.send(items)).await;
    acks.iter()
        .map(|o| {
            assert_eq!(o.status, Status::Accepted, "{}", o.result);
            o.pid.expect("pid").get()
        })
        .collect()
}

fn replies(w: &World) -> Vec<(i64, bool)> {
    w.agents.replies.lock().unwrap().clone()
}

/// Has the gate been offered (and parked or refused) the settle row of `pid`?
fn offered_settle(gate: &Gate, pid: i64) -> bool {
    gate.tried()
        .iter()
        .flatten()
        .any(|(_, kind, parent)| kind == "settle" && *parent == Some(pid))
}

/// U8 (#1153): a reply runs without waiting for the store. With every write parked,
/// the replies of 20 calls all run, their rows held in RAM; once the store takes
/// writes again, every call and settle row lands.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn replies_run_without_waiting_for_the_store_and_the_rows_land_after() {
    let tmp = tempfile::TempDir::new().unwrap();
    let w = world(tmp.path(), true).await;
    w.gate.hold.store(true, Ordering::SeqCst);
    let pids = send_as_a(
        &w.k,
        (0..20)
            .map(|_| Item::new("b", json!({"type": "ping"})))
            .collect(),
    )
    .await;
    until(&w.agents.ev, "20 replies while the store is parked", || {
        replies(&w).len() == 20
    })
    .await;
    assert!(
        pids.iter().all(|pid| !w.gate.stored(*pid)),
        "no reply waited for its rows"
    );
    assert!(
        pids.iter().all(|pid| w.k.rows.contains(*pid)),
        "the call rows are held in RAM"
    );
    w.gate.lift();
    until(&w.gate.ev, "every row stored", || {
        pids.iter().all(|pid| w.gate.stored(*pid))
    })
    .await;
}

/// #1153: NO CALL PATH AWAITS THE STORE. The store's every write never returns (parked
/// for the whole test): calls from an agent and from the operator, a kernel verb among
/// them, still act, settle and are answered while a write hangs in the store.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn calls_complete_while_the_stores_write_never_returns() {
    let tmp = tempfile::TempDir::new().unwrap();
    let w = world(tmp.path(), true).await;
    w.gate.hold.store(true, Ordering::SeqCst);
    let before = w.gate.tried().len();
    let pids = send_as_a(
        &w.k,
        (0..5)
            .map(|_| Item::new("b", json!({"type": "ping"})))
            .collect(),
    )
    .await;
    until(&w.agents.ev, "every reply", || replies(&w).len() == 5).await;
    until(&w.gate.ev, "a write hanging in the store", || {
        w.gate.tried().len() > before
    })
    .await;
    let direct = op(&w.k, "b", json!({"type": "ping"})).await;
    assert_eq!(direct.status, Status::Completed, "{}", direct.result);
    let kernel_verb = op(&w.k, "kernel", json!({"type": "reflect"})).await;
    assert_eq!(
        kernel_verb.status,
        Status::Completed,
        "{}",
        kernel_verb.result
    );
    assert_eq!(w.agents.pings.load(Ordering::SeqCst), 6, "every call acted");
    assert!(
        w.gate
            .accepted()
            .iter()
            .flatten()
            .all(|(id, ..)| !pids.contains(id)),
        "nothing of them was stored"
    );
    assert!(
        pids.iter().all(|pid| w.k.rows.contains(*pid)),
        "their rows are held in RAM"
    );
    w.gate.lift();
}

/// U9 (with a crash): the store never took the settle (its `append` is parked when the
/// process dies). The caller was answered at once (no call waits for the store), and
/// the next kernel cuts the call: its settle row never landed. The call ran and its
/// reply was delivered, which the store cannot tell from a call cut mid-run, so the
/// cut is OUTCOME UNKNOWN (`failed`, never `cancelled`), and a resend under the same
/// name gets that same answer and never runs the call again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_crash_before_the_store_took_the_settle_cuts_the_call_at_the_next_start() {
    let tmp = tempfile::TempDir::new().unwrap();
    let w = world(tmp.path(), true).await;
    let pid = send_as_a(
        &w.k,
        vec![Item::new("b", json!({"type": "wait"})).with_id("job-cut")],
    )
    .await[0];
    // the call row reaches the store while the call runs
    w.k.flush_executions().await;
    assert!(w
        .gate
        .accepted()
        .iter()
        .flatten()
        .any(|(id, kind, _)| *id == pid && kind == "call"));
    // then the store stalls, and the call settles into it
    w.gate.hold.store(true, Ordering::SeqCst);
    w.agents.go.add_permits(1);
    until(&w.gate.ev, "the settle row offered to the store", || {
        offered_settle(&w.gate, pid)
    })
    .await;
    until(&w.agents.ev, "the reply", || !replies(&w).is_empty()).await;
    assert!(!w.gate.stored(pid));
    assert_eq!(
        replies(&w),
        vec![(pid, false)],
        "answered without waiting for the store"
    );

    let w2 = restart(&w, tmp.path()).await;
    // the cut call's settle is sealed until the store took it: the flush (behind
    // any write in flight) is the point where it is seen
    w2.k.flush_executions().await;
    let ledger = op(&w2.k, "kernel", json!({"type": "ledger", "limit": 1000}))
        .await
        .result;
    let cut = ledger["executions"]
        .as_array()
        .and_then(|a| a.iter().find(|e| e["id"] == json!(pid)).cloned())
        .unwrap_or_else(|| panic!("the cut call is in the ledger: {ledger}"));
    assert_eq!(cut["status"], json!("failed"), "{cut}");
    // a named call's ledger entry keeps its whole result
    assert_eq!(
        cut["outcome"]["result"]["error"],
        json!(cut_by_restart()),
        "{cut}"
    );

    // a resend under the same name joins the cut execution: the same answer, no re-run
    let again = send_as_a(
        &w2.k,
        vec![Item::new("b", json!({"type": "wait"})).with_id("job-cut")],
    )
    .await;
    assert_eq!(again, vec![pid], "the name resolves to the cut execution");
    until(&w2.agents.ev, "the recorded answer", || {
        !replies(&w2).is_empty()
    })
    .await;
    assert_eq!(replies(&w2)[0].0, pid);
    assert_eq!(
        w2.agents.waits.load(Ordering::SeqCst),
        0,
        "the cut call ran again"
    );
}

/// U9, the other half: the store took the settle before the crash. The call is
/// not cut, and a re-send by name returns the recorded outcome without running
/// the handler again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_settle_the_store_took_survives_a_crash_and_a_named_resend_does_not_rerun() {
    let tmp = tempfile::TempDir::new().unwrap();
    let w = world(tmp.path(), true).await;
    let pid = send_as_a(
        &w.k,
        vec![Item::new("b", json!({"type": "ping"})).with_id("job-1")],
    )
    .await[0];
    until(&w.agents.ev, "the reply", || !replies(&w).is_empty()).await;
    assert_eq!(replies(&w)[0].0, pid);
    until(&w.gate.ev, "the call and settle rows stored", || {
        w.gate.stored(pid)
    })
    .await;
    assert_eq!(w.agents.pings.load(Ordering::SeqCst), 1);

    let w2 = restart(&w, tmp.path()).await;
    let again = send_as_a(
        &w2.k,
        vec![Item::new("b", json!({"type": "ping"})).with_id("job-1")],
    )
    .await;
    assert_eq!(
        again,
        vec![pid],
        "the name resolves to the recorded execution"
    );
    until(&w2.agents.ev, "the recorded reply", || {
        !replies(&w2).is_empty()
    })
    .await;
    assert_eq!(replies(&w2)[0].0, pid);
    assert_eq!(
        w2.agents.pings.load(Ordering::SeqCst),
        0,
        "the handler ran again"
    );
    let ledger = op(&w2.k, "kernel", json!({"type": "ledger", "limit": 1000}))
        .await
        .result;
    let entry = ledger["executions"]
        .as_array()
        .and_then(|a| a.iter().find(|e| e["id"] == json!(pid)).cloned())
        .unwrap_or_else(|| panic!("the call is in the ledger: {ledger}"));
    assert_eq!(entry["status"], json!("completed"), "not cut: {entry}");
}

/// Is a settle row of execution `pid` held in RAM?
fn settle_held(k: &Arc<Kernel>, pid: i64) -> bool {
    k.rows
        .all()
        .iter()
        .any(|r| r["kind"] == "settle" && r["parent"] == json!(pid))
}

/// The ledger entry of execution `pid`.
async fn entry(k: &Arc<Kernel>, pid: i64) -> Value {
    let ledger = op(k, "kernel", json!({"type": "ledger", "limit": 1000}))
        .await
        .result;
    ledger["executions"]
        .as_array()
        .and_then(|a| a.iter().find(|e| e["id"] == json!(pid)).cloned())
        .unwrap_or_else(|| panic!("execution {pid} is in the ledger: {ledger}"))
}

/// #1153: a settle row the store refuses ON ITS OWN is ONE dead letter. A small settle
/// row (`failed`, the store refused the record) is stored in its place, so it is
/// announced once, the ledger lists it failed, `ack_deadletter` retires it, a named
/// resend joins it and never runs the call again, and a restart does not cut it a
/// second time.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_settle_refused_on_its_own_is_one_dead_letter_and_a_named_resend_never_reruns() {
    let tmp = tempfile::TempDir::new().unwrap();
    let w = world(tmp.path(), true).await;
    let mut inbox = w.k.ensure_inbox(&AgentId::from("a"));
    w.gate.hold.store(true, Ordering::SeqCst);
    let pid = send_as_a(
        &w.k,
        vec![Item::new("b", json!({"type": "ping"})).with_id("pay-42")],
    )
    .await[0];
    *w.gate.refuse_settle.lock().unwrap() = Some((pid, false));
    until(&w.agents.ev, "the reply", || !replies(&w).is_empty()).await;
    w.gate.lift();
    // the refused settle is replaced, and the replacement lands
    for _ in 0..4 {
        if w.gate.stored(pid) {
            break;
        }
        w.k.flush_executions().await;
    }
    assert!(w.gate.stored(pid), "the replacement settle row is stored");
    let mut told = Vec::new();
    while let Some(ev) = inbox.try_recv() {
        if ev.payload["type"] == json!("on_deadletter") && ev.payload["id"] == json!(pid) {
            told.push(ev.payload);
        }
    }
    assert_eq!(told.len(), 1, "announced once: {told:?}");
    assert_eq!(told[0]["status"], json!("failed"), "{told:?}");
    assert_eq!(entry(&w.k, pid).await["status"], json!("failed"));

    // a resend by name joins the dead letter: the call does not run again
    let again = send_as_a(
        &w.k,
        vec![Item::new("b", json!({"type": "ping"})).with_id("pay-42")],
    )
    .await;
    assert_eq!(again, vec![pid], "the name resolves to the dead letter");
    until(&w.agents.ev, "the recorded answer", || {
        replies(&w).len() == 2
    })
    .await;
    assert_eq!(
        w.agents.pings.load(Ordering::SeqCst),
        1,
        "the call ran again"
    );
    let r = op(&w.k, "kernel", json!({"type": "ack_deadletter", "id": pid}))
        .await
        .result;
    assert_eq!(r["acked"], json!(true), "{r}");

    // a restart does not report it again, and the name still joins it
    let w2 = restart(&w, tmp.path()).await;
    assert!(
        w2.k.take_cut(&AgentId::from("a")).is_empty(),
        "not cut again at the restart"
    );
    // the outcome reached `a` in the first process: the start delivers no second reply
    // (the replacement settle is a record, not a reply)
    assert!(
        !w2.k
            .rows
            .all()
            .iter()
            .any(|r| r["kind"] == "delivered" && r["parent"] == json!(pid)),
        "the start delivered the execution again"
    );
    assert!(
        replies(&w2).is_empty(),
        "a reply before the resend: {:?}",
        replies(&w2)
    );
    let again = send_as_a(
        &w2.k,
        vec![Item::new("b", json!({"type": "ping"})).with_id("pay-42")],
    )
    .await;
    assert_eq!(again, vec![pid]);
    until(&w2.agents.ev, "the recorded answer", || {
        !replies(&w2).is_empty()
    })
    .await;
    let got = replies(&w2);
    assert_eq!(got.len(), 1, "exactly one reply, the resend's: {got:?}");
    assert_eq!(got[0].0, pid);
    assert_eq!(
        w2.agents.pings.load(Ordering::SeqCst),
        0,
        "the call ran again after the restart"
    );
}

/// #1153: a settle row refused on its own whose REPLACEMENT is refused too leaves a call
/// with no settle row. It is not replaced a second time; a named resend finds the call
/// with no settle and no ledger entry and settles it outcome unknown, as a restart's cut
/// does: the call never runs again, and `ack_deadletter` retires it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_whose_settle_and_replacement_are_refused_is_outcome_unknown_on_a_named_resend() {
    let tmp = tempfile::TempDir::new().unwrap();
    let w = world(tmp.path(), true).await;
    w.gate.hold.store(true, Ordering::SeqCst);
    let pid = send_as_a(
        &w.k,
        vec![Item::new("b", json!({"type": "ping"})).with_id("pay-42")],
    )
    .await[0];
    *w.gate.refuse_settle.lock().unwrap() = Some((pid, true));
    until(&w.agents.ev, "the reply", || !replies(&w).is_empty()).await;
    w.gate.lift();
    w.k.flush_executions().await;
    // a later call lands after the replacement, which is refused on its own too
    send_as_a(&w.k, vec![Item::new("b", json!({"type": "ping"}))]).await;
    until(&w.agents.ev, "the later reply", || replies(&w).len() == 2).await;
    for _ in 0..4 {
        if !settle_held(&w.k, pid) {
            break;
        }
        w.k.flush_executions().await;
    }
    assert!(
        !settle_held(&w.k, pid),
        "the refused replacement is not replaced again"
    );
    assert_eq!(w.agents.pings.load(Ordering::SeqCst), 2);

    let again = send_as_a(
        &w.k,
        vec![Item::new("b", json!({"type": "ping"})).with_id("pay-42")],
    )
    .await;
    assert_eq!(again, vec![pid], "the name resolves to the call it named");
    until(&w.agents.ev, "the answer", || replies(&w).len() == 3).await;
    assert_eq!(
        w.agents.pings.load(Ordering::SeqCst),
        2,
        "the call ran again"
    );
    let e = entry(&w.k, pid).await;
    assert_eq!(e["status"], json!("failed"), "{e}");
    assert_eq!(
        e["outcome"]["result"]["error"],
        json!(cut_by_restart()),
        "{e}"
    );
    let r = op(&w.k, "kernel", json!({"type": "ack_deadletter", "id": pid}))
        .await
        .result;
    assert_eq!(r["acked"], json!(true), "{r}");
}

/// #1153: a start that cannot read the calls it would cut cuts nothing. A named resend of the call the
/// kill left with no settle row then finds it with no settle and no ledger entry: outcome
/// unknown, and the call never runs again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cut_the_start_could_not_read_is_outcome_unknown_on_a_named_resend() {
    let tmp = tempfile::TempDir::new().unwrap();
    let w = world(tmp.path(), true).await;
    let pid = send_as_a(
        &w.k,
        vec![Item::new("b", json!({"type": "wait"})).with_id("pay-43")],
    )
    .await[0];
    w.k.flush_executions().await;
    assert!(w
        .gate
        .accepted()
        .iter()
        .flatten()
        .any(|(id, kind, _)| *id == pid && kind == "call"));
    w.gate.hold.store(true, Ordering::SeqCst);
    w.agents.go.add_permits(1);
    until(&w.gate.ev, "the settle row offered to the store", || {
        offered_settle(&w.gate, pid)
    })
    .await;
    until(&w.agents.ev, "the reply", || !replies(&w).is_empty()).await;
    assert_eq!(w.agents.waits.load(Ordering::SeqCst), 1);

    let gate = Arc::<Gate>::default();
    gate.refuse_read.store(true, Ordering::SeqCst);
    let w2 = restart_with(&w, tmp.path(), Arc::clone(&gate)).await;
    assert!(
        w2.k.take_cut(&AgentId::from("a")).is_empty(),
        "the start read nothing to cut"
    );
    gate.refuse_read.store(false, Ordering::SeqCst);
    let again = send_as_a(
        &w2.k,
        vec![Item::new("b", json!({"type": "wait"})).with_id("pay-43")],
    )
    .await;
    assert_eq!(again, vec![pid], "the name resolves to the call it named");
    until(&w2.agents.ev, "the answer", || !replies(&w2).is_empty()).await;
    assert_eq!(
        w2.agents.waits.load(Ordering::SeqCst),
        0,
        "the call ran again"
    );
    let e = entry(&w2.k, pid).await;
    assert_eq!(e["status"], json!("failed"), "{e}");
    assert_eq!(
        e["outcome"]["result"]["error"],
        json!(cut_by_restart()),
        "{e}"
    );
}

/// U10 (#1153): a re-send by name of an execution that settled while its rows are not
/// stored yet (the store's write is parked) joins it and is answered at once, as the
/// first call was: nothing waits for the store. Once the store takes writes, the rows
/// land, and the handler ran once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_named_resend_of_a_settled_execution_joins_it_without_waiting_for_the_store() {
    let tmp = tempfile::TempDir::new().unwrap();
    let w = world(tmp.path(), true).await;
    w.gate.hold.store(true, Ordering::SeqCst);
    let pid = send_as_a(
        &w.k,
        vec![Item::new("b", json!({"type": "ping"})).with_id("job-2")],
    )
    .await[0];
    until(&w.agents.ev, "the first reply", || replies(&w).len() == 1).await;
    let joined = send_as_a(
        &w.k,
        vec![Item::new("b", json!({"type": "ping"})).with_id("job-2")],
    )
    .await;
    assert_eq!(joined, vec![pid], "the re-send joins the settled execution");
    until(&w.agents.ev, "both replies, the store still parked", || {
        replies(&w).len() == 2
    })
    .await;
    assert_eq!(
        replies(&w),
        vec![(pid, false), (pid, false)],
        "neither waited for the store"
    );
    assert_eq!(w.agents.pings.load(Ordering::SeqCst), 1, "ran once");
    w.gate.lift();
    until(&w.gate.ev, "the rows stored", || w.gate.stored(pid)).await;
}

/// U12 (#1153): a call acts and settles at once while the store refuses every write;
/// its rows are held in RAM and retried, and land once the store accepts.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_acts_while_the_store_refuses_every_write_and_its_rows_land_once_it_recovers() {
    let tmp = tempfile::TempDir::new().unwrap();
    let w = world(tmp.path(), true).await;
    w.gate.refuse.store(true, Ordering::SeqCst);
    let pid = send_as_a(&w.k, vec![Item::new("b", json!({"type": "ping"}))]).await[0];
    until(&w.agents.ev, "the reply, the store refusing", || {
        !replies(&w).is_empty()
    })
    .await;
    assert_eq!(
        replies(&w),
        vec![(pid, false)],
        "acted and answered without its rows stored"
    );
    assert_eq!(w.agents.pings.load(Ordering::SeqCst), 1);
    // refused twice: the rows were retried, and they stay in RAM
    until(&w.gate.ev, "two refused writes of the settle", || {
        w.gate
            .tried()
            .iter()
            .filter(|b| {
                b.iter()
                    .any(|(_, kind, parent)| kind == "settle" && *parent == Some(pid))
            })
            .count()
            >= 2
    })
    .await;
    assert!(w.k.rows.contains(pid), "the call row is held in RAM");
    w.gate.refuse.store(false, Ordering::SeqCst);
    until(&w.gate.ev, "the rows stored once the store accepts", || {
        w.gate.stored(pid)
    })
    .await;
}

/// U11: ONE write is in flight and what arrives meanwhile goes in the next, so a
/// burst is GROUPED (fewer writes than calls), and a lone call waits for nothing.
/// The ORDER of what reaches
/// the store holds too: within a write, ids ascend; a call row is written in the
/// same or an earlier write than its settle row, and a settle row in the same or
/// an earlier write than its `delivered` row.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_flusher_groups_what_arrives_during_a_write_and_keeps_the_row_order() {
    let tmp = tempfile::TempDir::new().unwrap();
    let w = world(tmp.path(), true).await;
    w.k.flush_executions().await;
    let before = w.gate.accepted().len();
    let n = 500;
    let pids = send_as_a(
        &w.k,
        (0..n)
            .map(|_| Item::new("b", json!({"type": "ping"})))
            .collect(),
    )
    .await;
    until(&w.agents.ev, "every reply", || replies(&w).len() == n).await;
    let writes = w.gate.accepted().len() - before;
    assert!(writes < n / 4, "{n} calls took {writes} writes");

    // a lone call: answered at once
    let t = Instant::now();
    send_as_a(&w.k, vec![Item::new("b", json!({"type": "ping"}))]).await;
    until(&w.agents.ev, "the lone reply", || {
        replies(&w).len() == n + 1
    })
    .await;
    let took = t.elapsed();
    assert!(
        took < Duration::from_millis(100),
        "a lone call waited {took:?} (no timer is on its way)"
    );

    w.k.flush_executions().await;
    let batches = w.gate.accepted();
    let mut at: std::collections::HashMap<(String, i64), usize> = std::collections::HashMap::new();
    for (i, b) in batches.iter().enumerate() {
        let ids: Vec<i64> = b.iter().map(|r| r.0).collect();
        assert!(
            ids.windows(2).all(|p| p[0] < p[1]),
            "write {i} out of order: {ids:?}"
        );
        for (id, kind, parent) in b {
            match kind.as_str() {
                "call" => {
                    at.insert(("call".into(), *id), i);
                }
                "settle" | "delivered" => {
                    at.insert((kind.clone(), parent.unwrap_or(0)), i);
                }
                _ => {}
            }
        }
    }
    for pid in pids {
        let call = at[&("call".to_string(), pid)];
        let settle = at[&("settle".to_string(), pid)];
        let delivered = at[&("delivered".to_string(), pid)];
        assert!(
            call <= settle && settle <= delivered,
            "{pid}: call {call}, settle {settle}, delivered {delivered}"
        );
    }
}

/// U13: a kernel that was never started answers at once, as any, and keeps its rows
/// in RAM (no flusher runs to store them).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unstarted_kernel_releases_at_once_and_keeps_its_rows() {
    let tmp = tempfile::TempDir::new().unwrap();
    let w = world(tmp.path(), false).await;
    w.gate.hold.store(true, Ordering::SeqCst);
    let pid = send_as_a(&w.k, vec![Item::new("b", json!({"type": "ping"}))]).await[0];
    until(&w.agents.ev, "the reply", || !replies(&w).is_empty()).await;
    assert_eq!(replies(&w), vec![(pid, false)]);
    assert!(w.k.rows.contains(pid), "the call row stays in RAM");
    assert!(w.gate.tried().is_empty(), "nothing was written");
}
