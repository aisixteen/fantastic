//! AN AI's PASSES, followed off its own `status` events — never polled — and the
//! check every drive loop shares: has the chain ENDED?
//!
//! EVERYTHING IS ASYNC (#795). A pass runs as STEPS: its reads, its model call (a call
//! on its PROVIDER, that agent's task) and its row writes hold no task of the AI's own,
//! so `ps` cannot say a pass is running. The AI says it: `thinking` when a pass
//! starts, `done` or `failed` when it ends.

use super::proxy::quote_str;
use crate::fixtures::passes::Watch;
use crate::host::HostKernel;
use crate::value::truthy;
use crate::Result;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::watch;
use tokio::time::Instant;

/// Seconds of quiet after an answer with no call before the chain is checked for the end.
pub const DONE_QUIET: f64 = 1.0;
/// The drive loop's poll step.
pub const TICK: f64 = 0.5;
/// Minimum seconds between two `ps` checks of one chain.
pub const PS_EVERY: f64 = 2.0;
/// Nothing in flight anywhere for this long ends a wait on a swarm. The swarm tests run
/// no clock, so a quiet kernel stays quiet — without this a swarm that never started
/// would sit out its whole window.
pub const IDLE_END: f64 = 30.0;
/// The per-send ceiling (the call deadline): no pass outlives it, so a pass whose end
/// event never came stops counting as live after it.
pub const SEND_CEILING: f64 = 600.0;
/// A status poll (`ps`) past this counts as nothing seen.
pub const POLL_BOUND: Duration = Duration::from_secs(30);
/// Kernel service work and the driver's own calls — never a peer still working. A
/// `reflect` is a read the driver and the probes poll with, so it is never work in
/// flight, the AI's own row included: counted, a poll's own call would hold the chain.
pub const QUIET_VERBS: [&str; 6] = [
    "ps",
    "reflect",
    "persist_writer",
    "flush_executions",
    "ws_drain",
    "inbound_call",
];

/// Is a `ps` row work in flight (not a status poll or service work)?
fn is_work(t: &Value) -> bool {
    !t["verb"].as_str().is_some_and(|v| QUIET_VERBS.contains(&v))
}
/// An AI's `status` phases while one of its passes runs, and the two that end it.
pub const PASS_ON: [&str; 3] = ["thinking", "streaming", "retrying"];
/// The phases that end a pass.
pub const PASS_OFF: [&str; 2] = ["done", "failed"];

/// What runs when a pass ends.
pub type EndCallback = Arc<dyn Fn() -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

#[derive(Default)]
struct PState {
    phase: Option<String>,
    at: Option<Instant>,
    starts: u64,
    ends: u64,
    /// Each pass that ended failed, or done with a reason other than ok: its error or reason.
    failures: Vec<String>,
}

struct Inner {
    st: Mutex<PState>,
    changed: watch::Sender<u64>,
    on_end: Mutex<Vec<EndCallback>>,
    watch: Mutex<Option<Watch>>,
    /// The ids of the calls the AI MADE (state `row` events of kind `call` whose `caller`
    /// is it). A task's id is its call's id, and a task a call spawned names that call as
    /// its `parent`: so a `ps` row with one of these ids, or whose parent is one, is work
    /// the AI started — a call still open, or a job its `start` acked and left running (an
    /// exec job's pump is a task of the runner whose `parent` is the `start`, its id the
    /// job id; the job's exit then arrives as a message that wakes the AI).
    calls: Mutex<HashSet<i64>>,
}

/// An AI's passes, followed off its own `status` events. Cheap to clone: every clone
/// is the same follower.
#[derive(Clone)]
pub struct Passes {
    inner: Arc<Inner>,
}

impl Default for Passes {
    fn default() -> Self {
        Self::new()
    }
}

impl Passes {
    /// A follower no watcher feeds yet (feed it with [`Passes::note`]).
    #[must_use]
    pub fn new() -> Self {
        let (changed, _) = watch::channel(0);
        Self {
            inner: Arc::new(Inner {
                st: Mutex::new(PState::default()),
                changed,
                on_end: Mutex::new(Vec::new()),
                watch: Mutex::new(None),
                calls: Mutex::new(HashSet::new()),
            }),
        }
    }

    /// Run `cb` (as a task) at each pass end.
    pub fn on_end(&self, cb: EndCallback) {
        self.inner.on_end.lock().expect("on_end").push(cb);
    }

    /// Passes started (`thinking`, or a pass phase entered from outside one).
    #[must_use]
    pub fn starts(&self) -> u64 {
        self.inner.st.lock().expect("passes").starts
    }

    /// Why each failed pass ended (its error, else its reason), oldest first.
    #[must_use]
    pub fn failures(&self) -> Vec<String> {
        self.inner.st.lock().expect("passes").failures.clone()
    }

    /// Passes ended (`done`/`failed`, each end once).
    #[must_use]
    pub fn ends(&self) -> u64 {
        self.inner.st.lock().expect("passes").ends
    }

    /// A receiver woken on every pass phase this follower takes: a wait on it moves
    /// on the moment a pass starts or ends.
    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.inner.changed.subscribe()
    }

    /// The last pass phase seen.
    #[must_use]
    pub fn phase(&self) -> Option<String> {
        self.inner.st.lock().expect("passes").phase.clone()
    }

    /// Take one event the watcher read.
    pub fn note(&self, ev: &Value) {
        let phase = if ev["type"] == "status" {
            ev["phase"].as_str()
        } else {
            None
        };
        let Some(phase) = phase else { return };
        let on = PASS_ON.contains(&phase);
        if !on && !PASS_OFF.contains(&phase) {
            return;
        }
        let mut ended = false;
        {
            let mut st = self.inner.st.lock().expect("passes");
            let was_on = st.phase.as_deref().is_some_and(|p| PASS_ON.contains(&p));
            let was_off = st.phase.as_deref().is_none_or(|p| !PASS_OFF.contains(&p));
            if phase == "thinking" || (on && !was_on) {
                st.starts += 1;
            }
            if !on && was_off {
                st.ends += 1;
                ended = true;
            }
            let reason = &ev["detail"]["reason"];
            if phase == "failed" || (phase == "done" && !(reason.is_null() || reason == "ok")) {
                let why = ev["detail"]["error"]
                    .as_str()
                    .or(reason.as_str())
                    .map_or_else(|| ev["detail"].to_string(), str::to_string);
                st.failures.push(why);
            }
            st.phase = Some(phase.to_string());
            st.at = Some(Instant::now());
        }
        if ended {
            let cbs: Vec<EndCallback> = self.inner.on_end.lock().expect("on_end").clone();
            for cb in cbs {
                tokio::spawn(cb());
            }
        }
        self.inner.changed.send_modify(|v| *v += 1);
    }

    /// What the watcher holds, for a log line: the phase, its age, the starts and ends.
    #[must_use]
    pub fn describe(&self) -> String {
        let st = self.inner.st.lock().expect("passes");
        format!(
            "phase={:?} age={:.0}s starts={} ends={}",
            st.phase,
            st.at.map_or(-1.0, |t| t.elapsed().as_secs_f64()),
            st.starts,
            st.ends
        )
    }

    /// Is a pass in flight now (its start seen, its end not yet)?
    #[must_use]
    pub fn live(&self) -> bool {
        let st = self.inner.st.lock().expect("passes");
        st.phase.as_deref().is_some_and(|p| PASS_ON.contains(&p))
            && st
                .at
                .is_some_and(|t| t.elapsed().as_secs_f64() < SEND_CEILING)
    }

    /// Wait for the next change, at most `seconds`; `true` when one came.
    async fn changed_within(rx: &mut watch::Receiver<u64>, seconds: f64) -> bool {
        tokio::time::timeout(Duration::from_secs_f64(seconds.max(0.0)), rx.changed())
            .await
            .is_ok_and(|r| r.is_ok())
    }

    /// Wait until `n` passes have ENDED, on the pass events themselves (no poll); at
    /// most `bound`, the guard. Whether they did.
    pub async fn ended(&self, n: u64, bound: Duration) -> bool {
        let mut rx = self.inner.changed.subscribe();
        let wait = async {
            loop {
                // MARK SEEN BEFORE READING: an end landing between the read and the wait
                // then wakes the wait instead of being cleared away
                rx.borrow_and_update();
                if self.ends() >= n {
                    return;
                }
                if rx.changed().await.is_err() {
                    // the follower is gone: no end can come any more
                    std::future::pending::<()>().await;
                }
            }
        };
        tokio::time::timeout(bound, wait).await.is_ok()
    }

    /// Wait until a pass ended after the `after`-th end, none is live, and none started
    /// for `grace` seconds (a call's result wakes the next pass as a message). `false`
    /// when `timeout` passes first.
    pub async fn quiet(&self, after: u64, grace: f64, timeout: f64) -> bool {
        let end = Instant::now() + Duration::from_secs_f64(timeout);
        let mut rx = self.inner.changed.subscribe();
        loop {
            // MARK SEEN BEFORE READING THE STATE: a change that lands between the read
            // and the wait then wakes the wait instead of being cleared away.
            rx.borrow_and_update();
            let left = end.saturating_duration_since(Instant::now()).as_secs_f64();
            if left <= 0.0 {
                return false;
            }
            if self.ends() > after && !self.live() {
                if !Self::changed_within(&mut rx, grace.min(left)).await {
                    return true;
                }
                continue;
            }
            Self::changed_within(&mut rx, left).await;
        }
    }

    /// File the ids of the calls `aid` made, read off the kernel's memory store (the
    /// kernel flushes every `call` row there with its `caller`).
    ///
    /// # Errors
    /// A failed store dump.
    pub async fn refresh_calls(&self, k: &HostKernel, aid: &str) -> Result<()> {
        let tables = tokio::time::timeout(POLL_BOUND, crate::ai::memstore::dump(k))
            .await
            .map_err(|_| format!("the store dump took over {}s", POLL_BOUND.as_secs()))??;
        self.file_calls(aid, &tables);
        Ok(())
    }

    /// File the `call` rows of `tables` whose caller is `aid`.
    pub fn file_calls(&self, aid: &str, tables: &Value) {
        let mut calls = self.inner.calls.lock().expect("calls");
        for x in tables["rows"].as_array().into_iter().flatten() {
            let row = &x["row"];
            if row["kind"] == "call" && row["caller"] == aid {
                if let Some(id) = row["id"].as_i64() {
                    calls.insert(id);
                }
            }
        }
    }

    /// [`Passes::owns`], after a refresh from the store.
    ///
    /// # Errors
    /// A failed store dump.
    pub async fn owns_now(&self, k: &HostKernel, aid: &str, rows: &[Value]) -> Result<bool> {
        if rows
            .iter()
            .all(|t| t["verb"].as_str().is_some_and(|v| QUIET_VERBS.contains(&v)))
        {
            return Ok(false);
        }
        self.refresh_calls(k, aid).await?;
        Ok(self.owns(rows))
    }

    /// Does a `ps` row (not `ps` itself) belong to a call the AI made: that call still
    /// open, or a job it started (its `parent`) still running?
    #[must_use]
    pub fn owns(&self, rows: &[Value]) -> bool {
        let calls = self.inner.calls.lock().expect("calls");
        let mine = |t: &Value, key: &str| t[key].as_i64().is_some_and(|i| calls.contains(&i));
        // a job is the one child that counts: its pump is a task named `start`. Other
        // children of a call the AI made (a clock's schedule loop, a relay, a monitor) run
        // for as long as the thing they serve, and are not the AI's work in flight.
        rows.iter()
            .any(|t| is_work(t) && (mine(t, "id") || (t["verb"] == "start" && mine(t, "parent"))))
    }

    /// Stop following.
    pub fn close(&self) {
        self.inner.watch.lock().expect("watch").take();
    }
}

/// `aid`'s passes, followed over the kernel's ws face from now on: the watch is live
/// when this returns, so a pass started by a send made after it is seen.
///
/// # Errors
/// A watch that cannot come live.
pub async fn follow(k: &HostKernel, aid: &str, on_end: Option<EndCallback>) -> Result<Passes> {
    let p = Passes::new();
    if let Some(cb) = on_end {
        p.on_end(cb);
    }
    let feed = p.clone();
    let w = Watch::start_tapped(k.port, aid, move |ev| feed.note(ev)).await?;
    *p.inner.watch.lock().expect("watch") = Some(w);
    Ok(p)
}

/// EVENT-DRIVEN WAKES ON SEVERAL AGENTS' PASSES: one follower per agent ([`follow`]);
/// every pass END of any of them bumps one counter, and [`Ends::next`] moves on it. A
/// pass end is when an agent's rows and calls have landed, so a loop that re-reads on
/// it reads at the moment something changed, never on a timer.
pub struct Ends {
    rx: watch::Receiver<u64>,
    // held here so the channel stays open with no follower: `next` then waits its bound
    // (the guard) instead of returning at once and turning a caller's loop hot
    _tx: Arc<watch::Sender<u64>>,
    followers: Vec<Passes>,
}

impl Ends {
    /// Follow `ids` (each watch is live when this returns). An id whose watch cannot come
    /// live (it is gone) is left out and said: its passes are over, and [`Ends::next`]
    /// then waits its bound (the guard) when no id is followed at all.
    pub async fn follow_all(k: &HostKernel, ids: &[&str]) -> Self {
        let (tx, rx) = watch::channel(0u64);
        let tx = Arc::new(tx);
        let mut followers = Vec::new();
        // a gone id is not watched (its watch would wait out its own ready bound)
        let live: Option<HashSet<String>> = super::wire::agent_ids(k)
            .await
            .ok()
            .map(|v| v.into_iter().collect());
        for aid in ids {
            if live.as_ref().is_some_and(|l| !l.contains(*aid)) {
                println!("  [ends] {aid} is gone: not followed");
                continue;
            }
            let t = tx.clone();
            let cb: EndCallback = Arc::new(move || {
                t.send_modify(|v| *v += 1);
                Box::pin(async {})
            });
            match follow(k, aid, Some(cb)).await {
                Ok(p) => followers.push(p),
                Err(e) => println!("  [ends] {aid} not followed: {e}"),
            }
        }
        if followers.is_empty() {
            println!("  [ends] no agent followed: every wait runs to its bound");
        }
        Self {
            rx,
            _tx: tx,
            followers,
        }
    }

    /// The next pass end of any followed agent since the last call (one that landed
    /// meanwhile returns at once), at most `bound` — the guard. Whether one came.
    pub async fn next(&mut self, bound: std::time::Duration) -> bool {
        let came = matches!(
            tokio::time::timeout(bound, self.rx.changed()).await,
            Ok(Ok(()))
        );
        self.rx.borrow_and_update();
        came
    }

    /// Is a pass of any followed agent in flight?
    #[must_use]
    pub fn live(&self) -> bool {
        self.followers.iter().any(Passes::live)
    }
}

/// Every connected AI's passes, by id — what [`at_work`] asks.
fn registry() -> &'static Mutex<HashMap<String, Passes>> {
    static R: OnceLock<Mutex<HashMap<String, Passes>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Register `aid`'s passes.
pub fn register(aid: &str, p: &Passes) {
    registry()
        .lock()
        .expect("passes registry")
        .insert(aid.to_string(), p.clone());
}

/// Messages a test has SCHEDULED for an agent and not yet sent, by agent id. A chain
/// with one pending is not over: ending it on quiet would cut a multi-task test after
/// its first task, before the later tasks arrive.
fn later() -> &'static Mutex<HashMap<String, HashSet<String>>> {
    static R: OnceLock<Mutex<HashMap<String, HashSet<String>>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(HashMap::new()))
}

/// A message for `aid` is scheduled (`key` names it).
pub fn later_add(aid: &str, key: &str) {
    later()
        .lock()
        .expect("later")
        .entry(aid.to_string())
        .or_default()
        .insert(key.to_string());
}

/// The scheduled message `key` for `aid` was sent (or dropped).
pub fn later_done(aid: &str, key: &str) {
    if let Some(s) = later().lock().expect("later").get_mut(aid) {
        s.remove(key);
    }
}

/// Does `aid` still have a scheduled message?
#[must_use]
pub fn later_pending(aid: &str) -> bool {
    later()
        .lock()
        .expect("later")
        .get(aid)
        .is_some_and(|s| !s.is_empty())
}

/// The kernel's task table (`ps`, a kernel verb), its rows.
///
/// # Errors
/// A transport failure.
pub async fn ps_rows(k: &HostKernel) -> Result<Vec<Value>> {
    // BOUNDED: `ps` is a status check, not the work
    let r = k
        .send_timeout("kernel", json!({"type": "ps"}), POLL_BOUND)
        .await?;
    Ok(r["tasks"].as_array().cloned().unwrap_or_default())
}

/// Is the task of agent `agent` the AI `aid`'s own work: its own, or its PROVIDER's (`<aid>_prov`:
/// the model call a boot recall or a pass makes runs as a task of the provider, so a model call
/// that takes a minute — a 47k-token prefill, the context rebuild — is the AI at work, not a
/// peer's).
#[must_use]
pub fn owns(agent: &Value, aid: &str) -> bool {
    agent
        .as_str()
        .is_some_and(|a| a == aid || a.strip_suffix("_prov") == Some(aid))
}

/// The AI's in-flight rows, read from the ROOT — `ps` is a kernel verb.
///
/// # Errors
/// A transport failure.
pub async fn live_tasks(k: &HostKernel, aid: &str) -> Result<Vec<Value>> {
    Ok(ps_rows(k)
        .await?
        .into_iter()
        .filter(|t| owns(&t["agent"], aid) && is_work(t))
        .collect())
}

/// Has `aid` work in flight NOW: a pass (off its own events) or a task of its own in
/// `ps`.
///
/// # Errors
/// A transport failure.
pub async fn at_work(k: &HostKernel, aid: &str) -> Result<bool> {
    let p = registry()
        .lock()
        .expect("passes registry")
        .get(aid)
        .cloned();
    if p.as_ref().is_some_and(Passes::live) {
        return Ok(true);
    }
    let rows = ps_rows(k).await?;
    if rows.iter().any(|t| owns(&t["agent"], aid) && is_work(t)) {
        return Ok(true);
    }
    match p {
        Some(p) => Ok(p.owns_now(k, aid, &rows).await.unwrap_or_else(|e| {
            println!("  ** store dump failed (nothing seen): {e} **");
            false
        })),
        None => Ok(false),
    }
}

/// `(agent, verb)` of the work in flight anywhere — every `ps` row but kernel service
/// work and the driver's own calls.
///
/// # Errors
/// A transport failure.
pub async fn busy(k: &HostKernel) -> Result<Vec<(String, String)>> {
    Ok(ps_rows(k)
        .await?
        .into_iter()
        .filter(|t| !t["verb"].as_str().is_some_and(|v| QUIET_VERBS.contains(&v)))
        .map(|t| {
            (
                t["agent"].as_str().unwrap_or("").to_string(),
                t["verb"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect())
}

/// `true` from [`QuietWatch::quiet`] once nothing has been in flight for `idle_end`
/// seconds, measured across calls — call it from a polling loop.
pub struct QuietWatch {
    idle_end: f64,
    since: Option<Instant>,
}

impl QuietWatch {
    /// A watch that ends after [`IDLE_END`] seconds of quiet.
    #[must_use]
    pub fn new() -> Self {
        Self::with(IDLE_END)
    }

    /// A watch that ends after `idle_end` seconds of quiet.
    #[must_use]
    pub fn with(idle_end: f64) -> Self {
        Self {
            idle_end,
            since: None,
        }
    }

    /// Is the kernel quiet for good?
    ///
    /// # Errors
    /// A transport failure.
    pub async fn quiet(&mut self, k: &HostKernel) -> Result<bool> {
        let now = Instant::now();
        if !busy(k).await?.is_empty() {
            self.since = None;
            return Ok(false);
        }
        let since = *self.since.get_or_insert(now);
        Ok(now.duration_since(since).as_secs_f64() >= self.idle_end)
    }
}

impl Default for QuietWatch {
    fn default() -> Self {
        Self::new()
    }
}

/// The answer holds no call that acts: text alone, or text with `done`, `keep` or `line_summary`
/// calls. Such an answer ends the agent's work until a message wakes it.
pub(crate) fn no_call(answer: &str) -> bool {
    super::toolparse::extract_tool_calls(answer)
        .iter()
        .all(|c| matches!(c.name.as_str(), "done" | "keep" | "line_summary"))
}

/// Has the chain ENDED? The one check every drive loop shares.
///
/// A chain is over when no pass has landed for 30 s and nothing of the AI's is in
/// flight — or, once its last pass answered with no call, after [`DONE_QUIET`] seconds and
/// nothing in flight ANYWHERE (no sub-AI pass, job or tick of a peer), so a test whose
/// peers still report back keeps the 30 s rule. A chain whose last pass wrote no call
/// stays open while any peer has work in flight (#795: no call is "nothing more from me
/// now", a peer's report wakes it; the no-progress stop still bounds it).
///
/// `check` is called only while no new pass has landed; it reads `ps` at most every
/// [`PS_EVERY`] seconds.
pub struct ChainEnd {
    aid: String,
    /// The AI's passes off its own events: a pass in flight holds no task of the AI's
    /// in `ps` (#795), so without it a long generation reads as an end.
    passes: Option<Passes>,
    ps_at: Option<Instant>,
    /// When something last held the chain. What held it ends with a message that wakes the
    /// AI (a job's exit, a peer's report): the pass it wakes is not there at that very moment.
    held_at: Option<Instant>,
}

/// What `ps` says of a chain at the end check.
#[derive(Debug, PartialEq, Eq)]
enum Hold {
    /// The AI has work in flight: its own task, or a call it made still unsettled
    /// (`owned`), whatever the idle time.
    Busy,
    /// A peer works and the chain is not yet old enough, or its last answer held no call.
    Peers,
    /// Nothing holds the chain.
    Over,
}

fn hold(rows: &[Value], aid: &str, owned: bool, idle: f64, waiting: bool) -> Hold {
    if owned || rows.iter().any(|t| owns(&t["agent"], aid) && is_work(t)) {
        return Hold::Busy;
    }
    let peers = rows.iter().any(|t| {
        !owns(&t["agent"], aid) && !t["verb"].as_str().is_some_and(|v| QUIET_VERBS.contains(&v))
    });
    if (idle < 30.0 || waiting) && peers {
        Hold::Peers
    } else {
        Hold::Over
    }
}

impl ChainEnd {
    /// A check of `aid`'s chain.
    #[must_use]
    pub fn new(aid: &str, passes: Option<Passes>) -> Self {
        Self {
            aid: aid.to_string(),
            passes,
            ps_at: None,
            held_at: None,
        }
    }

    /// `(cap, busy)`: `cap` is the CHAIN ENDED reason (empty while it has not ended),
    /// `busy` says the AI itself has work in flight.
    ///
    /// # Errors
    /// A transport failure.
    pub async fn check(
        &mut self,
        k: &HostKernel,
        transcript: &[String],
        idle: f64,
    ) -> Result<(String, bool)> {
        let mut said_done = transcript.last().is_some_and(|t| no_call(t));
        // DONE FOR NOW: the AI is woken by what is in flight — an inquiry's later
        // answer, a peer's report. While a peer works, its chain is not over.
        let waiting = said_done;
        if later_pending(&self.aid) {
            said_done = false; // the test still has a message to send this agent
        }
        if !(idle >= 30.0 || (said_done && idle >= DONE_QUIET)) {
            return Ok((String::new(), false));
        }
        if self.passes.as_ref().is_some_and(Passes::live) {
            return Ok((String::new(), true));
        }
        let now = Instant::now();
        if self
            .ps_at
            .is_some_and(|t| now.duration_since(t).as_secs_f64() < PS_EVERY)
        {
            return Ok((String::new(), false));
        }
        self.ps_at = Some(now);
        // a failed poll is no new information: the chain is neither ended nor busy
        let rows = match ps_rows(k).await {
            Ok(r) => r,
            Err(e) => {
                println!("  ** ps poll failed (nothing seen): {e} **");
                return Ok((String::new(), false));
            }
        };
        let owned = match &self.passes {
            Some(p) => p.owns_now(k, &self.aid, &rows).await.unwrap_or_else(|e| {
                println!("  ** store dump failed (nothing seen): {e} **");
                false
            }),
            None => false,
        };
        match hold(&rows, &self.aid, owned, idle, waiting) {
            Hold::Busy => {
                self.held_at = Some(now);
                return Ok((String::new(), true));
            }
            Hold::Peers => {
                self.held_at = Some(now);
                return Ok((String::new(), false)); // no call, and a peer is still working
            }
            // over once nothing held it at the check before this one either
            Hold::Over if self.held_at.take().is_some() => return Ok((String::new(), false)),
            Hold::Over => {}
        }
        // DUMP THE TABLE. "no pass and nothing in flight" is a conclusion; the rows are
        // the evidence: a chain that ended and a detector that fired too early look
        // identical from the transcript.
        let table: Vec<String> = rows
            .iter()
            .map(|t| format!("({}, {})", quote_str(&t["agent"]), quote_str(&t["verb"])))
            .collect();
        Ok((
            format!(
                "CHAIN ENDED — no pass and nothing in flight after {idle:.0}s{} · ps=[{}]",
                if idle < 30.0 {
                    " (the last answer held no call)"
                } else {
                    ""
                },
                table.join(", ")
            ),
            false,
        ))
    }
}

/// A status carrying `detail.error` that is not a `retrying` one — THE one rule every
/// watcher trips on. `retrying` (a malformed call re-asked, or a dropped link retried)
/// carries the error it retries; the call is still live, and tripping on it cancels
/// the re-ask in flight. A call that then runs out of attempts ends `failed` or `done`
/// with a reason, which a watcher catches as the end.
#[must_use]
pub fn errored_status(ev: &Value) -> bool {
    ev["type"] == "status" && truthy(&ev["detail"]["error"]) && ev["phase"] != "retrying"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_providers_model_call_is_its_ais_own_work() {
        assert!(owns(&json!("ai_fold"), "ai_fold"));
        // the model call of a boot recall or a pass runs as a task of the provider
        assert!(owns(&json!("ai_fold_prov"), "ai_fold"));
        assert!(!owns(&json!("ai_recency_prov"), "ai_fold"));
        assert!(!owns(&json!("notes"), "ai_fold") && !owns(&json!(null), "ai_fold"));
    }

    #[test]
    fn done_ends_the_work_and_a_call_that_acts_does_not() {
        use crate::ai::toolparse::{done_text, send_text};
        let send = send_text("files", &json!({"type": "read", "path": "a.md"}));
        assert!(no_call("All fixed."));
        assert!(no_call(&format!("All fixed.\n{}", done_text())));
        assert!(!no_call(&format!("{send}\n{}", done_text())));
    }

    fn status(phase: &str) -> Value {
        json!({"type": "status", "phase": phase})
    }

    fn row(id: i64, agent: &str, verb: &str) -> Value {
        json!({"id": id, "agent": agent, "verb": verb})
    }

    /// A pass that fails, or ends done with a reason other than ok, is kept with why, so a
    /// runner can print it; a clean end is not.
    #[test]
    fn a_failed_pass_keeps_its_error() {
        let p = Passes::new();
        p.note(&status("thinking"));
        p.note(&json!({"type": "status", "phase": "failed", "detail": {"error": "context_window: GET x/models answered HTTP 404"}}));
        p.note(&status("thinking"));
        p.note(&json!({"type": "status", "phase": "done", "detail": {"reason": "gave_up"}}));
        p.note(&status("thinking"));
        p.note(&json!({"type": "status", "phase": "done", "detail": {"reason": "ok"}}));
        assert_eq!(
            p.failures(),
            ["context_window: GET x/models answered HTTP 404", "gave_up"]
        );
    }

    #[test]
    fn a_job_the_ai_started_holds_the_chain_while_it_runs() {
        let p = Passes::new();
        p.file_calls("ai", &json!({"rows": [{"owner": "g|job_runner", "row": {"id": 7, "kind": "call", "caller": "ai", "verb": "start"}}]}));
        // the `start` settled at once; its job's pump runs on, a task whose parent is the start
        let rows = vec![json!({"id": 8, "agent": "job_runner", "verb": "start", "parent": 7})];
        let owned = p.owns(&rows);
        assert!(owned);
        assert_eq!(hold(&rows, "ai", owned, 40.0, false), Hold::Busy);
        // the job ended: nothing holds the chain
        assert!(!p.owns(&[]));
        // a long-lived child of a call the AI made (a clock's loop) is not a job
        let clock = vec![json!({"id": 9, "agent": "clock", "verb": "schedule_loop", "parent": 7})];
        assert!(!p.owns(&clock));
    }

    #[test]
    fn a_peer_task_the_ai_started_holds_the_chain_at_any_idle() {
        let p = Passes::new();
        p.file_calls("ai", &json!({"rows": [{"owner": "g|job_runner", "row": {"id": 7, "kind": "call", "caller": "ai", "verb": "start"}}]}));
        let rows = vec![row(7, "job_runner", "start"), row(9, "job_runner", "relay")];
        let owned = p.owns(&rows);
        assert!(owned);
        assert_eq!(hold(&rows, "ai", owned, 40.0, false), Hold::Busy);
        assert_eq!(hold(&rows, "ai", owned, 40.0, true), Hold::Busy);
    }

    #[test]
    fn a_reflect_poll_on_the_ai_is_not_work_in_flight() {
        // a probe or the driver polls the AI with `reflect`: its own row must not hold the chain
        let rows = vec![row(11, "ai", "reflect")];
        assert_eq!(hold(&rows, "ai", false, 40.0, false), Hold::Over);
        assert!(!is_work(&rows[0]));
        assert!(is_work(&row(12, "ai", "send")));
    }

    #[test]
    fn an_unrelated_peer_does_not_hold_an_idle_chain() {
        let p = Passes::new();
        p.file_calls("ai", &json!({"rows": [{"owner": "g|job_runner", "row": {"id": 7, "kind": "call", "caller": "other", "verb": "start"}}]}));
        let rows = vec![row(7, "job_runner", "start")];
        let owned = p.owns(&rows);
        assert!(!owned);
        assert_eq!(hold(&rows, "ai", owned, 40.0, false), Hold::Over);
        assert_eq!(hold(&rows, "ai", owned, 10.0, false), Hold::Peers);
        assert_eq!(hold(&rows, "ai", owned, 40.0, true), Hold::Peers);
    }

    #[tokio::test]
    async fn a_pass_starts_on_thinking_and_ends_once() {
        let p = Passes::new();
        p.note(&json!({"type": "token"}));
        p.note(&status("queued"));
        assert_eq!((p.starts(), p.ends(), p.live()), (0, 0, false));
        p.note(&status("thinking"));
        p.note(&status("streaming"));
        assert_eq!((p.starts(), p.ends(), p.live()), (1, 0, true));
        p.note(&status("done"));
        p.note(&status("done"));
        assert_eq!((p.starts(), p.ends(), p.live()), (1, 1, false));
        // a failed pass is an end too, and a streaming phase after one starts the next
        p.note(&status("streaming"));
        p.note(&status("failed"));
        assert_eq!((p.starts(), p.ends()), (2, 2));
    }

    // The feeder's sleeps ARE the subject: `quiet` measures a grace with no event.
    #[tokio::test]
    async fn quiet_waits_for_an_end_then_a_grace_with_no_new_start() {
        let p = Passes::new();
        let feeder = p.clone();
        let t0 = Instant::now();
        tokio::spawn(async move {
            // NOT A WAIT: the feeder PLAYS a pass's phases in time (the subject: `quiet` measures a grace with no event)
            tokio::time::sleep(Duration::from_millis(100)).await;
            feeder.note(&status("thinking"));
            tokio::time::sleep(Duration::from_millis(300)).await;
            feeder.note(&status("done"));
            // the next pass starts inside the grace: the chain is not quiet yet
            tokio::time::sleep(Duration::from_millis(100)).await;
            feeder.note(&status("thinking"));
            tokio::time::sleep(Duration::from_millis(200)).await;
            feeder.note(&status("done"));
        });
        assert!(p.quiet(0, 0.5, 30.0).await);
        // the last end came at 0.7 s, then 0.5 s of grace with no start
        let took = t0.elapsed().as_secs_f64();
        assert!((1.15..3.0).contains(&took), "{took}");
        assert_eq!((p.starts(), p.ends()), (2, 2));
        // nothing ever ends within the bound
        let idle = Passes::new();
        assert!(!idle.quiet(0, 0.1, 0.3).await);
        // an end that already happened is not "after" itself
        assert!(!p.quiet(2, 0.1, 0.3).await);
    }

    #[tokio::test]
    async fn ended_moves_on_the_nth_end_event_and_not_before() {
        let p = Passes::new();
        // two ends already landed: a wait for them returns at once, even with no time left
        p.note(&status("thinking"));
        p.note(&status("done"));
        p.note(&status("thinking"));
        p.note(&status("done"));
        assert!(p.ended(2, Duration::ZERO).await);
        // a third has not: with no time left the guard answers no
        assert!(!p.ended(3, Duration::ZERO).await);
        // a start is not an end
        p.note(&status("thinking"));
        assert!(!p.ended(3, Duration::ZERO).await);
        // the third end, played by another task, wakes a wait parked on it
        let waiter = tokio::spawn({
            let p = p.clone();
            async move { p.ended(3, Duration::from_secs(30)).await }
        });
        let feeder = p.clone();
        tokio::spawn(async move { feeder.note(&status("done")) });
        assert!(waiter.await.expect("waiter"));
        assert_eq!(p.ends(), 3);
    }

    #[tokio::test]
    async fn the_end_callbacks_run_once_per_end() {
        let p = Passes::new();
        let n = Arc::new(Mutex::new(0u32));
        let n2 = n.clone();
        p.on_end(Arc::new(move || {
            let n3 = n2.clone();
            Box::pin(async move { *n3.lock().unwrap() += 1 })
        }));
        p.note(&status("thinking"));
        p.note(&status("done"));
        p.note(&status("done"));
        // the callbacks run in spawned tasks: the beat lets them run (a second, wrong run would show)
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(*n.lock().unwrap(), 1);
    }

    #[test]
    fn an_error_is_a_failure_except_a_retry() {
        assert!(errored_status(
            &json!({"type": "status", "phase": "failed", "detail": {"error": "boom"}})
        ));
        assert!(!errored_status(
            &json!({"type": "status", "phase": "retrying", "detail": {"error": "boom"}})
        ));
        assert!(!errored_status(
            &json!({"type": "status", "phase": "done", "detail": {}})
        ));
        assert!(!errored_status(
            &json!({"type": "token", "detail": {"error": "x"}})
        ));
    }

    #[test]
    fn a_scheduled_message_holds_the_chain_open() {
        assert!(!later_pending("unit_ai"));
        later_add("unit_ai", "task 2");
        assert!(later_pending("unit_ai"));
        later_done("unit_ai", "task 2");
        assert!(!later_pending("unit_ai"));
    }
}
