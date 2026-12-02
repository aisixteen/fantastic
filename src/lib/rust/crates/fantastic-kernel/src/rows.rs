//! THE EXECUTION ROWS — the `call`, `settle`, `task`, `ack` rows the kernel mints
//! and has NOT YET FLUSHED to its memory store, id-addressed by the one counter.
//!
//! A rule-for-rule port of python's `kernel/_kernel.py` (`rows`, `rows_put`,
//! `rows_stream`, `mint_id`), which is canonical.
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
//! that bound into the root record (`next_id`), and a started kernel minting past it
//! reserves and writes the next block (`Kernel::mint_id`).

use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashSet};
use std::ops::Bound;
use std::sync::{Arc, Mutex};
use tokio::sync::{mpsc, oneshot, Notify};

use crate::agent::AgentId;

/// One execution row as a store holds it. An OPEN map, as python's row is an
/// open dict: `kind`, `verb`, `parent`, `caller`, `payload`, `outcome` and
/// whatever else the kernel writes all ride in the same shape.
pub type Row = Map<String, Value>;

/// How many ids one reservation covers — python `Kernel.ID_BLOCK`.
pub const ID_BLOCK: i64 = 1000;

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
                m.insert("payload".into(), Value::clone(&c.payload));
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
                m.insert("payload".into(), Value::clone(payload));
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

/// A SETTLE WAITING FOR THE STORE: execution `exec` is sealed, and its settle
/// (the reply, the continuation, the joiners) is released once the batch
/// holding its settle row was accepted ([`RowStore::remove_many`] hands it back).
pub(crate) struct Release {
    /// The execution.
    pub(crate) exec: i64,
    /// Told when the store accepted the rows.
    pub(crate) done: oneshot::Sender<()>,
    /// When the settle began to wait — the commit window counts from the oldest.
    pub(crate) since: tokio::time::Instant,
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
    tails: Vec<mpsc::UnboundedSender<(i64, Row)>>,
}

/// The table. ONE mutex: minting an id and inserting the row must be a single
/// atomic step — python gets that from the GIL.
pub struct RowStore {
    inner: Mutex<Inner>,
    /// Rows left RAM: producers waiting for room ([`Self::room`]) look again.
    freed: Notify,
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
            }),
            freed: Notify::new(),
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
    /// flush can take the row without it. Returns `(id, new_bound, held, first)`:
    /// `held` is how many rows RAM holds now, `first` that `release` is the only
    /// settle waiting (a commit window starts).
    pub(crate) fn put_exec(
        &self,
        agent: &AgentId,
        id: Option<i64>,
        row: ExecRow,
        release: Option<Release>,
    ) -> Result<(i64, Option<i64>, usize, bool), String> {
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
                        return Err(format!(
                            "rows_put: id must be absent or a pre-minted unused id, got {v}"
                        ))
                    }
                }
            }
        };
        // A DROPPED TAIL LEAVES A DEAD SENDER. Python removes the queue in the
        // generator's `finally`; here the receiver's drop closes the channel and
        // the next append prunes it.
        if !inner.tails.is_empty() {
            // the row travels with its id (#855): the flusher may remove it from RAM
            // before a slow consumer reads it; rendered once, only when a tail listens
            let rendered = held.render(rid);
            inner.tails.retain(|tx| tx.send((rid, rendered.clone())).is_ok());
        }
        inner.rows.insert(rid, held);
        let mut first = false;
        // after the stop a release is dropped here, under the lock the stop
        // drains `waiting` under: its settle is abandoned like the ones drained
        if let Some(r) = release.filter(|_| !inner.stopped) {
            inner.waiting.insert(rid, r);
            first = inner.waiting.len() == 1;
        }
        Ok((rid, bound, inner.rows.len(), first))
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

    /// The OLDEST `max` rows, shared (not copied): a flush renders them outside
    /// the lock while they stay readable here.
    pub(crate) fn batch(&self, max: usize) -> Vec<(i64, Arc<Held>)> {
        self.lock()
            .rows
            .iter()
            .take(max)
            .map(|(id, h)| (*id, Arc::clone(h)))
            .collect()
    }

    /// Drop the rows of `ids` (ascending; the store accepted them), under one
    /// lock, and wake the producers waiting for room. Hands back the settles that
    /// waited for these rows, in settle-row id order.
    pub(crate) fn remove_many(&self, ids: &[i64]) -> Vec<Release> {
        let mut released = Vec::new();
        {
            let mut inner = self.lock();
            for id in ids {
                inner.rows.remove(id);
                if let Some(r) = inner.waiting.remove(id) {
                    released.push(r);
                }
            }
        }
        self.freed.notify_waiters();
        released
    }

    /// When the oldest settle still waiting for the store began to wait.
    pub(crate) fn oldest_wait(&self) -> Option<tokio::time::Instant> {
        // settle rows are minted as they are put: the first waits longest
        self.lock().waiting.values().next().map(|r| r.since)
    }

    /// How many settles wait for the store.
    #[must_use]
    pub fn waiting(&self) -> usize {
        self.lock().waiting.len()
    }

    /// Wait until RAM holds fewer than `cap` rows, while `flushing` says a
    /// flusher runs to make room. `full` is told each time the wait finds the
    /// table full (the flusher's cue to write now).
    pub(crate) async fn room(&self, cap: usize, full: &Notify, flushing: impl Fn() -> bool) {
        loop {
            let freed = self.freed.notified();
            tokio::pin!(freed);
            freed.as_mut().enable();
            if self.len() < cap || !flushing() {
                return;
            }
            full.notify_one();
            freed.await;
        }
    }

    /// Wake every producer waiting for room, to look again (the flusher stopped).
    pub(crate) fn release_waiters(&self) {
        self.freed.notify_waiters();
    }

    /// THE FLUSHER STOPPED FOR GOOD: every settle still waiting for the store is
    /// ABANDONED — its `done` sender is dropped, so the settle's wait ends with an
    /// error and it is never released (its rows never reached the store, so
    /// nobody may observe it: D1), and a settle that would begin to wait from now
    /// on is abandoned the same way. A restart cuts them (D2). Answers how many.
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
    /// Registering and snapshotting happen under ONE lock acquisition: python
    /// does them in two statements and is safe under the GIL, which here would be
    /// a window where a row lands in neither half.
    #[must_use]
    pub fn subscribe(&self, after: i64) -> RowTail {
        let mut inner = self.lock();
        let (tx, rx) = mpsc::unbounded_channel();
        inner.tails.push(tx);
        let replay: Vec<(i64, Row)> = inner
            .rows
            .range((Bound::Excluded(after), Bound::Unbounded))
            .map(|(id, held)| (*id, held.render(*id)))
            .collect();
        RowTail {
            rx,
            seen: replay.iter().map(|(id, _)| *id).collect(),
            replay: replay.into_iter(),
            after,
        }
    }

    /// How many tails are registered (a dropped one is pruned at the next append).
    #[must_use]
    pub fn tail_count(&self) -> usize {
        self.lock().tails.iter().filter(|t| !t.is_closed()).count()
    }
}

fn mint_locked(inner: &mut Inner) -> (i64, Option<i64>) {
    let n = inner.next_id;
    inner.next_id = n + 1;
    if n >= inner.id_reserved {
        inner.id_reserved = n + ID_BLOCK;
        return (n, Some(inner.id_reserved));
    }
    (n, None)
}

/// A live subscription: the replay, then the appends.
pub struct RowTail {
    rx: mpsc::UnboundedReceiver<(i64, Row)>,
    replay: std::vec::IntoIter<(i64, Row)>,
    /// The REPLAY set only — an id appended live is yielded once.
    seen: HashSet<i64>,
    after: i64,
}

impl RowTail {
    /// The next row id, replay first. `None` only when the store is gone.
    pub async fn recv(&mut self) -> Option<i64> {
        self.recv_row().await.map(|(id, _)| id)
    }

    /// The next row itself, as it was appended, replay first. The flusher may
    /// remove a row from RAM before a slow consumer asks for it by id; this copy
    /// travels with the id, so a burst is never lost to a late read. `None` only
    /// when the store is gone.
    pub async fn recv_row(&mut self) -> Option<(i64, Row)> {
        if let Some(item) = self.replay.next() {
            return Some(item);
        }
        loop {
            let (id, row) = self.rx.recv().await?;
            if id <= self.after || !self.seen.insert(id) {
                continue;
            }
            return Some((id, row));
        }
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
