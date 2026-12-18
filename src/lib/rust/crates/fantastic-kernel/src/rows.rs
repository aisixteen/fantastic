//! THE EXECUTION ROWS — the `call`, `settle`, `task`, `ack` rows the kernel mints
//! and has NOT YET FLUSHED to its memory store, id-addressed by the one counter.
//!
//! The row table: `rows`, `rows_put`, `rows_stream` and `mint_id`.
//!
//! THE KERNEL KEEPS NO CONVERSATION. An AI agent's rows live in that agent's own
//! memory store; this table holds only the kernel's execution bookkeeping, and
//! only until the kernel's flusher (`Kernel::flush_executions`) writes it into the
//! root's memory store — then the rows leave RAM. A kernel that was never started
//! keeps them here until the process ends.
//!
//! THE ONE COUNTER lives here too. Every id in the kernel — a call, a forked task,
//! a settle, a conversation row an AI agent writes to its store — is the next value
//! of this int64. It is PERSISTED BY BLOCK RESERVATION beside `guid` in the root
//! record: `load` reserves a block past the persisted bound, `kernel_start` writes
//! that bound into the root record (`next_id`), and a started kernel minting within half a block of it
//! reserves and writes the next block (`Kernel::mint_id`).

use serde_json::{Map, Value};
use std::collections::{BTreeMap, VecDeque};
use std::ops::Bound;
use std::sync::{Arc, Mutex, Weak};
use tokio::sync::mpsc::error::{TryRecvError, TrySendError};
use tokio::sync::{mpsc, oneshot};

use crate::agent::AgentId;
use crate::kernel::Kernel;

/// One execution row as a store holds it. An OPEN map: `kind`, `verb`, `parent`, `caller`, `payload`, `outcome` and
/// whatever else the kernel writes all ride in the same shape.
pub type Row = Map<String, Value>;

/// How many ids one reservation covers.
pub const ID_BLOCK: i64 = 1000;

/// How many rows one tail's channel holds (#860). A reader that lets more pile up is
/// LAGGING: nothing more is sent to it, and it re-reads what it missed by id, from RAM
/// or the store, once it has read what its channel holds. Also the page a catch-up
/// reads from the store.
pub const TAIL_BOUND: usize = 1024;

/// How many RUNS of consecutive ids a tail remembers having yielded, so an id is yielded
/// once, however many rows a catch-up yields in between. Ids are yielded mostly in order,
/// so one run covers many: a new run starts only past an id not put yet (a pre-minted call
/// id put after later ids). Past this many, the lowest run is forgotten: an id of it seen
/// again would be yielded twice, never dropped.
const TAIL_RECENT: usize = 2 * TAIL_BOUND;

/// THE KERNEL'S OWN ROWS, TYPED. The `call`, `settle` and `delivered` rows every
/// call mints are held as their fields and RENDERED into a [`Row`] once, when
/// they are written to the store (or read from RAM). The rendered map is the
/// one a store has always received: the same keys, in the same order.
#[derive(Clone, Debug)]
pub(crate) enum ExecRow {
    /// A dispatched call (`send.rs` launch).
    Call(Box<CallRow>),
    /// The root's record that an execution settled.
    Settle(SettleRow),
    /// The record that a settle reached its receiver.
    Delivered {
        /// The execution.
        parent: i64,
        /// Its settle row.
        settle: i64,
    },
    /// The kernel's OWN dispatch (`Kernel::internal_dispatch`): a `call` row
    /// marked `internal`, its payload SHARED with the dispatch.
    Internal {
        /// The payload's `type`.
        verb: Value,
        /// The task it ran in.
        parent: Option<i64>,
        /// Who it ran as.
        caller: Option<String>,
        /// Shared with the dispatch, never copied for the row.
        payload: Arc<Value>,
    },
    /// Any other row, as given ([`crate::kernel::Kernel::rows_put`]).
    Open(Row),
}

/// The fields of a `call` row, in the order the row renders them.
#[derive(Clone, Debug)]
pub(crate) struct CallRow {
    pub(crate) verb: Value,
    pub(crate) parent: Option<i64>,
    pub(crate) caller: Option<String>,
    /// SHARED with the dispatch when nothing is cut from it.
    pub(crate) payload: Arc<Value>,
    pub(crate) named: bool,
    pub(crate) reply_to: Option<String>,
    pub(crate) retries: u32,
    pub(crate) attempts: u32,
    pub(crate) timeout: Value,
    pub(crate) name: Option<String>,
    /// The secret marks (paths, not values).
    pub(crate) secret: Option<Vec<String>>,
    /// The outcome stamp (`{status, error?, reason?}`), set at settle.
    pub(crate) outcome: Option<Row>,
}

/// The fields of a `settle` row.
#[derive(Clone, Debug)]
pub(crate) struct SettleRow {
    pub(crate) parent: i64,
    pub(crate) settled: String,
    pub(crate) outcome: Value,
    pub(crate) attempts: u32,
}

impl ExecRow {
    /// `kind`, and the row-event keys (`parent`, `caller`, `settled`) the row
    /// carries, in that order — what a row event announces.
    pub(crate) fn digest(&self) -> Row {
        let mut d = Map::new();
        d.insert("id".into(), Value::Null);
        match self {
            Self::Call(c) => {
                d.insert("kind".into(), Value::from("call"));
                d.insert("parent".into(), Value::from(c.parent));
                d.insert("caller".into(), Value::from(c.caller.clone()));
            }
            Self::Internal { parent, caller, .. } => {
                d.insert("kind".into(), Value::from("call"));
                d.insert("parent".into(), Value::from(*parent));
                d.insert("caller".into(), Value::from(caller.clone()));
            }
            Self::Settle(r) => {
                d.insert("kind".into(), Value::from("settle"));
                d.insert("parent".into(), Value::from(r.parent));
                d.insert("settled".into(), Value::from(r.settled.as_str()));
            }
            Self::Delivered { parent, .. } => {
                d.insert("kind".into(), Value::from("delivered"));
                d.insert("parent".into(), Value::from(*parent));
            }
            Self::Open(row) => {
                d.insert("kind".into(), row.get("kind").cloned().unwrap_or(Value::Null));
                for k in ["parent", "caller", "settled"] {
                    if let Some(v) = row.get(k) {
                        d.insert(k.to_string(), v.clone());
                    }
                }
            }
        }
        d
    }

    /// The id the row was given (an open row's `id`, a call's execution id).
    fn given_id(&self) -> Option<Value> {
        match self {
            Self::Open(row) => row.get("id").cloned(),
            _ => None,
        }
    }

    /// The execution a settle row closes, for the ledger.
    pub(crate) fn settles(&self) -> Option<i64> {
        match self {
            Self::Settle(r) => Some(r.parent),
            Self::Open(row) if row.get("kind").and_then(Value::as_str) == Some("settle") => {
                row.get("parent").and_then(Value::as_i64)
            }
            _ => None,
        }
    }

    /// Is this a `call` row (what the retention window counts)?
    pub(crate) fn is_call(&self) -> bool {
        match self {
            Self::Call(_) | Self::Internal { .. } => true,
            Self::Open(row) => row.get("kind").and_then(Value::as_str) == Some("call"),
            _ => false,
        }
    }
}

/// One held row: its fields, plus what `put` completes it with.
#[derive(Clone, Debug)]
pub(crate) struct Held {
    row: ExecRow,
    agent: String,
    ts: f64,
}

impl Held {
    /// The row as the store receives it: its own keys, then `id` (where it
    /// already stood, else last), `agent`, `ts`; a call's outcome stamp after.
    pub(crate) fn render(&self, id: i64) -> Row {
        self.render_as(id, false)
    }

    /// The row as the STORE receives it at the flush: [`Self::render`], but a
    /// call that is unnamed and not a dead letter (by the outcome stamp it holds
    /// at that moment) keeps a `{type, bytes}` digest of its payload
    /// ([`crate::ledger::stored_payload`]). A call still in flight at the flush has
    /// no stamp: it is not known to be dead, and keeps the digest, even if it later
    /// settles dead.
    pub(crate) fn render_stored(&self, id: i64) -> Row {
        self.render_as(id, true)
    }

    fn render_as(&self, id: i64, stored: bool) -> Row {
        let mut m = Map::new();
        let tail = |m: &mut Row| {
            m.insert("agent".into(), Value::from(self.agent.as_str()));
            m.insert("ts".into(), Value::from(self.ts));
        };
        match &self.row {
            ExecRow::Call(c) => {
                m.insert("id".into(), Value::from(id));
                m.insert("kind".into(), Value::from("call"));
                m.insert("verb".into(), c.verb.clone());
                m.insert("parent".into(), Value::from(c.parent));
                m.insert("caller".into(), Value::from(c.caller.clone()));
                let payload = if stored {
                    let dead = c
                        .outcome
                        .as_ref()
                        .and_then(|o| o.get("status"))
                        .and_then(Value::as_str)
                        .is_some_and(crate::ledger::is_dead_status);
                    crate::ledger::stored_payload(&c.payload, c.name.is_some(), dead)
                } else {
                    Value::clone(&c.payload)
                };
                m.insert("payload".into(), payload);
                m.insert("named".into(), Value::from(c.named));
                m.insert("reply_to".into(), Value::from(c.reply_to.clone()));
                m.insert("retries".into(), Value::from(c.retries));
                m.insert("attempts".into(), Value::from(c.attempts));
                m.insert("timeout".into(), c.timeout.clone());
                if let Some(n) = &c.name {
                    m.insert("name".into(), Value::from(n.as_str()));
                }
                if let Some(marks) = &c.secret {
                    m.insert(
                        "secret".into(),
                        Value::Array(marks.iter().map(|p| Value::from(p.as_str())).collect()),
                    );
                }
                tail(&mut m);
                if let Some(o) = &c.outcome {
                    m.insert("outcome".into(), Value::Object(o.clone()));
                }
            }
            ExecRow::Settle(r) => {
                m.insert("kind".into(), Value::from("settle"));
                m.insert("parent".into(), Value::from(r.parent));
                m.insert("settled".into(), Value::from(r.settled.as_str()));
                m.insert("outcome".into(), r.outcome.clone());
                m.insert("attempts".into(), Value::from(r.attempts));
                m.insert("id".into(), Value::from(id));
                tail(&mut m);
            }
            ExecRow::Internal { verb, parent, caller, payload } => {
                m.insert("id".into(), Value::from(id));
                m.insert("kind".into(), Value::from("call"));
                m.insert("verb".into(), verb.clone());
                m.insert("parent".into(), Value::from(*parent));
                m.insert("caller".into(), Value::from(caller.clone()));
                let payload = if stored {
                    crate::ledger::stored_payload(payload, false, false)
                } else {
                    Value::clone(payload)
                };
                m.insert("payload".into(), payload);
                m.insert("internal".into(), Value::from(true));
                tail(&mut m);
            }
            ExecRow::Delivered { parent, settle } => {
                m.insert("kind".into(), Value::from("delivered"));
                m.insert("parent".into(), Value::from(*parent));
                m.insert("settle".into(), Value::from(*settle));
                m.insert("id".into(), Value::from(id));
                tail(&mut m);
            }
            ExecRow::Open(row) => {
                m = row.clone();
                m.insert("id".into(), Value::from(id));
                m.insert("agent".into(), Value::from(self.agent.as_str()));
                if !m.contains_key("ts") {
                    m.insert("ts".into(), Value::from(self.ts));
                }
            }
        }
        m
    }

    /// The row as an execution of the table holds it.
    pub(crate) fn row(&self) -> &ExecRow {
        &self.row
    }
}

/// A ROW WAITING FOR THE STORE: for a settle, execution `exec` is sealed, and its settle
/// (the reply, the continuation, the joiners) is released once the batch
/// holding its settle row was accepted ([`RowStore::remove_many`] hands it back).
pub(crate) struct Release {
    /// The execution.
    pub(crate) exec: i64,
    /// A SETTLE's row (its execution is released with it), or a CALL's (the intent: the
    /// call may act once its row is stored, and nothing is released).
    pub(crate) settle: bool,
    /// Told when the store accepted the row (`true`), or refused it ON ITS OWN while it
    /// took the rows around it (`false`: the row is DEAD-LETTERED, never stored). Dropped
    /// when the flusher stopped for good.
    pub(crate) done: oneshot::Sender<bool>,
}

struct Inner {
    next_id: i64,
    /// The bound the root record holds (or will hold, once started): ids below it
    /// are reserved. Minting AT it reserves the next block.
    id_reserved: i64,
    /// Shared with a flush in progress, which renders them outside the lock.
    rows: BTreeMap<i64, Arc<Held>>,
    /// The settles waiting for the store, by their settle row's id (a row held
    /// in [`Self::rows`]).
    waiting: BTreeMap<i64, Release>,
    /// The flusher stopped for good: no settle may begin to wait for the store
    /// (nothing would ever release it) — see [`RowStore::abandon_waiting`].
    stopped: bool,
    /// THE TAILS (#860 5.1): each gets the HELD row itself, one `Arc` shared with
    /// the table and every other tail, never a copy. A row a tail has not read yet
    /// costs a pointer, and its bytes only once the flusher removed it from RAM.
    tails: Vec<Tail>,
    /// The key the next tail gets.
    tail_key: u64,
}

/// One registered tail, as the table holds it.
struct Tail {
    key: u64,
    /// BOUNDED ([`TAIL_BOUND`]): a writer never waits on it.
    tx: mpsc::Sender<(i64, Arc<Held>)>,
    /// LAGGING: its channel was full, and these are the lowest and highest ids of the rows
    /// put since, which it was not sent. Two ids, however long it lags.
    missed: Option<(i64, i64)>,
}

/// What a lagging tail re-reads ([`RowStore::catch_up`]): every row with an id in
/// `(cursor, hi]`, from the rows RAM held when it caught up, else from the store.
struct CatchUp {
    cursor: i64,
    hi: i64,
    ram: BTreeMap<i64, Arc<Held>>,
    /// A store read of this catch-up failed: said once in the log.
    failed: bool,
}

/// The table. ONE mutex: minting an id and inserting the row must be a single
/// atomic step.
pub struct RowStore {
    inner: Mutex<Inner>,
}

impl Default for RowStore {
    fn default() -> Self {
        Self::new()
    }
}

impl RowStore {
    /// An empty table, counter at 1 — the kernel's starting state, always.
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(Inner {
                next_id: 1,
                id_reserved: 1,
                rows: BTreeMap::new(),
                waiting: BTreeMap::new(),
                stopped: false,
                tails: Vec::new(),
                tail_key: 0,
            }),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().expect("row store poisoned")
    }

    /// The id the next mint will hand out.
    #[must_use]
    pub fn next_id(&self) -> i64 {
        self.lock().next_id
    }

    /// The reserved bound — what `kernel_start` writes into the root record.
    #[must_use]
    pub fn id_reserved(&self) -> i64 {
        self.lock().id_reserved
    }

    /// THE COUNTER COMES BACK WITH THE GUID (`Kernel.load`): the root record's
    /// reserved bound is where this run starts (never lowered), and this run's
    /// first block is reserved in memory. Nothing is written — a record is never
    /// edited by a load.
    pub fn restore_counter(&self, persisted: Option<i64>) {
        let mut inner = self.lock();
        if let Some(n) = persisted.filter(|n| *n > 0) {
            inner.next_id = inner.next_id.max(n);
        }
        inner.id_reserved = inner.next_id + ID_BLOCK;
    }

    /// Mint one id. Returns `(id, new_bound)`: `new_bound` is `Some` when this mint
    /// reached the reserved bound and a new block was reserved — the caller
    /// persists it (only a STARTED kernel does, see `Kernel::mint_id`).
    pub(crate) fn mint(&self) -> (i64, Option<i64>) {
        let mut inner = self.lock();
        mint_locked(&mut inner)
    }

    /// Append one open EXECUTION row (`agent` = the agent it is about); mint its
    /// id when absent, accept a PRE-MINTED unused one, refuse anything else — the
    /// kernel is the only allocator. Returns `(id, new_bound)` like [`Self::mint`].
    #[cfg(test)]
    pub(crate) fn put(&self, agent: &AgentId, row: Row) -> Result<(i64, Option<i64>), String> {
        self.put_exec(agent, None, ExecRow::Open(row), None).map(|(id, bound, ..)| (id, bound))
    }

    /// Append one execution row; `id` is a pre-minted id for a typed row (an open
    /// row carries its own in its map). `release`: the settle that waits for this
    /// row to be accepted by the store, registered under the same lock, so no
    /// flush can take the row without it. Returns `(id, new_bound)`.
    pub(crate) fn put_exec(
        &self,
        agent: &AgentId,
        id: Option<i64>,
        row: ExecRow,
        release: Option<Release>,
    ) -> Result<(i64, Option<i64>), String> {
        let given = id.map(Value::from).or_else(|| row.given_id());
        let held = Held {
            row,
            agent: agent.0.clone(),
            ts: now_secs(),
        };
        let held = Arc::new(held);
        let mut inner = self.lock();
        let (rid, bound) = match given.as_ref() {
            None | Some(Value::Null) => mint_locked(&mut inner),
            Some(v) => {
                let n = v.as_i64().filter(|_| !v.is_boolean());
                match n {
                    Some(n) if n > 0 && n < inner.next_id && !inner.rows.contains_key(&n) => {
                        (n, None)
                    }
                    _ => {
                        return Err(crate::refusal::text("rows.put_id", &[("got", &v.to_string())]))
                    }
                }
            }
        };
        // A DROPPED TAIL LEAVES A DEAD SENDER. The receiver's drop closes the channel and
        // the next append prunes it.
        if !inner.tails.is_empty() {
            // the row travels with its id (#855): the flusher may remove it from RAM
            // before a slow consumer reads it. The held row itself goes, SHARED: no
            // copy per tail, and no render under this lock (the reader renders it).
            // THE WRITER NEVER WAITS (#860): a full channel marks its tail lagging, and
            // a lagging tail is sent nothing; it only widens the ids it will re-read.
            inner.tails.retain_mut(|t| {
                if t.tx.is_closed() {
                    return false;
                }
                if let Some((lo, hi)) = &mut t.missed {
                    *lo = (*lo).min(rid);
                    *hi = (*hi).max(rid);
                    return true;
                }
                match t.tx.try_send((rid, Arc::clone(&held))) {
                    Ok(()) => true,
                    Err(TrySendError::Full(_)) => {
                        t.missed = Some((rid, rid));
                        true
                    }
                    Err(TrySendError::Closed(_)) => false,
                }
            });
        }
        inner.rows.insert(rid, held);
        // after the stop a release is dropped here, under the lock the stop
        // drains `waiting` under: its settle is abandoned like the ones drained
        if let Some(r) = release.filter(|_| !inner.stopped) {
            inner.waiting.insert(rid, r);
        }
        Ok((rid, bound))
    }

    /// One row by id.
    #[must_use]
    pub fn get_one(&self, id: i64) -> Option<Row> {
        let held = self.lock().rows.get(&id).cloned()?;
        Some(held.render(id))
    }

    /// Every row still in RAM, oldest id first.
    #[must_use]
    pub fn all(&self) -> Vec<Row> {
        let held: Vec<(i64, Arc<Held>)> =
            self.lock().rows.iter().map(|(id, h)| (*id, Arc::clone(h))).collect();
        held.into_iter().map(|(id, h)| h.render(id)).collect()
    }

    /// How many rows RAM holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.lock().rows.len()
    }

    /// Whether RAM holds no row.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.lock().rows.is_empty()
    }

    /// EVERY row held, oldest first, shared (not copied): a flush renders them
    /// outside the lock while they stay readable here.
    pub(crate) fn batch(&self) -> Vec<(i64, Arc<Held>)> {
        self.lock()
            .rows
            .iter()
            .map(|(id, h)| (*id, Arc::clone(h)))
            .collect()
    }

    /// Drop the rows of `ids` (ascending; the store accepted them), under one
    /// lock. Hands back what waited for these rows, each with its row's id, in row id
    /// order.
    pub(crate) fn remove_many(&self, ids: &[i64]) -> Vec<(i64, Release)> {
        let mut released = Vec::new();
        {
            let mut inner = self.lock();
            for id in ids {
                inner.rows.remove(id);
                if let Some(r) = inner.waiting.remove(id) {
                    released.push((*id, r));
                }
            }
        }
        released
    }

    /// How many settles wait for the store.
    #[must_use]
    pub fn waiting(&self) -> usize {
        self.lock().waiting.len()
    }

    /// THE FLUSHER STOPPED FOR GOOD: every settle still waiting for the store is
    /// ABANDONED — its `done` sender is dropped, so the settle's wait ends with an
    /// error: it is never released as the success it sealed (its rows never
    /// reached the store: D1) and its caller is answered an error instead
    /// ([`crate::kernel::Kernel::abandon_settle`]). A settle that would begin to
    /// wait from now on is abandoned the same way. A restart cuts them (D2).
    /// Answers how many.
    pub(crate) fn abandon_waiting(&self) -> usize {
        let gone = {
            let mut inner = self.lock();
            inner.stopped = true;
            std::mem::take(&mut inner.waiting)
        };
        gone.len()
    }

    /// The flusher (re)started: settles may wait for the store again.
    pub(crate) fn accept_waiting(&self) {
        self.lock().stopped = false;
    }

    /// Every id still in RAM, ascending.
    #[must_use]
    pub fn ids(&self) -> Vec<i64> {
        self.lock().rows.keys().copied().collect()
    }

    /// `true` while `id` is held in RAM.
    #[must_use]
    pub fn contains(&self, id: i64) -> bool {
        self.lock().rows.contains_key(&id)
    }

    /// STAMP a call row that is still in RAM with its attempt count, at a retry.
    /// A flushed row is not edited: the store holds what was written.
    pub(crate) fn stamp_attempts(&self, id: i64, attempts: u32) {
        let mut inner = self.lock();
        let Some(held) = inner.rows.get_mut(&id) else { return };
        match &mut Arc::make_mut(held).row {
            ExecRow::Call(c) => c.attempts = attempts,
            ExecRow::Open(row) => {
                row.insert("attempts".to_string(), Value::from(attempts));
            }
            _ => {}
        }
    }

    /// STAMP a call row that is still in RAM with its outcome, at settle.
    ///
    /// BEST EFFORT IN THE STORE: a flush that took the call row before its settle
    /// (it was in flight, or is being rendered right now — the `make_mut` copy
    /// below is then dropped with the batch) leaves the store's call row without
    /// `outcome`, and the store refuses an id twice, so it is never rewritten.
    /// Nothing reads the outcome off a stored call row: the kernel's readers
    /// (`ledger_entries`, `recall_executions`, `settle_cut`, `redeliver`) take it
    /// from the settle row, which always carries it.
    pub(crate) fn stamp_outcome(&self, id: i64, outcome: Row) {
        let mut inner = self.lock();
        let Some(held) = inner.rows.get_mut(&id) else { return };
        match &mut Arc::make_mut(held).row {
            ExecRow::Call(c) => c.outcome = Some(outcome),
            ExecRow::Open(row) => {
                row.insert("outcome".to_string(), Value::Object(outcome));
            }
            _ => {}
        }
    }

    /// THE TAIL. Every row still in RAM with `id > after` in id order, then every
    /// row as it is appended. Replay then live, deduped by id. Yielding is not a
    /// message: no send, no task, no row.
    ///
    /// Registering and snapshotting happen under ONE lock acquisition: two steps
    /// would leave a window where a row lands in neither half.
    ///
    /// `kernel` is where a lagging tail re-reads the rows the flusher took out of RAM
    /// ([`Kernel::tail_rows`]).
    pub(crate) fn subscribe(&self, after: i64, kernel: Weak<Kernel>) -> RowTail {
        let mut inner = self.lock();
        let (tx, rx) = mpsc::channel(TAIL_BOUND);
        let key = inner.tail_key;
        inner.tail_key += 1;
        inner.tails.push(Tail { key, tx, missed: None });
        let replay: Vec<(i64, Arc<Held>)> = inner
            .rows
            .range((Bound::Excluded(after), Bound::Unbounded))
            .map(|(id, held)| (*id, Arc::clone(held)))
            .collect();
        RowTail {
            key,
            kernel,
            rx,
            replay: replay.into_iter(),
            catching: None,
            caught: VecDeque::new(),
            yielded: BTreeMap::new(),
            after,
        }
    }

    /// A LAGGING TAIL CATCHES UP, once it has read every row its channel holds: it is
    /// no longer lagging (the rows put from now on are sent to it again), and it is
    /// handed the ids it missed with the rows RAM holds of them, under ONE lock, so a
    /// row put meanwhile lands in exactly one of the two. `None` while the tail is not
    /// lagging, or its channel still holds rows (they were put before the missed ones).
    fn catch_up(&self, key: u64) -> Option<CatchUp> {
        let mut guard = self.lock();
        let inner = &mut *guard;
        let t = inner.tails.iter_mut().find(|t| t.key == key)?;
        if t.tx.capacity() < t.tx.max_capacity() {
            return None;
        }
        let (lo, hi) = t.missed.take()?;
        let ram = inner
            .rows
            .range(lo..=hi)
            .map(|(id, held)| (*id, Arc::clone(held)))
            .collect();
        Some(CatchUp { cursor: lo - 1, hi, ram, failed: false })
    }

    /// A CATCH-UP WHOSE STORE READ FAILED TAKES IN WHAT ITS TAIL MISSED SINCE (#860): the
    /// tail is no longer lagging, so the next row put is sent to it again — the message
    /// that wakes the reader to read again — and the ids it missed meanwhile join the
    /// catch-up (with the rows RAM holds of them), under ONE lock, so a row put meanwhile
    /// lands in exactly one of the two. Without it, a tail that lagged again during the
    /// catch-up would be sent nothing, and a reader waiting for its next row would wait
    /// for good.
    fn rejoin(&self, key: u64, c: &mut CatchUp) {
        let mut guard = self.lock();
        let inner = &mut *guard;
        let Some(t) = inner.tails.iter_mut().find(|t| t.key == key) else { return };
        let Some((lo, hi)) = t.missed.take() else { return };
        c.cursor = c.cursor.min(lo - 1);
        c.hi = c.hi.max(hi);
        for (id, held) in inner.rows.range(lo..=hi) {
            c.ram.insert(*id, Arc::clone(held));
        }
    }

    /// How many tails are registered (a dropped one is pruned at the next append).
    #[must_use]
    pub fn tail_count(&self) -> usize {
        self.lock().tails.iter().filter(|t| !t.tx.is_closed()).count()
    }

    /// Each tail's rows waiting in its channel, and whether it lags, by tail.
    #[cfg(test)]
    pub(crate) fn tail_backlog(&self) -> Vec<(usize, bool)> {
        self.lock()
            .tails
            .iter()
            .map(|t| (t.tx.max_capacity() - t.tx.capacity(), t.missed.is_some()))
            .collect()
    }
}

fn mint_locked(inner: &mut Inner) -> (i64, Option<i64>) {
    let n = inner.next_id;
    inner.next_id = n + 1;
    // THE NEXT BLOCK IS RESERVED WHILE HALF OF THE LAST IS LEFT (#1153), so the bound that
    // covers an id is on its way to the record well before any id of it is handed out:
    // a crash cannot hand the same id out twice.
    if n + ID_BLOCK / 2 >= inner.id_reserved {
        inner.id_reserved = inner.id_reserved.max(n) + ID_BLOCK;
        return (n, Some(inner.id_reserved));
    }
    (n, None)
}

/// A live subscription: the replay, then the appends.
pub struct RowTail {
    key: u64,
    /// Where a catch-up reads the rows the flusher took out of RAM.
    kernel: Weak<Kernel>,
    rx: mpsc::Receiver<(i64, Arc<Held>)>,
    replay: std::vec::IntoIter<(i64, Arc<Held>)>,
    /// A catch-up under way: what is left of the ids it missed.
    catching: Option<CatchUp>,
    /// The page of a catch-up not yielded yet, in id order.
    caught: VecDeque<(i64, Row)>,
    /// The ids yielded, as runs `first -> last` of consecutive ids, at most
    /// [`TAIL_RECENT`] runs: an id is yielded once.
    yielded: BTreeMap<i64, i64>,
    after: i64,
}

impl RowTail {
    /// The next row itself, as it was appended, replay first. The flusher may
    /// remove a row from RAM before a slow consumer asks for it by id; the held
    /// row travels with the id (shared, rendered here, by the reader), so a burst
    /// is never lost to a late read. `None` only when the store is gone.
    ///
    /// A LAGGING READER CATCHES UP (#860): once it read what its channel holds, it
    /// re-reads the rows it was not sent, in id order — from RAM, or from the store
    /// when the flusher took them out (a row read back from the store is the row the
    /// store holds: an unnamed call carries its payload's digest) — then follows the
    /// appends again. Nothing is dropped, and no writer waited for it. A store read that
    /// fails skips nothing: the catch-up stays where it was, and the next row put is
    /// the wake-up that reads it again.
    pub async fn recv_row(&mut self) -> Option<(i64, Row)> {
        loop {
            if let Some((id, held)) = self.replay.next() {
                if self.fresh(id) {
                    return Some((id, held.render(id)));
                }
                continue;
            }
            if let Some(next) = self.caught.pop_front() {
                return Some(next);
            }
            if self.catching.is_some() {
                self.read_missed().await?;
                continue;
            }
            let (id, held) = match self.rx.try_recv() {
                Ok(next) => next,
                Err(TryRecvError::Disconnected) => return None,
                Err(TryRecvError::Empty) => {
                    let missed = self.kernel.upgrade()?.rows.catch_up(self.key);
                    if missed.is_some() {
                        self.catching = missed;
                        continue;
                    }
                    // not lagging: the next row sent wakes this
                    self.rx.recv().await?
                }
            };
            if self.fresh(id) {
                return Some((id, held.render(id)));
            }
        }
    }

    /// ONE PAGE of a catch-up into [`Self::caught`]: the store's next [`TAIL_BOUND`]
    /// rows past the cursor, and the rows RAM held of the same ids (RAM's copy wins: it
    /// is the whole row). `None` when the kernel is gone.
    ///
    /// A FAILED READ SKIPS NOTHING: the cursor stays, and the reader waits for the next
    /// row put (a message, no timer) before it reads again. That row joins the catch-up
    /// (its range grows to it), so it is yielded in id order after the rows missed. A
    /// tail that lagged again meanwhile is first sent rows again ([`RowStore::rejoin`]),
    /// so that wake-up comes.
    async fn read_missed(&mut self) -> Option<()> {
        let kernel = self.kernel.upgrade()?;
        let Some(c) = self.catching.as_mut() else { return Some(()) };
        let mut q = Map::new();
        q.insert("after".to_string(), Value::from(c.cursor));
        let read = kernel.store_read_upto(q, Some(TAIL_BOUND)).await;
        drop(kernel);
        let stored = match read {
            Ok(rows) => rows,
            Err(e) => {
                if !c.failed {
                    c.failed = true;
                    crate::elog!(
                        "  [kernel] a lagging row tail could not read rows {}..={} back from the store ({e}): it reads them again at the next row put",
                        c.cursor + 1,
                        c.hi,
                    );
                }
                // lagging again: it is sent rows again, and the ids it missed join this
                // catch-up, so the next put still wakes it
                self.kernel.upgrade()?.rows.rejoin(self.key, c);
                let (id, held) = self.rx.recv().await?;
                c.hi = c.hi.max(id);
                c.ram.insert(id, held);
                return Some(());
            }
        };
        let id_of = |r: &Row| r.get("id").and_then(Value::as_i64);
        // a full page may stop short of `hi`: this page covers the ids up to its last
        let upto = match stored.iter().filter_map(id_of).max() {
            Some(last) if stored.len() >= TAIL_BOUND => last.min(c.hi),
            _ => c.hi,
        };
        let mut page: BTreeMap<i64, Row> = stored
            .into_iter()
            .filter_map(|r| id_of(&r).filter(|id| *id > c.cursor && *id <= upto).map(|id| (id, r)))
            .collect();
        let rest = c.ram.split_off(&(upto + 1));
        for (id, held) in std::mem::replace(&mut c.ram, rest) {
            page.insert(id, held.render(id));
        }
        c.cursor = upto;
        if upto >= c.hi {
            self.catching = None;
        }
        for (id, row) in page {
            if self.fresh(id) {
                self.caught.push_back((id, row));
            }
        }
        Some(())
    }

    /// Is `id` above the cursor and not yielded yet? Remembers it, in its run.
    fn fresh(&mut self, id: i64) -> bool {
        if id <= self.after {
            return false;
        }
        let below = self.yielded.range(..=id).next_back().map(|(first, last)| (*first, *last));
        if below.is_some_and(|(_, last)| last >= id) {
            return false;
        }
        let first = match below {
            Some((first, last)) if last + 1 == id => first,
            _ => id,
        };
        let last = self.yielded.remove(&(id + 1)).unwrap_or(id);
        self.yielded.insert(first, last);
        if self.yielded.len() > TAIL_RECENT {
            self.yielded.pop_first();
        }
        true
    }
}

fn now_secs() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

#[cfg(test)]
#[path = "rows/tests.rs"]
mod tests;
