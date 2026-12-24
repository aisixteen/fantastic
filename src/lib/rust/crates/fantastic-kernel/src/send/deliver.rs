//! SETTLE DELIVERY — a call's result is a MESSAGE to its `reply_to`.
//!
//! A call's settle is first a row (the root's `settle` row), then a delivery:
//! - to the CONTINUATION its caller registered ([`Kernel::call`]): `then(outcome)`
//!   runs as a message to that caller (its sends are the caller's), and no task
//!   waits for it;
//! - else to the receiver's `reply` verb, when its bundle declares one: the kernel
//!   runs that handler with `{type: reply, re, target, verb, status, result}` (and
//!   the reply body under `result`) as kernel bookkeeping — no call row and no ack
//!   of its own, so a delivery never makes another delivery;
//! - else nowhere: the settle row is the whole record.
//!
//! ROWS ARE APPEND-ONLY: the settle row is never touched after it is written.
//! Once an owed delivery ran, the kernel APPENDS a `delivered` row naming it
//! (`parent`: the execution, `settle`: the settle row's id). A settle owed to a
//! receiver that has no `delivered` row — the process stopped in between — is
//! delivered ONCE at the next `kernel_start`, which then appends its row
//! ([`Kernel::redeliver`]): at least once across a stop, the receiver dedups by
//! `re`. Continuations live in RAM only: a
//! restart loses them, and their settles arrive as plain `reply` messages.
//!
//! A DEFERRED SETTLE: a handler whose answer comes from another agent's later
//! settle calls [`Kernel::defer`] and returns; its own task ends there. The
//! execution stays open (its `ps` row, its deadline, `cancel`) until
//! [`Kernel::settle_deferred`] gives the outcome. One that comes after the
//! execution already ended (its deadline, a cancel) is late and wakes nothing.
//!
//! A CONTINUATION IS A STEP of the execution that made its call, while that one is
//! open ([`Kernel::as_step`]): its calls are that execution's children, and a killed
//! execution's continuations start nothing. A kernel that is stopping takes a
//! continuation's calls: the settle they carry on is work it already took in.

use super::{current_sender, origin_scope, CURRENT_ORIGIN, CURRENT_SENDER};
use crate::agent::AgentId;
use crate::kernel::Kernel;
use crate::outcome::{Item, Outcome, Status};
use crate::rows::Row;
use crate::tasks::{current_task, TaskId, CURRENT_KILLED, CURRENT_TASK};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// A registered continuation: what runs with a call's settle.
pub(crate) type Then = Box<
    dyn FnOnce(Outcome) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> + Send,
>;

/// What a settled execution still owes once its row is written.
pub(crate) struct Owed {
    /// The execution id: the reply's `re`.
    pub(crate) pid: i64,
    /// The agent the call went to.
    pub(crate) target: AgentId,
    /// The call's verb.
    pub(crate) verb: String,
    /// The receiver whose `reply` verb takes the settle (`None`: a continuation
    /// takes it, or nobody does).
    pub(crate) recipient: Option<AgentId>,
    /// The settle row a `delivered` row is appended for once the delivery ran
    /// (`None`: nothing is owed, or no row).
    pub(crate) settle_row: Option<i64>,
}

/// A handler's promise to settle later — [`Kernel::defer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Deferred {
    pid: TaskId,
}

impl Deferred {
    /// The execution that settles later: hand it to [`Kernel::settle_deferred`].
    #[must_use]
    pub fn pid(&self) -> TaskId {
        self.pid
    }
}

/// WHO ASKED for the verb a dispatch runs: its `current_origin()` (the operator when
/// that is `None`), captured in that dispatch so a later step of the verb can act for
/// its asker ([`Kernel::call_for`]). Only the kernel's origin scope makes one: a verb can
/// act for its own asker, never name another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asker(Option<AgentId>);

impl Asker {
    /// The asker of the dispatch running here; `None` where no origin scope is set at
    /// all (a bare `tokio::spawn`).
    #[must_use]
    pub fn current() -> Option<Self> {
        origin_scope().map(Self)
    }

    /// The asking agent; `None` for the operator.
    #[must_use]
    pub fn id(&self) -> Option<&AgentId> {
        self.0.as_ref()
    }
}

struct Slot {
    tx: Option<tokio::sync::oneshot::Sender<Outcome>>,
    rx: Option<tokio::sync::oneshot::Receiver<Outcome>>,
}

/// The executions whose handlers deferred their settle, by execution id.
#[derive(Default)]
pub(crate) struct DeferTable {
    inner: Mutex<HashMap<i64, Slot>>,
}

impl DeferTable {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<i64, Slot>> {
        self.inner.lock().expect("defer table poisoned")
    }

    /// The deferred settle of `pid` to wait for, once its handler returned:
    /// `None` when the handler did not defer.
    pub(crate) fn waiting(&self, pid: TaskId) -> Option<tokio::sync::oneshot::Receiver<Outcome>> {
        self.lock().get_mut(&pid.0).and_then(|s| s.rx.take())
    }

    /// Does `pid` still wait for the settle its handler deferred?
    fn open(&self, pid: TaskId) -> bool {
        self.lock().get(&pid.0).is_some_and(|s| s.tx.is_some())
    }

    /// The execution ended: a settle for it from now on is late.
    pub(crate) fn forget(&self, pid: TaskId) {
        self.lock().remove(&pid.0);
    }
}

impl Kernel {
    /// THE ASYNC CALL: launch `item` and return its ACK at once — `{pid, status:
    /// accepted}` once the pid is minted and the call row written, or the launch's
    /// refusal (a gate denial, a bad item, an unknown target), for which `then`
    /// never runs. The handler runs as its own task; when the call settles,
    /// `then(outcome)` runs as a message to the caller, in place of its `reply`
    /// verb. No task waits for it and no lock is held.
    ///
    /// A named item that joins an execution in flight acks that execution's pid,
    /// and `then` gets its settle; one naming an execution already settled acks
    /// its pid and `then` gets the recorded outcome. Deadlines and retries are the
    /// item's, as for any call. The continuation lives in RAM: a restart loses it.
    pub async fn call<F, Fut>(self: &Arc<Self>, item: Item, then: F) -> Outcome
    where
        F: FnOnce(Outcome) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let then: Then = Box::new(move |o| Box::pin(then(o)));
        self.launch_all(vec![(item, Some(then))]).await.remove(0)
    }

    /// THE ASKER'S CALL: [`Self::call`] sent for `asker` — with sender and origin both
    /// the agent that asked for the verb whose dispatch captured it ([`Asker::current`])
    /// — so a later step of that verb still acts for its asker, checked as it (a verb
    /// that acts for an asker: `fork`, the canvas `create`). The continuation runs as the agent that makes this
    /// call, as for [`Self::call`].
    pub async fn call_for<F, Fut>(self: &Arc<Self>, asker: &Asker, item: Item, then: F) -> Outcome
    where
        F: FnOnce(Outcome) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let me = current_sender();
        let then = move |out| CURRENT_SENDER.scope(me, then(out));
        let a = asker.0.clone();
        CURRENT_ORIGIN
            .scope(a.clone(), CURRENT_SENDER.scope(a, self.call(item, then)))
            .await
    }

    /// [`Self::call`], with `then` run EXACTLY ONCE: with the settle when the call was
    /// accepted, or at once with the launch's refusal (a gate denial, a bad item, an
    /// unknown target). Nothing waits for the settle; the step that calls this ends
    /// when it returns.
    pub async fn call_then<F, Fut>(self: &Arc<Self>, item: Item, then: F)
    where
        F: FnOnce(Outcome) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let (slot, held) = once(then);
        let ack = self.call(item, move |out| run_once(held, out)).await;
        if ack.status != Status::Accepted {
            run_once(slot, ack).await;
        }
    }

    /// [`Self::call_for`], with `then` run exactly once, as [`Self::call_then`] runs it.
    pub async fn call_for_then<F, Fut>(self: &Arc<Self>, asker: &Asker, item: Item, then: F)
    where
        F: FnOnce(Outcome) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let (slot, held) = once(then);
        let ack = self
            .call_for(asker, item, move |out| run_once(held, out))
            .await;
        if ack.status != Status::Accepted {
            run_once(slot, ack).await;
        }
    }

    /// DEFER this dispatch's settle: called by a handler whose answer comes from
    /// another agent's later settle. The handler returns as soon as it has made
    /// that call (its reply is then not the settle); the execution stays open
    /// until [`Self::settle_deferred`] gives the outcome, or its deadline or a
    /// `cancel` ends it. Refused outside a dispatch.
    ///
    /// # Errors
    /// No dispatch is running here (a bookkeeping run included), or this one already
    /// deferred.
    pub fn defer(&self) -> Result<Deferred, Value> {
        if super::IN_BOOKKEEPING.try_with(|b| *b).unwrap_or(false) {
            return Err(crate::refusal::refusal(
                crate::refusal::BAD_ARG,
                crate::refusal::text("defer.bookkeeping", &[]),
            ));
        }
        let Some(pid) = current_task() else {
            return Err(crate::refusal::refusal(
                crate::refusal::BAD_ARG,
                crate::refusal::text("defer.not_running", &[]),
            ));
        };
        let mut slots = self.defers.lock();
        if slots.contains_key(&pid.0) {
            return Err(crate::refusal::refusal(
                crate::refusal::BAD_ARG,
                crate::refusal::text("defer.twice", &[("pid", &pid.to_string())]),
            ));
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        slots.insert(
            pid.0,
            Slot {
                tx: Some(tx),
                rx: Some(rx),
            },
        );
        Ok(Deferred { pid })
    }

    /// SETTLE A DEFERRED EXECUTION with `outcome` (its status and result as given;
    /// the pid is the execution's). `false` when nothing waits for it any more —
    /// it never deferred, it already settled, or its deadline or a cancel ended it:
    /// a late settle wakes nothing.
    pub fn settle_deferred(&self, pid: TaskId, outcome: Outcome) -> bool {
        let tx = self.defers.lock().get_mut(&pid.0).and_then(|s| s.tx.take());
        tx.is_some_and(|tx| tx.send(outcome).is_ok())
    }

    /// Does `id`'s bundle declare the `reply` verb — is it a receiver of settles?
    pub(crate) fn declares_reply(&self, id: &AgentId) -> bool {
        let Some(agent) = self.agents.get(id).map(|e| Arc::clone(&e)) else {
            return false;
        };
        self.local_bundle(&agent).is_some_and(|b| {
            b.verbs().iter().any(|v| v.name == "reply")
                || b.dynamic_verbs(&agent, self)
                    .iter()
                    .any(|v| v.name == "reply")
        })
    }

    /// `then`, run as a STEP of the dispatch that registers it here: in its task while
    /// its execution is open (deferred, not settled), with its killed flag, so a cancel or
    /// a deadline reaches every call of a chain and not only the first. An execution that
    /// ended leaves the continuation on its own, and a fork's is on its own always. Its
    /// calls pass the drain gate: they finish work the kernel already took in.
    pub(crate) fn as_step(self: &Arc<Self>, then: Then) -> Then {
        let step = current_task()
            .filter(|t| self.tasks.is_dispatch(t))
            .zip(CURRENT_KILLED.try_with(Arc::clone).ok());
        let kernel = Arc::clone(self);
        Box::new(move |out| {
            Box::pin(super::with_shutdown(async move {
                match step {
                    Some((pid, killed))
                        if killed.load(std::sync::atomic::Ordering::SeqCst)
                            || kernel.defers.open(pid) =>
                    {
                        let run = async move { then(out).await };
                        CURRENT_TASK
                            .scope(pid, CURRENT_KILLED.scope(killed, run))
                            .await;
                    }
                    _ => then(out).await,
                }
            }))
        })
    }

    /// DELIVER a settle: to the continuation, else to the receiver's `reply`
    /// verb; then append the `delivered` row. `caller`: who registered the
    /// continuation (its sends are that agent's).
    pub(crate) async fn finish(
        self: &Arc<Self>,
        owed: Option<Owed>,
        out: Arc<Outcome>,
        then: Option<Then>,
        caller: Option<AgentId>,
    ) {
        // the settle is the ledger's too: taken whole only when nothing else holds it
        if let Some(then) = then {
            run_then(then, Arc::unwrap_or_clone(out), caller).await;
        } else if let Some(o) = &owed {
            if let Some(r) = &o.recipient {
                self.deliver_reply(
                    r,
                    Some(o.pid),
                    &o.target,
                    &o.verb,
                    Arc::unwrap_or_clone(out),
                )
                .await;
            }
        }
        if let Some(o) = owed {
            if let Some(row) = o.settle_row {
                self.append_delivered(o.pid, row);
            }
        }
    }

    /// Run `recipient`'s `reply` handler with one settle, as kernel bookkeeping.
    async fn deliver_reply(
        self: &Arc<Self>,
        recipient: &AgentId,
        pid: Option<i64>,
        target: &AgentId,
        verb: &str,
        out: Outcome,
    ) {
        let Some(agent) = self.agents.get(recipient).map(|e| Arc::clone(&e)) else {
            return;
        };
        // BUILT BY HAND, the result MOVED in (see `traffic_event` on why no
        // `json!` carries a caller's value); the reply body is the same buffer
        let Outcome {
            status,
            result,
            body,
            ..
        } = out;
        let mut payload = serde_json::Map::new();
        payload.insert("type".to_string(), Value::from("reply"));
        payload.insert("re".to_string(), Value::from(pid));
        payload.insert("target".to_string(), Value::from(target.as_str()));
        payload.insert("verb".to_string(), Value::from(verb));
        payload.insert("status".to_string(), Value::from(status.as_str()));
        payload.insert("result".to_string(), result);
        let payload = Value::Object(payload);
        let body = body.map(|b| crate::outcome::Blob::new(b.nested_in("result"), b.bytes));
        let r = self.bookkeeping(&agent, payload, body).await;
        if r.status != Status::Completed {
            crate::elog!(
                "  [kernel] the settle of {} was not taken by {}: {} {}",
                pid.map_or_else(|| "-".to_string(), |p| p.to_string()),
                recipient,
                r.status.as_str(),
                r.result
            );
        }
    }

    /// DELIVER one settle that owes no `delivered` row — a joiner's, a recorded
    /// outcome's, the unnamed `kernel` reflect's: to `then` when given, else to
    /// `recipient`'s `reply` verb when its bundle declares one, else nowhere.
    #[allow(clippy::too_many_arguments)] // one settle, as `deliver_reply` takes it
    pub(crate) async fn deliver_to(
        self: &Arc<Self>,
        then: Option<Then>,
        recipient: Option<AgentId>,
        pid: Option<i64>,
        target: &AgentId,
        verb: &str,
        out: Outcome,
        caller: Option<AgentId>,
    ) {
        if let Some(then) = then {
            run_then(then, out, caller).await;
        } else if let Some(r) = recipient.filter(|r| self.declares_reply(r)) {
            self.deliver_reply(&r, pid, target, verb, out).await;
        }
    }

    /// JOIN an execution in flight: its settle is delivered to this joiner too
    /// (`then`, else the joiner's `reply_to`), once the execution settles. Nothing
    /// waits for it. The joiner's own `timeout` bounds only ITS delivery: past it
    /// the joiner gets `timed_out` and the execution KEEPS RUNNING, because a
    /// joiner does not own it and killing another caller's work would be a
    /// surprise.
    pub(super) fn join(
        self: &Arc<Self>,
        j: super::Joiner,
        then: Option<Then>,
        caller: Option<AgentId>,
    ) {
        let super::Joiner {
            timeout,
            execution_id,
            target,
            verb,
            recipient,
        } = j;
        let kernel = Arc::clone(self);
        let inherited = crate::tasks::Inherited::capture();
        let deliver: crate::ledger::Joined = Box::new(move |out: Outcome| {
            let Ok(rt) = tokio::runtime::Handle::try_current() else {
                return;
            };
            rt.spawn(inherited.scope(async move {
                kernel
                    .deliver_to(
                        then,
                        recipient,
                        Some(execution_id),
                        &target,
                        &verb,
                        out,
                        caller,
                    )
                    .await;
            }));
        });
        match self.ledger.join(execution_id, deliver) {
            Ok(token) => {
                let Some(d) = timeout else { return };
                let kernel = Arc::clone(self);
                tokio::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs_f64(d.secs)).await;
                    if let Some(deliver) = kernel.ledger.unjoin(execution_id, token) {
                        // The JOINED execution's id (not
                        // this joiner's own dispatch, which never gets one) — bare
                        // digits. The execution itself keeps
                        // running; only this caller's delivery gave up.
                        let mut r = crate::refusal::refusal(
                            crate::refusal::TIMEOUT,
                            crate::refusal::text(
                                "send.join_timeout",
                                &[
                                    ("execution_id", &execution_id.to_string()),
                                    ("secs", &d.shown()),
                                ],
                            ),
                        );
                        crate::refusal::with(&mut r, "task_id", json!(execution_id));
                        deliver(Outcome::new(None, Status::TimedOut, r));
                    }
                });
            }
            // it settled between the launch and now: that outcome is the settle
            Err((deliver, Some(out))) => deliver(*out),
            Err((deliver, None)) => deliver(Outcome::refused(crate::refusal::refusal(
                crate::refusal::TRANSPORT_ERROR,
                crate::refusal::text("send.join_gone", &[]),
            ))),
        }
    }

    /// Append the `delivered` row for settle row `settle` of execution `pid`.
    fn append_delivered(&self, pid: i64, settle: i64) {
        let Some(root) = self.root() else { return };
        let row = crate::rows::ExecRow::Delivered {
            parent: pid,
            settle,
        };
        if let Err(e) = self.rows_put_exec(&root.id, None, row) {
            crate::elog!("  [kernel] the delivery of {pid} could not be recorded: {e}");
        }
    }

    /// RE-DELIVERY AT START: every settle owed to a receiver's `reply` verb that
    /// has no `delivered` row — its process stopped before delivering it, or this
    /// start's `settle_cut` just wrote it — is delivered once, and its `delivered`
    /// row appended. Nothing already written is touched.
    ///
    /// DONE IS BY EXECUTION (#1153): an execution whose outcome was delivered once (a
    /// `delivered` row names it as `parent`) is not delivered again, whichever settle row
    /// it was: a replacement settle the store took for a refused one, or the outcome-unknown
    /// settle a recall wrote for a call that had delivered, is a record, not a second reply.
    ///
    /// The store is read over the window `settle_cut` reads, not whole: the rows a start
    /// reads do not grow with it. A settle inside the window may close a call older than it,
    /// whose `delivered` row may be as old: that call's own rows are read by its id.
    pub(crate) async fn redeliver(self: &Arc<Self>) {
        let held = |kinds: &[&str]| {
            let mut rows = self.rows.all();
            rows.retain(
                |r| matches!(r.get("kind").and_then(Value::as_str), Some(k) if kinds.contains(&k)),
            );
            rows
        };
        // RAM is read first, as the ledger reads it ([`Self::ledger_entries`])
        let owed = held(&["settle", "delivered"]);
        let mut rows: Vec<Row> = Vec::new();
        if self.store_id().is_some() {
            match self.ledger_window(&["settle", "delivered"]).await {
                Ok(r) => rows = r,
                Err(e) => {
                    crate::elog!("  [kernel] the undelivered settles could not be read: {e}");
                    return;
                }
            }
        }
        rows.extend(owed);
        // and what was delivered during the store's read
        rows.extend(held(&["delivered"]));
        let kind = |r: &Row| r.get("kind").and_then(Value::as_str).map(str::to_string);
        let done: std::collections::HashSet<i64> = rows
            .iter()
            .filter(|r| kind(r).as_deref() == Some("delivered"))
            .filter_map(|r| r.get("parent").and_then(Value::as_i64))
            .collect();
        let mut seen = std::collections::HashSet::new();
        // the calls the settles close: who receives each, and its verb
        let mut calls: HashMap<i64, Row> = HashMap::new();
        let mut pending: Vec<Row> = Vec::new();
        for r in rows {
            if kind(&r).as_deref() == Some("call") {
                if let Some(id) = r.get("id").and_then(Value::as_i64) {
                    calls.insert(id, r);
                }
            } else if kind(&r).as_deref() == Some("settle")
                && r.get("parent")
                    .and_then(Value::as_i64)
                    .is_some_and(|exec| !done.contains(&exec) && seen.insert(exec))
            {
                pending.push(r);
            }
        }
        if pending.is_empty() {
            return;
        }
        let parents: Vec<i64> = pending
            .iter()
            .filter_map(|r| r.get("parent").and_then(Value::as_i64))
            .collect();
        for p in &parents {
            if let Some(c) = self.rows.get_one(*p) {
                calls.insert(*p, c);
            }
        }
        let missing: Vec<i64> = parents
            .iter()
            .copied()
            .filter(|p| !calls.contains_key(p))
            .collect();
        if !missing.is_empty() && self.store_id().is_some() {
            let mut q = Map::new();
            q.insert("kinds".to_string(), json!(["call"]));
            q.insert("ids".to_string(), json!(missing));
            if let Ok(found) = self.store_read(q).await {
                for c in found {
                    let Some(id) = c.get("id").and_then(Value::as_i64) else {
                        continue;
                    };
                    let mut q = Map::new();
                    q.insert("kinds".to_string(), json!(["delivered"]));
                    q.insert("match".to_string(), json!({"parent": id}));
                    match self.store_read(q).await {
                        Ok(d) if d.is_empty() => {
                            calls.insert(id, c);
                        }
                        // delivered before the window: done
                        Ok(_) => {}
                        Err(e) => crate::elog!(
                            "  [kernel] whether {id} was delivered could not be read: {e}"
                        ),
                    }
                }
            }
        }
        for row in pending {
            let (Some(sid), Some(pid)) = (
                row.get("id").and_then(Value::as_i64),
                row.get("parent").and_then(Value::as_i64),
            ) else {
                continue;
            };
            let Some(call) = calls.get(&pid) else {
                continue;
            };
            let Some(recipient) = call
                .get("reply_to")
                .and_then(Value::as_str)
                .map(AgentId::from)
                .filter(|r| self.declares_reply(r))
            else {
                continue;
            };
            let target = AgentId::from(
                row.get("settled")
                    .and_then(Value::as_str)
                    .or_else(|| call.get("agent").and_then(Value::as_str))
                    .unwrap_or(""),
            );
            let verb = call
                .get("verb")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let out = recorded_outcome(pid, &row);
            self.deliver_reply(&recipient, Some(pid), &target, &verb, out)
                .await;
            self.append_delivered(pid, sid);
        }
    }
}

/// One continuation, shared by the settle and the launch's refusal: whichever comes
/// first takes it.
type Once<F> = Arc<Mutex<Option<F>>>;

fn once<F>(then: F) -> (Once<F>, Once<F>) {
    let slot = Arc::new(Mutex::new(Some(then)));
    let held = Arc::clone(&slot);
    (slot, held)
}

async fn run_once<F, Fut>(slot: Once<F>, out: Outcome)
where
    F: FnOnce(Outcome) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let taken = slot.lock().expect("continuation poisoned").take();
    if let Some(then) = taken {
        then(out).await;
    }
}

/// A settle as its row records it ([`crate::ledger::stored_outcome`]): a named
/// call's whole result, else what the kernel keeps of it (a dead letter's error,
/// a size).
fn recorded_outcome(pid: i64, row: &Row) -> Outcome {
    let mut kept = row
        .get("outcome")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let status = kept.remove("status");
    let result = kept.remove("result").unwrap_or(Value::Object(kept));
    let status = match status.as_ref().and_then(Value::as_str) {
        Some("completed") => Status::Completed,
        Some("errored") => Status::Errored,
        Some("cancelled") => Status::Cancelled,
        Some("timed_out") => Status::TimedOut,
        Some("accepted") => Status::Accepted,
        _ => Status::Failed,
    };
    let mut out = Outcome::new(Some(TaskId(pid)), status, result);
    out.attempts = row
        .get("attempts")
        .and_then(Value::as_u64)
        .and_then(|a| u32::try_from(a).ok())
        .unwrap_or(1);
    out
}

/// Run a continuation as a message to `caller`: its sends are the caller's, and
/// the kernel (origin none) delivered it. A panic in it is said, never spread.
async fn run_then(then: Then, out: Outcome, caller: Option<AgentId>) {
    use futures_util::FutureExt;
    let run = CURRENT_ORIGIN.scope(None, CURRENT_SENDER.scope(caller, then(out)));
    if let Err(p) = std::panic::AssertUnwindSafe(run).catch_unwind().await {
        crate::elog!(
            "  [kernel] a continuation panicked: {}",
            super::panic_message(&p)
        );
    }
}
