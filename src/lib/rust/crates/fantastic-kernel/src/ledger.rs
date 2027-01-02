//! The EXECUTION LEDGER, process side — one entry per execution still in RAM: in
//! flight, or settled and not yet flushed.
//!
//! A batch item's optional `id` NAMES the execution — ENSURE-semantics, exactly
//! what a supplied `create_agent` id already means, applied to dispatch:
//!
//! - unknown id ⇒ dispatch and record (a name, not a new mechanism)
//! - in flight  ⇒ JOIN — no second run (once-only under concurrency)
//! - settled    ⇒ the recorded outcome returns, the handler never runs
//!
//! A settled execution that was FLUSHED lives on as its `call` + `settle` rows in
//! the kernel's memory store; `send` looks a name up there
//! (`Kernel::recall_executions`) before launching and puts it back here as a DONE
//! entry ([`Ledger::put_settled`]), so dedup survives both the flush and a restart.
//!
//! ONE ID SPACE. The caller's id IS the pid that `ps`/`cancel`/reply tags carry;
//! an UNNAMED execution is ledgered under its minted pid.
//!
//! RETENTION IS A RING in RAM. Past `cap`, the OLDEST SETTLED entries are evicted,
//! unnamed before named. In-flight entries are never evicted. In the store, the
//! same number is the prune window (`Kernel::prune_executions`). `None` = unbounded.
//!
//! THE VIEW IS CALLER-SCOPED. Entries record who originated them (`caller`); the
//! `ledger` verb shows an agent only its own, the operator everything.

use crate::agent::AgentId;
use crate::declared::IdOrName;
use crate::outcome::{Outcome, Status};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};

/// A JOINER's delivery: run once with the joined execution's settle
/// ([`Ledger::settle`] hands every one back to the settler).
pub(crate) type Joined = Box<dyn FnOnce(Outcome) + Send>;

/// A ledger table bigger than this gives its room back once it drained to a
/// quarter ([`Ledger::forget_done`]).
const SHRINK_ABOVE: usize = 1024;

/// Default ring size. Big enough that a normal session never evicts, bounded so
/// a long-lived kernel cannot grow without limit.
pub const DEFAULT_LEDGER_CAP: usize = 1_000_000;

/// The most JSON bytes a NAMED call keeps whole in a ledger row — its payload on
/// the call row, its result on the settle row. Over it the row keeps the digest
/// (`{type, bytes}` / `{status, bytes}`), so the store is bounded by bytes per
/// row as well as by [`DEFAULT_LEDGER_CAP`] rows.
pub const LEDGER_KEEP_WHOLE_BYTES: usize = 262_144;

/// One execution and what it became.
struct Row {
    target: AgentId,
    /// The PAYLOAD of the execution this row NAMES. A joiner is handed this
    /// row's outcome verbatim, so it must be authorized for THIS call's verb — not
    /// for whatever it happened to send. Kept here because the row outlives the
    /// dispatch that opened it. SHARED with the dispatch and its call row.
    payload: Arc<Value>,
    retries: u32,
    attempts: u32,
    /// The caller's NAME for this execution, when it chose one. The row's ID is
    /// the kernel's; a name is a handle the caller may re-send to JOIN. Only a
    /// named row is a dedup contract, and the ring evicts unnamed rows first.
    name: Option<String>,
    /// WHO ORIGINATED it (`None` = the operator) — the `ledger` verb's scope and
    /// the `on_deadletter` event's addressee.
    caller: Option<AgentId>,
    /// `ack_deadletter` retired this dead letter (while it is still in RAM).
    acked: bool,
    /// `None` while in flight. Set ONCE, at the final outcome — a retrying
    /// execution does not settle its intermediate attempts, so a joiner never
    /// sees an answer that was later retried away.
    outcome: Option<Arc<Outcome>>,
    /// The outcome may be SEEN: the store accepted the batch holding its call and
    /// settle rows ([`Ledger::release`]). Until then the execution is SEALED: it
    /// has its outcome, and a re-send or a joiner still joins it in flight.
    released: bool,
    /// THE RECORD IS LOST (#1267): the store refused this execution's row twice, so a
    /// recall could not find it. Its dead letter is the answer from now on, once the
    /// outcome is released, and the row stays on the ring for this process: its name
    /// still resolves, and a resend never runs it again.
    lost: Option<Arc<Outcome>>,
    /// The JOINERS of this execution in flight, by token: each is delivered the
    /// settle once it comes. Nothing waits for it.
    joiners: Vec<(u64, Joined)>,
    /// Its place in [`Inner::order`].
    seq: u64,
}

/// What [`Ledger::open`] decided for one item.
///
/// A join carries the ORIGINAL call's payload — what the joiner is authorized
/// against.
pub enum Opened {
    /// A new execution: dispatch it, then call [`Ledger::settle`].
    Fresh,
    /// Someone else is running this id — join its settle ([`Ledger::join`]), run
    /// nothing.
    Join(Arc<Value>),
    /// Already settled: this IS the answer, the handler must not run again.
    Settled(Box<Outcome>, Arc<Value>),
    /// The id is unusable — the refusal to hand back verbatim.
    Refused(Box<Value>),
}

struct Inner {
    /// Keyed by the kernel's own id — the ONE counter's number, the same one
    /// `ps`, `cancel`, a reply tag and the message log use.
    rows: HashMap<i64, Row>,
    /// The caller's NAME → that id. The ONLY bridge between the two spaces:
    /// outside callers supply names, the kernel makes ids, and an id arriving
    /// from outside is a reference to check, never a claim.
    names: HashMap<String, i64>,
    /// Insertion order, for the ring: place → id. A row leaves it by its place, never by a scan.
    order: BTreeMap<u64, i64>,
    /// The next place in [`Self::order`].
    next_seq: u64,
    cap: Option<usize>,
    /// The last joiner token handed out.
    joiner_seq: u64,
    /// The ids and names a send joins right now ([`Ledger::hold`]), each with how many sends
    /// do: the rows they name stay.
    joining: HashMap<String, usize>,
    /// The rows that would have left meanwhile: they leave when no send joins them any more.
    late: HashSet<i64>,
}

/// The kernel's execution ledger, process side. The durable half is the `call` +
/// `settle` rows the kernel flushes into its memory store.
pub struct Ledger {
    inner: Mutex<Inner>,
}

impl Default for Ledger {
    fn default() -> Self {
        Self::new(Some(DEFAULT_LEDGER_CAP))
    }
}

impl Ledger {
    /// A ledger with `cap` rows of retention (`None` = unbounded).
    #[must_use]
    pub fn new(cap: Option<usize>) -> Self {
        Self {
            inner: Mutex::new(Inner {
                rows: HashMap::new(),
                names: HashMap::new(),
                order: BTreeMap::new(),
                next_seq: 0,
                cap,
                joiner_seq: 0,
                joining: HashMap::new(),
                late: HashSet::new(),
            }),
        }
    }

    /// THE EXECUTIONS `ids` NAME STAY until the answer is dropped, those put back meanwhile too:
    /// a send looks them up in the store first and joins them then, and a flush that ends in
    /// between would take one out of RAM, so its resend would run it again.
    pub(crate) fn hold<'a>(&self, ids: impl Iterator<Item = &'a IdOrName>) -> Holding<'_> {
        let keys: Vec<String> = ids.map(|id| id.to_value().to_string()).collect();
        let mut g = self.inner.lock().expect("ledger poisoned");
        for key in &keys {
            *g.joining.entry(key.clone()).or_default() += 1;
        }
        Holding { ledger: self, keys }
    }

    /// Claim `execution_id` for an execution, or discover it is already taken.
    ///
    /// `execution_id` is the KERNEL's id. `caller_id` is the CALLER's raw id as
    /// given — a string name or an int — used ONLY to render the rebind
    /// refusal in its exact words; `name` is `Some` only for the
    /// string-name case (only a named row is a dedup contract, and the ring
    /// evicts the unnamed first).
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        &self,
        execution_id: i64,
        caller_id: &Value,
        target: &AgentId,
        payload: &Arc<Value>,
        retries: u32,
        name: Option<&str>,
        caller: Option<AgentId>,
    ) -> Opened {
        let mut g = self.inner.lock().expect("ledger poisoned");

        if let Some(row) = g.rows.get(&execution_id) {
            // AN ID IS BOUND TO ITS FIRST TARGET. The same id aimed elsewhere is
            // a different intent wearing the same name — returning the other
            // execution's outcome would be silently wrong, so it refuses.
            //
            // THE PROSE, verbatim (BOTH ledgers render the
            // CALLER's raw id, never the minted execution_id — `quote_str` for a
            // string, bare digits for an int; the target names via `quote_str`
            // too; no `bound_to`).
            if &row.target != target {
                let mut r = crate::refusal::refusal(
                    crate::refusal::BAD_ARG,
                    crate::refusal::text(
                        "send.id_bound_elsewhere",
                        &[
                            ("id", &fantastic_bundle::py_repr_value(caller_id)),
                            ("bound", &fantastic_bundle::quote_str(&row.target.0)),
                            ("target", &fantastic_bundle::quote_str(&target.0)),
                        ],
                    ),
                );
                crate::refusal::with(&mut r, "arg", json!("id"));
                return Opened::Refused(Box::new(r));
            }
            return match &row.outcome {
                // The joiner is authorized against THIS row's verb by the
                // caller — hand it out with the decision.
                Some(o) if row.released => Opened::Settled(
                    Box::new(Outcome::clone(row.lost.as_ref().unwrap_or(o))),
                    Arc::clone(&row.payload),
                ),
                // in flight, or sealed and not yet released: join it
                _ => Opened::Join(Arc::clone(&row.payload)),
            };
        }

        // THE NAME IS THE CALLER'S, THE ID IS THE KERNEL'S. Bind them here, so
        // a later send under the same name JOINS this execution instead of
        // starting a second one.
        if let Some(n) = name {
            g.names.insert(n.to_string(), execution_id);
        }
        let seq = g.next_seq;
        g.rows.insert(
            execution_id,
            Row {
                target: target.clone(),
                payload: Arc::clone(payload),
                retries,
                attempts: 0,
                name: name.map(str::to_string),
                caller,
                acked: false,
                outcome: None,
                released: false,
                lost: None,
                joiners: Vec::new(),
                seq,
            },
        );
        g.place(execution_id);
        Self::evict(&mut g);
        Opened::Fresh
    }

    /// The execution a caller's NAME refers to, if it is still on the ring.
    #[must_use]
    pub fn resolve_name(&self, name: &str) -> Option<i64> {
        self.inner
            .lock()
            .expect("ledger poisoned")
            .names
            .get(name)
            .copied()
    }

    /// The execution a caller's NAME refers to, when `caller` started it: the
    /// operator (`None`) resolves every name, an agent only the names of the
    /// executions it originated. Any other name answers as unresolved.
    #[must_use]
    pub fn resolve_own_name(&self, name: &str, caller: Option<&AgentId>) -> Option<i64> {
        let g = self.inner.lock().expect("ledger poisoned");
        let id = *g.names.get(name)?;
        match caller {
            None => Some(id),
            Some(c) => g
                .rows
                .get(&id)
                .is_some_and(|r| r.caller.as_ref() == Some(c))
                .then_some(id),
        }
    }

    /// WHO ORIGINATED the execution under `execution_id`: `Some(None)` for the
    /// operator, `None` when no row is there.
    #[must_use]
    pub(crate) fn originator(&self, execution_id: i64) -> Option<Option<AgentId>> {
        self.inner
            .lock()
            .expect("ledger poisoned")
            .rows
            .get(&execution_id)
            .map(|r| r.caller.clone())
    }

    /// Whether a row exists under `execution_id` (named or not, settled or not).
    #[must_use]
    pub fn has(&self, execution_id: i64) -> bool {
        self.inner
            .lock()
            .expect("ledger poisoned")
            .rows
            .contains_key(&execution_id)
    }

    /// Count one dispatch attempt against `execution_id`; returns the new count.
    pub fn attempt(&self, execution_id: i64) -> u32 {
        let mut g = self.inner.lock().expect("ledger poisoned");
        match g.rows.get_mut(&execution_id) {
            Some(r) => {
                r.attempts += 1;
                r.attempts
            }
            None => 1,
        }
    }

    /// May this execution be dispatched again? Only a terminal `failed` or
    /// `timed_out` with budget left. `cancelled` is ABSORBING — an operator kill
    /// is a decision, not a transient — and `completed` never retries.
    pub fn should_retry(&self, execution_id: i64, status: Status) -> bool {
        if !status.is_retryable() {
            return false;
        }
        let g = self.inner.lock().expect("ledger poisoned");
        g.rows
            .get(&execution_id)
            .is_some_and(|r| r.attempts <= r.retries)
    }

    /// SEAL the FINAL outcome: recorded, not yet seen. Stamps `attempts`, so a
    /// caller can see what its work actually cost. A re-send and a joiner still
    /// JOIN a sealed execution; [`Self::release`] hands the outcome out once the
    /// store accepted its rows.
    ///
    /// The outcome is SHARED with the row: the settler gets the same `Arc` the
    /// ledger keeps, never a copy.
    pub(crate) fn seal(&self, execution_id: i64, mut outcome: Outcome) -> Arc<Outcome> {
        let mut g = self.inner.lock().expect("ledger poisoned");
        let Some(row) = g.rows.get_mut(&execution_id) else {
            return Arc::new(outcome);
        };
        outcome.attempts = row.attempts.max(1);
        let outcome = Arc::new(outcome);
        row.outcome = Some(Arc::clone(&outcome));
        outcome
    }

    /// RELEASE a sealed execution: its outcome may be seen from now on (a re-send
    /// gets it, a joiner is handed it at once). Hands back the outcome and every
    /// joiner it is owed to; `None` when no sealed row is there.
    pub(crate) fn release(&self, execution_id: i64) -> Option<(Arc<Outcome>, Vec<Joined>)> {
        let mut g = self.inner.lock().expect("ledger poisoned");
        let row = g.rows.get_mut(&execution_id)?;
        let out = Arc::clone(row.outcome.as_ref()?);
        row.released = true;
        let joiners = std::mem::take(&mut row.joiners)
            .into_iter()
            .map(|(_, j)| j)
            .collect();
        Some((out, joiners))
    }

    /// [`Self::seal`] and [`Self::release`] at once: the outcome and its joiners.
    #[cfg(test)]
    pub(crate) fn settle(
        &self,
        execution_id: i64,
        outcome: Outcome,
    ) -> (Arc<Outcome>, Vec<Joined>) {
        let out = self.seal(execution_id, outcome);
        let joiners = self
            .release(execution_id)
            .map(|(_, j)| j)
            .unwrap_or_default();
        (out, joiners)
    }

    /// JOIN `execution_id` in flight: `deliver` runs with its settle. The token
    /// [`Self::unjoin`] takes it back with. `Err` hands `deliver` back with the
    /// recorded outcome when the execution already settled, or with `None` when it
    /// is gone from the ring.
    pub(crate) fn join(
        &self,
        execution_id: i64,
        deliver: Joined,
    ) -> Result<u64, (Joined, Option<Box<Outcome>>)> {
        let mut g = self.inner.lock().expect("ledger poisoned");
        g.joiner_seq += 1;
        let token = g.joiner_seq;
        match g.rows.get_mut(&execution_id) {
            Some(row) => match &row.outcome {
                Some(o) if row.released => Err((
                    deliver,
                    Some(Box::new(Outcome::clone(row.lost.as_ref().unwrap_or(o)))),
                )),
                // in flight, or sealed: delivered at the release
                _ => {
                    row.joiners.push((token, deliver));
                    Ok(token)
                }
            },
            None => Err((deliver, None)),
        }
    }

    /// Take joiner `token` of `execution_id` back, when it is still owed a
    /// delivery (its own deadline passed first).
    pub(crate) fn unjoin(&self, execution_id: i64, token: u64) -> Option<Joined> {
        let mut g = self.inner.lock().expect("ledger poisoned");
        let row = g.rows.get_mut(&execution_id)?;
        let at = row.joiners.iter().position(|(t, _)| *t == token)?;
        Some(row.joiners.remove(at).1)
    }

    /// Set the retention ring. `None` = unbounded.
    pub fn set_cap(&self, cap: Option<usize>) {
        let mut g = self.inner.lock().expect("ledger poisoned");
        g.cap = cap;
        Self::evict(&mut g);
    }

    /// The retention cap (`None` = unbounded) — also the store-side prune window.
    #[must_use]
    pub fn cap(&self) -> Option<usize> {
        self.inner.lock().expect("ledger poisoned").cap
    }

    /// Is `execution_id` held AND settled (sealed or released)?
    #[must_use]
    pub fn is_done(&self, execution_id: i64) -> bool {
        self.inner
            .lock()
            .expect("ledger poisoned")
            .rows
            .get(&execution_id)
            .is_some_and(|r| r.outcome.is_some())
    }

    /// Every held execution that has NOT settled — what the graceful stop waits
    /// on before its final flush.
    #[must_use]
    pub fn unsettled(&self) -> Vec<i64> {
        let g = self.inner.lock().expect("ledger poisoned");
        g.order
            .values()
            .filter(|id| g.rows.get(id).is_some_and(|r| r.outcome.is_none()))
            .copied()
            .collect()
    }

    /// `(target, caller, name, named)` of one held execution.
    #[must_use]
    pub fn info(&self, execution_id: i64) -> Option<(AgentId, Option<AgentId>, Option<String>)> {
        let g = self.inner.lock().expect("ledger poisoned");
        g.rows
            .get(&execution_id)
            .map(|r| (r.target.clone(), r.caller.clone(), r.name.clone()))
    }

    /// Mark a held dead letter acknowledged (`ack_deadletter`).
    pub fn mark_acked(&self, execution_id: i64) {
        if let Some(r) = self
            .inner
            .lock()
            .expect("ledger poisoned")
            .rows
            .get_mut(&execution_id)
        {
            r.acked = true;
        }
    }

    /// THE RECORD OF `execution_id` IS LOST (#1267): the store refused its row twice.
    /// `dead` (its dead letter) is the answer a resend gets once the outcome is
    /// released, and the row stays on the ring for this process. False
    /// when no row is held under the id.
    pub(crate) fn lose(&self, execution_id: i64, mut dead: Outcome) -> bool {
        let mut g = self.inner.lock().expect("ledger poisoned");
        let Some(row) = g.rows.get_mut(&execution_id) else {
            return false;
        };
        dead.attempts = row.attempts.max(1);
        row.lost = Some(Arc::new(dead));
        true
    }

    /// FORGET one execution — its rows landed in the store, which is its record
    /// now. The name binding goes with it, but only if it still points HERE.
    pub fn forget(&self, execution_id: i64) {
        let mut g = self.inner.lock().expect("ledger poisoned");
        g.drop_row(execution_id);
    }

    /// FORGET every execution of `ids` that is settled and released
    /// ([`Self::forget`] of each done one), under one lock: what a flush that
    /// landed their settle rows does.
    pub fn forget_done(&self, ids: impl IntoIterator<Item = i64>) {
        let mut g = self.inner.lock().expect("ledger poisoned");
        for id in ids {
            let Some(r) = g.rows.get(&id) else { continue };
            if r.outcome.is_none() || !r.released || r.lost.is_some() {
                continue;
            }
            if g.joined(id, r) {
                g.late.insert(id);
            } else {
                g.drop_row(id);
            }
        }
        // a burst's backlog does not stay: once the rows drained, the table
        // gives back the room the burst grew it to
        if g.rows.capacity() > SHRINK_ABOVE && g.rows.len() * 4 < g.rows.capacity() {
            let keep = g.rows.len() * 2;
            g.rows.shrink_to(keep);
        }
    }

    /// The RAM half of the `ledger` PROJECTION, oldest first. Each entry carries its originator as
    /// `_caller` for the verb to scope by; a settled one carries what the settle
    /// row KEEPS (`stored_outcome`) — the same shape flushed or not.
    #[must_use]
    pub fn entries(&self) -> Vec<(i64, Map<String, Value>, bool)> {
        let g = self.inner.lock().expect("ledger poisoned");
        g.order
            .values()
            .filter_map(|id| g.rows.get(id).map(|r| (*id, r)))
            .map(|(id, r)| {
                let mut e = Map::new();
                e.insert("id".to_string(), json!(id));
                e.insert("target".to_string(), json!(r.target.0));
                e.insert("attempts".to_string(), json!(r.attempts));
                e.insert("retries".to_string(), json!(r.retries));
                e.insert("named".to_string(), json!(r.name.is_some()));
                e.insert(
                    "_caller".to_string(),
                    r.caller.as_ref().map_or(Value::Null, |c| json!(c.0)),
                );
                if let Some(name) = &r.name {
                    e.insert("name".to_string(), json!(name));
                }
                match r
                    .outcome
                    .as_ref()
                    .filter(|_| r.released)
                    .map(|o| r.lost.as_ref().unwrap_or(o))
                {
                    Some(out) => {
                        e.insert("status".to_string(), json!(out.status.as_str()));
                        // THE SAME SHAPE flushed or not: what the settle row keeps,
                        // made wire-safe (a raw body reads `<bytes:N>`).
                        let kept =
                            stored_outcome(out, r.name.is_some(), crate::jsonsafe::BodyAs::Marker);
                        let mut oc = Map::new();
                        oc.insert("pid".to_string(), json!(id));
                        if let Value::Object(k) = kept {
                            for (key, v) in k {
                                oc.insert(key, v);
                            }
                        }
                        oc.insert("attempts".to_string(), json!(out.attempts));
                        e.insert("outcome".to_string(), Value::Object(oc));
                    }
                    None => {
                        e.insert("status".to_string(), json!("in_flight"));
                    }
                }
                (id, e, r.acked)
            })
            .collect()
    }

    /// PUT BACK ONE FLUSHED, SETTLED EXECUTION — the durable half of dedup. `call` is its `call` row (target at
    /// `agent`, the payload, the retry budget, the name, the caller) and
    /// `outcome` the settle row's `outcome`: a NAMED call's settle kept its
    /// `result`; any other kept only what `stored_outcome` keeps — and the result
    /// says so (the kept fields minus `status`). It comes back DONE, so a re-send
    /// returns the recorded outcome instead of running the handler again.
    ///
    /// A LIVE ENTRY ALWAYS WINS: an id already held is left alone. An unknown
    /// status is not guessed at — nothing is put and `false` comes back.
    pub fn put_settled(
        &self,
        execution_id: i64,
        call: &crate::rows::Row,
        outcome: &Map<String, Value>,
        attempts: u32,
    ) -> bool {
        let status = match outcome.get("status").and_then(Value::as_str) {
            Some("completed") => Status::Completed,
            // A HANDLER THAT SAID NO IS A SETTLED EXECUTION TOO.
            Some("errored") => Status::Errored,
            Some("failed") => Status::Failed,
            Some("cancelled") => Status::Cancelled,
            Some("timed_out") => Status::TimedOut,
            _ => return false,
        };
        let result = match outcome.get("result") {
            Some(r) => r.clone(),
            None => Value::Object(
                outcome
                    .iter()
                    .filter(|(k, _)| k.as_str() != "status")
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect(),
            ),
        };
        self.put_done(execution_id, call, status, result, attempts)
    }

    /// The one DONE insert both recalls share: `call` is the flushed `call` row.
    fn put_done(
        &self,
        execution_id: i64,
        call: &crate::rows::Row,
        status: Status,
        result: Value,
        attempts: u32,
    ) -> bool {
        let Some(target) = call.get("agent").and_then(Value::as_str) else {
            return false;
        };
        let Some(retries) = call.get("retries").and_then(Value::as_u64) else {
            return false;
        };
        let mut g = self.inner.lock().expect("ledger poisoned");
        if g.rows.contains_key(&execution_id) {
            return false;
        }
        let out = Outcome {
            pid: Some(crate::tasks::TaskId(execution_id)),
            status,
            result,
            attempts,
            // A RECALLED outcome has no binary body: the store records raw bytes
            // as their LENGTH, never the bytes.
            body: None,
            secret: Vec::new(),
        };
        let name = call.get("name").and_then(Value::as_str).map(str::to_string);
        if let Some(n) = &name {
            g.names.insert(n.clone(), execution_id);
        }
        let seq = g.next_seq;
        g.rows.insert(
            execution_id,
            Row {
                target: AgentId::from(target),
                // The ORIGINAL call's payload: a joiner of a recalled execution
                // is authorized against exactly that call.
                payload: Arc::new(call.get("payload").cloned().unwrap_or(Value::Null)),
                retries: retries as u32,
                attempts,
                name,
                caller: call
                    .get("caller")
                    .and_then(Value::as_str)
                    .map(AgentId::from),
                acked: false,
                outcome: Some(Arc::new(out)),
                released: true,
                lost: None,
                joiners: Vec::new(),
                seq,
            },
        );
        g.place(execution_id);
        Self::evict(&mut g);
        true
    }

    /// The ring: evict oldest SETTLED rows, unnamed before named, never
    /// in-flight.
    fn evict(g: &mut Inner) {
        let Some(cap) = g.cap else { return };
        if g.rows.len() <= cap {
            return;
        }
        for named_pass in [false, true] {
            let over = g.rows.len() - cap;
            let gone: Vec<i64> = g
                .order
                .values()
                .copied()
                .filter(|id| {
                    g.rows.get(id).is_some_and(|r| {
                        r.outcome.is_some()
                            && r.released
                            && r.lost.is_none()
                            && r.name.is_some() == named_pass
                            && !g.joined(*id, r)
                    })
                })
                .take(over)
                .collect();
            for id in gone {
                g.drop_row(id);
            }
            if g.rows.len() <= cap {
                return;
            }
        }
    }
}

/// The executions a send joins: see [`Ledger::hold`].
pub(crate) struct Holding<'a> {
    ledger: &'a Ledger,
    keys: Vec<String>,
}

impl Drop for Holding<'_> {
    fn drop(&mut self) {
        let late = {
            let mut g = self.ledger.inner.lock().expect("ledger poisoned");
            for key in &self.keys {
                if let Some(n) = g.joining.get_mut(key) {
                    *n -= 1;
                    if *n == 0 {
                        g.joining.remove(key);
                    }
                }
            }
            std::mem::take(&mut g.late)
        };
        // one that another send joins still goes on the list again
        if !late.is_empty() {
            self.ledger.forget_done(late);
        }
    }
}

impl Inner {
    /// Does a send join the row `r` under `id` right now, by its number or by its name?
    fn joined(&self, id: i64, r: &Row) -> bool {
        !self.joining.is_empty()
            && (self.joining.contains_key(&id.to_string())
                || r.name.as_ref().is_some_and(|n| {
                    self.joining
                        .contains_key(&Value::from(n.as_str()).to_string())
                }))
    }

    /// Give the row just inserted under `id` its place in the order.
    fn place(&mut self, id: i64) {
        self.order.insert(self.next_seq, id);
        self.next_seq += 1;
    }

    /// Drop one row, its place, and its NAME BINDING — but the binding only if it
    /// still points HERE: a name rebound to a newer execution must not be
    /// orphaned by the drop of the older one it once named.
    fn drop_row(&mut self, id: i64) {
        let Some(r) = self.rows.remove(&id) else {
            return;
        };
        self.order.remove(&r.seq);
        if let Some(name) = r.name {
            if self.names.get(&name) == Some(&id) {
                self.names.remove(&name);
            }
        }
    }
}

#[cfg(test)]
#[path = "ledger/tests.rs"]
mod tests;

/// The dead endings — an execution that settled one of these is a DEAD LETTER:
/// announced (`on_deadletter`), listed by `ledger`, never retried silently, and
/// retired by `ack_deadletter`.
#[must_use]
pub fn is_dead(status: Status) -> bool {
    matches!(
        status,
        Status::Failed | Status::TimedOut | Status::Cancelled
    )
}

/// [`is_dead`] for a wire-spelled status (an outcome stamp's `status`).
#[must_use]
pub fn is_dead_status(status: &str) -> bool {
    [
        Status::Completed,
        Status::Errored,
        Status::Failed,
        Status::Cancelled,
        Status::TimedOut,
        Status::Accepted,
    ]
    .into_iter()
    .any(|s| s.as_str() == status && is_dead(s))
}

/// WHAT A FLUSHED CALL ROW KEEPS of its payload — the one definition, the call
/// side of [`stored_outcome`].
///
/// A NAMED call keeps its whole payload up to `LEDGER_KEEP_WHOLE_BYTES` (its name is a dedup contract and a
/// joiner of the recalled execution is authorized against it), and so does a call
/// that is a DEAD LETTER at the moment of the flush (its outcome stamp is already
/// dead). A call that dies after its row was flushed keeps the digest it was
/// flushed with. Every other call keeps a digest — `{type, bytes}`: the verb, and the JSON
/// length of the payload (`py_json_dumps` separators, ASCII escaping). A chat's
/// `complete` call carries the whole `messages`; kept verbatim per model pass it
/// would grow the RAM store by one copy of the conversation each time.
#[must_use]
pub fn stored_payload(payload: &Value, named: bool, dead: bool) -> Value {
    let size = fantastic_bundle::py_json_dumps_len(payload, true);
    if (named && size <= LEDGER_KEEP_WHOLE_BYTES) || dead {
        return payload.clone();
    }
    let mut kept = Map::new();
    kept.insert(
        "type".to_string(),
        payload.get("type").cloned().unwrap_or(Value::Null),
    );
    kept.insert("bytes".to_string(), json!(size));
    Value::Object(kept)
}

/// WHAT A SETTLE ROW KEEPS of an outcome — the one definition.
///
/// A NAMED call keeps its whole result up to `LEDGER_KEEP_WHOLE_BYTES` (`{status, bytes}` beyond): its name is a dedup contract, and a
/// re-send returns the recorded outcome. A DEAD LETTER keeps its error text:
/// someone has to read why it died. Every other settle keeps a digest —
/// `{status, bytes}`.
///
/// Why not the body everywhere: the kernel's own store reads are executions too
/// (the `ledger` projection, every AI agent's head read), so a settle holding its
/// body would re-record the store inside the store — geometric growth per
/// `ledger` call. And a reply body is not persisted anyway: its
/// receiver holds it in RAM with the one-line `origin` that gets it again.
///
/// `body_as` says how a raw reply body is written where the reply holds the
/// bytes: `{len: N}` for the store (`_store_safe`), `<bytes:N>` for the wire
/// (`_json_safe`).
#[must_use]
pub fn stored_outcome(out: &Outcome, named: bool, body_as: crate::jsonsafe::BodyAs) -> Value {
    let status = Value::from(out.status.as_str());
    // the result as kept, built only where it is kept (named, dead)
    let res = || {
        let res = crate::jsonsafe::with_body(&out.result, out.body.as_ref(), body_as);
        crate::secret::shown_owned(res, &out.secret)
    };
    let mut kept = Map::new();
    kept.insert("status".to_string(), status);
    // The JSON length with `py_json_dumps` separators and ASCII escaping,
    // measured over the STORE form (bytes as `{len}`): counted, not written out.
    let size = || match out.body.as_ref() {
        None => fantastic_bundle::py_json_dumps_len(&out.result, true),
        Some(_) => fantastic_bundle::py_json_dumps_len(
            &crate::jsonsafe::with_body(
                &out.result,
                out.body.as_ref(),
                crate::jsonsafe::BodyAs::Len,
            ),
            true,
        ),
    };
    let size = size();
    if named && size <= LEDGER_KEEP_WHOLE_BYTES {
        kept.insert("result".to_string(), res());
        return Value::Object(kept);
    }
    if named {
        kept.insert("bytes".to_string(), json!(size));
        return Value::Object(kept);
    }
    if is_dead(out.status) {
        let res = res();
        if let Value::Object(m) = &res {
            for k in ["error", "reason", "side", "cancelled", "timed_out"] {
                if let Some(v) = m.get(k) {
                    let v = match v {
                        Value::String(s) => Value::String(s.chars().take(500).collect()),
                        other => other.clone(),
                    };
                    kept.insert(k.to_string(), v);
                }
            }
        }
        return Value::Object(kept);
    }
    kept.insert("bytes".to_string(), json!(size));
    Value::Object(kept)
}
