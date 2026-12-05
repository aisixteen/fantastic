//! #851 IN-PROCESS DURABILITY: a settle is RELEASED — its reply, its
//! continuation, its joiners, a re-send by name — only once the memory store has
//! ACCEPTED the batch holding its call and settle rows. A store that refuses keeps
//! the settle waiting, and the rows are retried with it; a kernel that dies
//! before the store took them told nobody.
//!
//! The store here is a ram_store behind a GATE that records what each `append`
//! carried, can refuse it, or can park it (a crash in the middle of the write).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use fantastic_kernel::bootstrap::{bootstrap, BootstrapOptions};
use fantastic_kernel::bundle::{BundleError, BundleRegistry, Handler, Reply};
use fantastic_kernel::executions::CUT_BY_RESTART;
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
    fn dynamic_verbs(&self, agent: &fantastic_kernel::Agent) -> Vec<fantastic_kernel::DynVerb> {
        Handler::dynamic_verbs(&*self.inner, agent)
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
        let verbs::Call::Append(a) = &call else {
            return Handler::handle(&*self.inner, agent_id, call, kernel).await;
        };
        let rows: Vec<Seen> = a
            .rows
            .iter()
            .map(|r| {
                (
                    r.id.map_or(0, |n| n.get() as i64),
                    r.rest.get("kind").and_then(Value::as_str).unwrap_or("").to_string(),
                    r.rest.get("parent").and_then(Value::as_i64),
                )
            })
            .collect();
        self.gate.tried.lock().unwrap().push(rows.clone());
        self.gate.ev.notify_waiters();
        if self.gate.refuse.load(Ordering::SeqCst) {
            return Ok(Some(json!({"error": "gate: the store refuses this append", "reason": "unavailable"})));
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
    /// Each `reply` taken: `(re, were its call and settle rows in the store)`.
    replies: Mutex<Vec<(i64, bool)>>,
    /// Permits for `wait` to answer.
    go: Semaphore,
    ev: Notify,
}

impl Default for Agents {
    fn default() -> Self {
        Self {
            pings: AtomicU64::new(0),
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
    fn dynamic_verbs(&self, agent: &fantastic_kernel::Agent) -> Vec<fantastic_kernel::DynVerb> {
        rec_verbs::dynamic_verbs(agent)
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
                self.agents.go.acquire().await.expect("go").forget();
            }
            Some("reply") => {
                // D1, AT THE INSTANT THE REPLY RUNS: the store holds both rows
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
        GatedStore { inner: Arc::clone(store), gate: Arc::clone(gate) },
    );
    reg.register("rec.tools", Rec { agents: Arc::clone(agents), gate: Arc::clone(gate) });
    reg
}

fn root_id(k: &Arc<Kernel>) -> String {
    k.root().unwrap().id.0.clone()
}

async fn op(k: &Arc<Kernel>, target: &str, payload: Value) -> Outcome {
    send_settled(k, vec![Item::new(AgentId::from(target), payload)]).await.remove(0)
}

/// A kernel on `dir`: `a` may call `b`, both `rec.tools`; `memory` the gated
/// store. Started when `start`.
async fn world(dir: &std::path::Path, start: bool) -> World {
    let (gate, store, agents) = (Arc::<Gate>::default(), Arc::<RamStoreBundle>::default(), Arc::<Agents>::default());
    let k = bootstrap(registry(&gate, &store, &agents), BootstrapOptions::one_shot(dir.join(".fantastic"), dir))
        .expect("boot")
        .kernel;
    op(&k, &root_id(&k), json!({"type": "boot"})).await;
    for (id, hm) in [("a", "rec.tools"), ("b", "rec.tools"), ("memory", "ram_store.tools")] {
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
    World { k, gate, store, agents }
}

/// THE CRASH: what the store of `w` holds NOW — a parked `append` never landed —
/// becomes the store of a second kernel on the same dir, which then starts. The
/// first kernel is dead from here on: nothing it does later reaches that store.
async fn restart(w: &World, dir: &std::path::Path) -> World {
    let dump = <verbs::Call as Parse>::parse("memory", &json!({"type": "dump"}), &[]).expect("dump");
    let tables = Handler::handle(&*w.store, &AgentId::from("memory"), dump, &w.k)
        .await
        .expect("dump")
        .expect("tables")["tables"]
        .clone();
    for id in w.k.agent_ids() {
        let a = w.k.resolve_target(id.as_str()).unwrap();
        fantastic_kernel::persistence::write_record_at(&a.agent_file(), &a.record()).unwrap();
    }
    let (gate, store, agents) = (Arc::<Gate>::default(), Arc::<RamStoreBundle>::default(), Arc::<Agents>::default());
    let k = bootstrap(registry(&gate, &store, &agents), BootstrapOptions::one_shot(dir.join(".fantastic"), dir))
        .expect("reboot")
        .kernel;
    op(&k, "memory", json!({"type": "inject", "tables": tables})).await;
    assert_eq!(k.start(false).await["started"], json!(true));
    World { k, gate, store, agents }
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

/// U8 (D1): at the instant a call's reply runs, its call row and its settle row
/// are already in the store.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reply_runs_only_once_its_call_and_settle_rows_are_stored() {
    let tmp = tempfile::TempDir::new().unwrap();
    let w = world(tmp.path(), true).await;
    let pids = send_as_a(&w.k, (0..20).map(|_| Item::new("b", json!({"type": "ping"}))).collect()).await;
    until(&w.agents.ev, "20 replies", || replies(&w).len() == 20).await;
    let got = replies(&w);
    for pid in &pids {
        assert!(got.contains(&(*pid, true)), "{pid} replied before its rows were stored: {got:?}");
    }
    // nothing is left waiting once the rows are out
    w.k.flush_executions().await;
    assert_eq!(w.k.rows.waiting(), 0);
}

/// U9 (D1 with a crash): the store never took the settle (its `append` is parked
/// when the process dies). The caller never got a reply, and the next kernel cuts
/// the call — consistent, since nobody was told otherwise.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_crash_before_the_store_took_the_settle_told_nobody_and_cuts_the_call() {
    let tmp = tempfile::TempDir::new().unwrap();
    let w = world(tmp.path(), true).await;
    let pid = send_as_a(&w.k, vec![Item::new("b", json!({"type": "wait"}))]).await[0];
    // the call row reaches the store while the call runs
    w.k.flush_executions().await;
    assert!(w.gate.accepted().iter().flatten().any(|(id, kind, _)| *id == pid && kind == "call"));
    // then the store stalls, and the call settles into it
    w.gate.hold.store(true, Ordering::SeqCst);
    w.agents.go.add_permits(1);
    until(&w.gate.ev, "the settle row offered to the store", || offered_settle(&w.gate, pid)).await;
    assert!(!w.gate.stored(pid));
    assert_eq!(replies(&w), vec![], "a settle the store did not take was released");
    assert_eq!(w.k.rows.waiting(), 1, "the settle waits for the store");

    let w2 = restart(&w, tmp.path()).await;
    // the cut call's settle is sealed until the store took it: the flush (behind
    // any write in flight) is the point where it is seen
    w2.k.flush_executions().await;
    let ledger = op(&w2.k, "kernel", json!({"type": "ledger", "limit": 1000})).await.result;
    let cut = ledger["executions"]
        .as_array()
        .and_then(|a| a.iter().find(|e| e["id"] == json!(pid)).cloned())
        .unwrap_or_else(|| panic!("the cut call is in the ledger: {ledger}"));
    assert_eq!(cut["status"], json!("cancelled"), "{cut}");
    assert_eq!(cut["outcome"]["error"], json!(CUT_BY_RESTART), "{cut}");
    // and the dead kernel still told nobody
    assert_eq!(replies(&w), vec![]);
}

/// U9, the other half: the store took the settle before the crash. The call is
/// not cut, and a re-send by name returns the recorded outcome without running
/// the handler again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_settle_the_store_took_survives_a_crash_and_a_named_resend_does_not_rerun() {
    let tmp = tempfile::TempDir::new().unwrap();
    let w = world(tmp.path(), true).await;
    let pid = send_as_a(&w.k, vec![Item::new("b", json!({"type": "ping"})).with_id("job-1")]).await[0];
    until(&w.agents.ev, "the reply", || !replies(&w).is_empty()).await;
    assert_eq!(replies(&w), vec![(pid, true)]);
    assert_eq!(w.agents.pings.load(Ordering::SeqCst), 1);

    let w2 = restart(&w, tmp.path()).await;
    let again = send_as_a(&w2.k, vec![Item::new("b", json!({"type": "ping"})).with_id("job-1")]).await;
    assert_eq!(again, vec![pid], "the name resolves to the recorded execution");
    until(&w2.agents.ev, "the recorded reply", || !replies(&w2).is_empty()).await;
    assert_eq!(replies(&w2)[0].0, pid);
    assert_eq!(w2.agents.pings.load(Ordering::SeqCst), 0, "the handler ran again");
    let ledger = op(&w2.k, "kernel", json!({"type": "ledger", "limit": 1000})).await.result;
    let entry = ledger["executions"]
        .as_array()
        .and_then(|a| a.iter().find(|e| e["id"] == json!(pid)).cloned())
        .unwrap_or_else(|| panic!("the call is in the ledger: {ledger}"));
    assert_eq!(entry["status"], json!("completed"), "not cut: {entry}");
}

/// U10: a re-send by name of a SEALED execution (settled, its rows not yet
/// stored) joins it, and both get the outcome only at the release.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_named_resend_of_a_sealed_execution_joins_and_is_told_at_the_release() {
    let tmp = tempfile::TempDir::new().unwrap();
    let w = world(tmp.path(), true).await;
    w.gate.hold.store(true, Ordering::SeqCst);
    let pid = send_as_a(&w.k, vec![Item::new("b", json!({"type": "ping"})).with_id("job-2")]).await[0];
    // the first batch (the call row) is parked in the store; the settle follows in
    // the next, and the execution is sealed: it has its outcome, not yet seen
    until_polled("the execution sealed", || w.k.ledger.is_done(pid)).await;
    let joined = send_as_a(&w.k, vec![Item::new("b", json!({"type": "ping"})).with_id("job-2")]).await;
    assert_eq!(joined, vec![pid], "the re-send joins the sealed execution");
    assert_eq!(replies(&w), vec![], "nothing is told before the store took the rows");
    w.gate.lift();
    until(&w.agents.ev, "both replies", || replies(&w).len() == 2).await;
    assert_eq!(replies(&w), vec![(pid, true), (pid, true)]);
    assert_eq!(w.agents.pings.load(Ordering::SeqCst), 1, "ran once");
}

/// U12: a store that refuses keeps the settle WAITING, with its rows; the rows are
/// retried, and the first accepted write releases it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refused_write_keeps_the_settle_waiting_until_the_store_accepts() {
    let tmp = tempfile::TempDir::new().unwrap();
    let w = world(tmp.path(), true).await;
    w.gate.refuse.store(true, Ordering::SeqCst);
    let pid = send_as_a(&w.k, vec![Item::new("b", json!({"type": "ping"}))]).await[0];
    // refused twice: the rows were retried
    until(&w.gate.ev, "two refused writes of the settle", || {
        w.gate
            .tried()
            .iter()
            .filter(|b| b.iter().any(|(_, kind, parent)| kind == "settle" && *parent == Some(pid)))
            .count()
            >= 2
    })
    .await;
    assert_eq!(replies(&w), vec![], "released without its rows stored");
    assert!(w.k.ledger.is_done(pid), "sealed, not lost");
    assert!(w.k.rows.contains(pid), "the call row is still held");
    assert_eq!(w.k.rows.waiting(), 1);
    w.gate.refuse.store(false, Ordering::SeqCst);
    until(&w.agents.ev, "the reply", || !replies(&w).is_empty()).await;
    assert_eq!(replies(&w), vec![(pid, true)]);
    assert_eq!(w.k.rows.waiting(), 0);
}

/// U11: ONE write is in flight and what arrives meanwhile goes in the next, so a
/// burst is GROUPED (fewer writes than calls) and a lone call waits for no timer.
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
    let pids = send_as_a(&w.k, (0..n).map(|_| Item::new("b", json!({"type": "ping"}))).collect()).await;
    until(&w.agents.ev, "every reply", || replies(&w).len() == n).await;
    let writes = w.gate.accepted().len() - before;
    assert!(writes < n / 4, "{n} calls took {writes} writes");
    assert!(replies(&w).iter().all(|(_, stored)| *stored));

    // a lone call: released after one write
    let t = Instant::now();
    send_as_a(&w.k, vec![Item::new("b", json!({"type": "ping"}))]).await;
    until(&w.agents.ev, "the lone reply", || replies(&w).len() == n + 1).await;
    let took = t.elapsed();
    assert!(took < Duration::from_millis(100), "a lone call waited {took:?} (no timer is on its way)");

    w.k.flush_executions().await;
    let batches = w.gate.accepted();
    let mut at: std::collections::HashMap<(String, i64), usize> = std::collections::HashMap::new();
    for (i, b) in batches.iter().enumerate() {
        let ids: Vec<i64> = b.iter().map(|r| r.0).collect();
        assert!(ids.windows(2).all(|p| p[0] < p[1]), "write {i} out of order: {ids:?}");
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
        assert!(call <= settle && settle <= delivered, "{pid}: call {call}, settle {settle}, delivered {delivered}");
    }
}

/// U13: a kernel that was never started releases at once (nothing could be
/// durable), and keeps its rows in RAM.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unstarted_kernel_releases_at_once_and_keeps_its_rows() {
    let tmp = tempfile::TempDir::new().unwrap();
    let w = world(tmp.path(), false).await;
    w.gate.hold.store(true, Ordering::SeqCst);
    let pid = send_as_a(&w.k, vec![Item::new("b", json!({"type": "ping"}))]).await[0];
    until(&w.agents.ev, "the reply", || !replies(&w).is_empty()).await;
    assert_eq!(replies(&w), vec![(pid, false)]);
    assert_eq!(w.k.rows.waiting(), 0);
    assert!(w.k.rows.contains(pid), "the call row stays in RAM");
    assert!(w.gate.tried().is_empty(), "nothing was written");
}
