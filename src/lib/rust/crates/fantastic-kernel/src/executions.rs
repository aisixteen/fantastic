//! THE KERNEL'S MEMORY STORE — start, flush, read back.
//!
//! The kernel's start, flusher, execution flush and prune, ledger reads, recall,
//! dead-letter announcement, id minting and row writes.
//!
//! The kernel keeps NO conversation and writes NO tape. Its EXECUTION rows (`call`,
//! `settle`, `task`, `ack`) live in RAM ([`crate::rows::RowStore`]) until the
//! in-kernel FLUSHER writes them to the root's MEMORY STORE (`memory_store_id`) and
//! drops them; `ledger`, dead letters, `ack_deadletter` and named-call dedup read
//! the store back. `kernel_start` refuses to run without a store — no built-in
//! default. The kernel knows nothing about stores beyond their verbs (`read`,
//! `append`, `prune`): a store is an ordinary agent, whose handler the kernel
//! runs as BOOKKEEPING ([`Kernel::bookkeeping`]) — no gate, no call row.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use fantastic_bundle::quote_str;
use serde_json::{json, Map, Value};

use crate::agent::AgentId;
use crate::kernel::Kernel;
use crate::outcome::{Item, Outcome, Status};
use crate::rows::{ExecRow, Row};
use crate::tasks::TaskId;

/// How long a REFUSED batch waits before the flusher tries it again: a retry
/// backoff on a failing store, never a delay of a write that would succeed.
const RETRY_AFTER_REFUSAL: std::time::Duration = std::time::Duration::from_millis(150);

/// Rows per store page when the kernel reads its own key back.
const READ_PAGE: i64 = 1000;

/// How many of the newest stored calls the ledger and a restart's settling read ([`Kernel::ledger_window`]).
const LEDGER_WINDOW: usize = 10_000;

/// What a row event carries of an EXECUTION row besides its id and kind — never a
/// payload or an outcome: `parent` (the task, or the settled execution), `caller`
/// (who made a call / an ack; null = the operator), `settled` (the agent a settle
/// closes). Every [`Kernel::rows_put`] announces `{agent_id, kind: "row", row:
/// {id, kind, …}}` on the state stream, so a reader fetches rows
/// only when told; like every state event, never from inside the kernel's own
/// ledger flush, so an idle kernel publishes nothing.

#[derive(Default)]
struct Inner {
    /// THE MEMORY STORE the kernel writes its execution rows to — the root
    /// record's `memory_store_id`, resolved by `start`. `None` ⇒ not started:
    /// rows stay in RAM.
    store_id: Option<AgentId>,
    started: bool,
    flusher_task: Option<TaskId>,
    /// How many `call` rows the store holds for the kernel (read by `start`, counted
    /// as flushed, re-read at every prune) — what the retention window is measured against.
    stored_calls: usize,
    /// The calls the previous process left in flight, settled as dead letters by
    /// `start` (`settle_cut`): each still to be told to its caller and
    /// its target (the flags), which take them with `Kernel::take_cut`.
    cut: Vec<(CutCall, bool, bool)>,
    /// THE REPLACEMENT SETTLE ROWS not stored yet (#1153): put for a settle row the
    /// store refused on its own. One that is refused too is not replaced again.
    replaced: HashSet<i64>,
    /// THE EXECUTIONS WHOSE RECORD IS LOST AND TOLD (#1267): a settle row and its
    /// replacement were both refused, after the dead letter was announced. A recall that
    /// settles one as outcome unknown later does not announce it again.
    lost_told: HashSet<i64>,
    /// THE NAMED CALL ROWS REFUSED TWICE WHILE THEIR EXECUTION RAN (#1267): execution →
    /// its attempts. Not lost nor told yet: its settle does that, with its real outcome
    /// ([`Kernel::lost_at_settle`]).
    lost_pending: HashMap<i64, u32>,
    /// THE ID BOUND KNOWN WRITTEN (#1153): the root's records were flushed while the
    /// reserved bound was this. A row of an id at or past it is not stored before the
    /// flusher writes the bound again ([`Kernel::secure_bound`]).
    durable_bound: i64,
}

/// What a dead letter cut by a restart says: OUTCOME UNKNOWN. The process that ran
/// the call was killed before its settle was stored; the call may have run (its
/// reply may even have been delivered), and its result is not stored.
#[must_use]
pub fn cut_by_restart() -> String {
    crate::refusal::text("cut_by_restart", &[])
}

/// THE DEAD LETTER OF EXECUTION `exec` WHOSE ROW THE STORE REFUSED (#1153): `failed`,
/// the store's refusal, the execution's pid (#1267).
fn store_refused(exec: i64) -> Outcome {
    Outcome::new(
        Some(TaskId(exec)),
        Status::Failed,
        json!({"reason": crate::refusal::STORE_REFUSED}),
    )
}

/// A CALL CUT BY A RESTART: its `call` row is in the store and no `settle` row is,
/// so the previous process stopped before its result was stored. `start` settles it
/// `failed` with [`cut_by_restart`] — outcome unknown, never `cancelled`: the store
/// cannot tell a call whose reply was delivered from one cut mid-run, and either may
/// have run (#1153). A dead letter, announced like any; the agents it concerns read
/// it once with [`Kernel::take_cut`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CutCall {
    /// The execution id: the pid its reply tag and the dead letter carry.
    pub id: i64,
    /// The agent it was sent to.
    pub target: String,
    /// Who sent it (`None` = the operator).
    pub caller: Option<String>,
    /// Its verb (the payload's `type`).
    pub verb: Option<String>,
    /// The task it was made in, by that task's name (`spawn_task`'s verb); `None`
    /// when it was made inside a dispatch, not in a task its caller spawned.
    pub task: Option<String>,
}

/// An `on_deadletter` event ready to announce ([`Kernel::deadletter`]).
pub(crate) struct Deadletter {
    entry: Map<String, Value>,
    /// The originating caller, who announces it (`None`: the root does).
    caller: Option<AgentId>,
}

/// The kernel's flusher state. One per kernel.
pub struct ExecState {
    inner: std::sync::Mutex<Inner>,
    /// A row was put.
    wake: tokio::sync::Notify,
    /// A flush landed ([`Kernel::store_takes_rows`]).
    landed: tokio::sync::Notify,
    lock: tokio::sync::Mutex<()>,
}

impl Default for ExecState {
    fn default() -> Self {
        Self {
            inner: std::sync::Mutex::new(Inner::default()),
            wake: tokio::sync::Notify::new(),
            landed: tokio::sync::Notify::new(),
            lock: tokio::sync::Mutex::new(()),
        }
    }
}

impl ExecState {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().expect("exec state poisoned")
    }
}

/// A refusal-shaped raise — dispatch records an exception out of a verb
/// as `{"error": "<Class>: <message>", "raised": true}` and settles it `failed`.
pub(crate) fn raised(class: &str, message: &str) -> Value {
    json!({
        "error": crate::refusal::text("raised", &[("class", class), ("message", message)]),
        "raised": true,
    })
}

fn status_of(row: &Row) -> Option<&str> {
    row.get("outcome")
        .and_then(Value::as_object)
        .and_then(|o| o.get("status"))
        .and_then(Value::as_str)
}

fn kind_of(row: &Row) -> Option<&str> {
    row.get("kind").and_then(Value::as_str)
}

impl Kernel {
    /// The next message id. The ONLY allocator in the kernel: a call, a forked
    /// task, a conversation row, a checkpoint all take their id here, so one
    /// number names one thing everywhere (`ps`, `cancel`, a reply tag, a store
    /// row). Reserves a new block in the root record when the old one is spent —
    /// once the kernel is STARTED (before that the bound lives in memory only).
    pub fn mint_id(&self) -> i64 {
        let (n, bound) = self.rows.mint();
        self.persist_bound(bound);
        n
    }

    fn persist_bound(&self, bound: Option<i64>) {
        let Some(bound) = bound else { return };
        if !self.started() {
            return;
        }
        if let Some(root) = self.root() {
            let mut patch = Map::new();
            patch.insert("next_id".to_string(), Value::from(bound));
            // Inside the silent flush (`STATE_QUIET`) the reservation
            // publishes nothing, like everything else the flush does; the root
            // loader's writer is told directly, so the bound still lands — its own
            // call and settle ids are minted here too, and a bound that never
            // landed would hand the same ids out again after a crash.
            self.update(&root.id, patch);
            if crate::send::state_quiet() {
                self.mark_record_dirty(&root.id);
            }
            // the flusher writes the new bound now, not at the record writer's debounce
            // (#1153): a row of the new block is not stored before it is written
            self.exec.wake.notify_one();
        }
    }

    /// THE RESERVED ID BOUND IS WRITTEN BEFORE A ROW PAST THE LAST WRITTEN ONE IS STORED
    /// (#1153). Run by the flush, ahead of its batches: when a new block was reserved
    /// since the bound was last written, the root's pending records are flushed now (not
    /// at the record writer's debounce), so a kill never lets an id the store holds be
    /// handed out again. The bound is marked saved only when the root's write LANDED:
    /// a write the store refused, or one cut by the limit, is an error here, and the
    /// record writer queues the root again (it is cancel-safe), so the next try writes
    /// it. The bound the flush covers, or why it was not written (the flush then
    /// stores nothing, and the flusher retries).
    ///
    /// ONLY THE ROOT'S WRITE GATES THE BOUND: another record that did not land (a folder
    /// its store refuses) is said in the log and queued again by the record writer, and
    /// the rows are stored all the same.
    ///
    /// THE BOUND MARKED IS THE ROOT'S OWN `next_id`: a mint reserves a block under the rows
    /// lock and puts it on the root just after, so a flush running between the two would
    /// find the root clean and mark a bound the root does not hold. The root's value (never
    /// above the reserved one) is what its write carries.
    ///
    /// THE BOUND MARKED IS THE ONE THE ROOT'S LANDED WRITE CARRIED: `update` changes the meta
    /// before it queues the root's write, so a flush between the two finds the new value
    /// and nothing queued. The record writer keeps the `next_id` each landed write carried
    /// (read before the write), and that is what is marked; a later value is written by the
    /// next flush.
    ///
    /// THE ROOT'S STORE NOT THERE, NO BOUND: when the store its `store_id` names is not live
    /// (it was skipped at the load, say) nothing writes the bound, so no row past it is
    /// stored. A root that names none keeps its record in RAM, and its bound with it.
    async fn secure_bound(self: &Arc<Self>) -> Result<i64, Value> {
        let reserved = self.rows.id_reserved();
        let Some(root) = self.root() else {
            return Ok(reserved);
        };
        let on_root = root
            .meta
            .read()
            .expect("meta poisoned")
            .get("next_id")
            .and_then(Value::as_i64);
        let bound = on_root.map_or(reserved, |b| b.min(reserved));
        if bound <= self.exec.lock().durable_bound {
            return Ok(bound);
        }
        // the record writer landed it already: nothing to wait for (#1420)
        if !self.storage.is_in_memory()
            && self
                .record_landed_next_id(&root.id)
                .is_some_and(|l| l >= bound)
        {
            self.exec.lock().durable_bound = bound;
            return Ok(bound);
        }
        let named = root
            .meta
            .read()
            .expect("meta poisoned")
            .get("store_id")
            .is_some_and(Value::is_string);
        if named && !self.storage.is_in_memory() && crate::persistence::find_store(self).is_none() {
            return Err(Value::from(crate::refusal::text(
                "executions.no_record_store",
                &[],
            )));
        }
        if let Some(bundle) = root
            .handler_module
            .as_deref()
            .and_then(|hm| self.bundles.get(hm))
        {
            let write = crate::send::with_shutdown(bundle.flush_pending(&root.id, self));
            match Self::bounded(crate::send::FLUSH_WRITE.scope(true, write)).await {
                Some(Ok(())) => {}
                Some(Err(e)) if self.record_write_failed(&root.id) => {
                    crate::elog!("  [kernel] the reserved id bound was not written: {e}");
                    return Err(Value::from(e.to_string()));
                }
                Some(Err(e)) => {
                    crate::elog!("  [kernel] the reserved id bound was written; {e}");
                }
                None => {
                    crate::elog!(
                        "  [kernel] the reserved id bound was not written in {} s",
                        crate::kernel::FLUSH_STEP_TIMEOUT
                    );
                    return Err(Value::from(crate::refusal::TIMEOUT));
                }
            }
        }
        let landed = if self.storage.is_in_memory() {
            None
        } else {
            self.record_landed_next_id(&root.id)
        };
        let bound = landed.map_or(bound, |l| l.min(bound));
        let mut st = self.exec.lock();
        st.durable_bound = st.durable_bound.max(bound);
        Ok(bound)
    }

    /// Append one EXECUTION row (`agent` = the agent it is about); mint its id
    /// when absent, accept a PRE-MINTED unused one, refuse anything else — the
    /// kernel is the only allocator. Bookkeeping from above, never gated. Wakes
    /// the flusher. Returns the id.
    pub fn rows_put(&self, agent: &AgentId, row: Row) -> Result<i64, String> {
        self.rows_put_exec(agent, None, ExecRow::Open(row))
    }

    /// THE ROW TAIL ([`crate::rows::RowStore::subscribe`]): every execution row still in
    /// RAM with `id > after`, then every row as it is put. A reader that falls behind
    /// catches up from RAM or this kernel's store ([`crate::rows::RowTail::recv_row`]).
    #[must_use]
    pub fn tail_rows(self: &Arc<Self>, after: i64) -> crate::rows::RowTail {
        self.rows.subscribe(after, Arc::downgrade(self))
    }

    /// [`Self::rows_put`] of a typed row (`id`: its pre-minted id). Never waits: the
    /// row is in RAM when this returns, and the flusher (woken here) stores it in the
    /// background. Nothing waits for the store (#1153).
    pub(crate) fn rows_put_exec(
        &self,
        agent: &AgentId,
        id: Option<i64>,
        row: ExecRow,
    ) -> Result<i64, String> {
        // the row event is built only when a tap would read it
        let digest = self.state_wanted().then(|| row.digest());
        let (rid, bound) = self.rows.put_exec(agent, id, row)?;
        self.persist_bound(bound);
        self.exec.wake.notify_one();
        if let Some(mut digest) = digest {
            digest.insert("id".into(), Value::from(rid));
            let mut ev = Map::new();
            ev.insert("agent_id".into(), Value::from(agent.as_str()));
            ev.insert("kind".into(), Value::from("row"));
            ev.insert("row".into(), Value::Object(digest));
            self.publish_state(Value::Object(ev));
        }
        Ok(rid)
    }

    /// RELEASE a sealed execution: its outcome may be seen from now on, and every
    /// joiner waiting for it is handed it ([`crate::ledger::Ledger::release`]).
    pub(crate) fn release_settle(&self, exec: i64) {
        if let Some((out, joiners)) = self.ledger.release(exec) {
            for j in joiners {
                j(Outcome::clone(&out));
            }
        }
    }

    /// Has `kernel_start` run?
    #[must_use]
    pub fn started(&self) -> bool {
        self.exec.lock().started
    }

    /// The memory store the kernel flushes into, once started.
    #[must_use]
    pub fn store_id(&self) -> Option<AgentId> {
        self.exec.lock().store_id.clone()
    }

    /// Name `store` as the memory store without starting: no flusher runs
    /// (`test_support::use_memory_store`).
    pub(crate) fn use_store(&self, store: &AgentId) {
        self.exec.lock().store_id = Some(store.clone());
    }

    /// Set `ledger_cap` — the RAM ring AND the store-side prune window. `None` =
    /// unbounded (the operator's explicit choice).
    pub fn set_ledger_cap(&self, cap: Option<usize>) {
        self.ledger.set_cap(cap);
    }

    /// The live agent `id` names, for a bookkeeping call — `None` once it left
    /// the tree.
    fn live(&self, id: &AgentId) -> Option<Arc<crate::agent::Agent>> {
        self.agents.get(id).map(|e| Arc::clone(&e))
    }

    /// THE START SEQUENCE — the `kernel_start` verb, and what the daemon runs.
    ///
    /// 1. The root record must name `memory_store_id`. None ⇒ FAIL LOUD: the
    ///    kernel keeps its execution rows (the ledger, dead letters, named-call
    ///    dedup) in a memory store and does not start without one. No built-in
    ///    default.
    /// 2. Boot the root (it mints the guid every store key carries), then THAT
    ///    store — before anyone who might call it.
    /// 3. The store must serve the operator (the kernel writes as `kernel`) —
    ///    probed now, refused now, never discovered on the first flush.
    /// 4. Start flushing: every execution row minted so far and from now on is
    ///    written into the store and leaves RAM. A call the previous process left
    ///    in flight (a `call` row with no `settle`) settles as a dead letter now
    ///    (`settle_cut`).
    /// 5. `boot_all`: boot every other agent in registration order (AI agents
    ///    boot lazily — they read their own store on their first pass), each
    ///    as ITSELF ([`Kernel::announce`]): a loaded agent is never the operator.
    ///
    /// Idempotent: a second call reports the store it is already writing to.
    pub async fn start(self: &Arc<Self>, boot_all: bool) -> Value {
        {
            let st = self.exec.lock();
            if st.started {
                return json!({"started": true, "already": true, "store": st.store_id.as_ref().map(|s| s.0.clone())});
            }
        }
        let Some(root) = self.root() else {
            return json!({"error": crate::refusal::text("kernel.no_root", &[])});
        };
        let sid = root
            .meta
            .read()
            .expect("meta poisoned")
            .get("memory_store_id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let Some(sid) = sid else {
            let mut r = crate::refusal::refusal(
                crate::refusal::MISSING_ARG,
                crate::refusal::text("kernel_start.no_store", &[]),
            );
            crate::refusal::with(
                &mut r,
                "hint",
                Value::String(crate::refusal::text(
                    "kernel_start.no_store.hint",
                    &[("root", &root.id.to_string())],
                )),
            );
            crate::refusal::with(&mut r, "arg", json!("memory_store_id"));
            return r;
        };
        let Some(store) = self
            .agents
            .get(&AgentId::from(sid.as_str()))
            .map(|e| Arc::clone(&e))
        else {
            // The plain answer on purpose (#1292): the memory store is kernel
            // configuration, not an id an agent named, so no agent's reach applies.
            let mut r = crate::refusal::unknown_agent(&sid);
            crate::refusal::with(
                &mut r,
                "hint",
                json!(crate::refusal::text("executions.store_names_no_agent", &[])),
            );
            return r;
        };
        let mut booted: Vec<String> = Vec::new();
        // Once loaded, a bundle is an agent like any other: the root and its store
        // boot as THEMSELVES, as every other agent does (step 5). The kernel's own
        // rows go through kernel bookkeeping (the probe below, the flusher), never
        // through a boot origin.
        for a in [&root, &store] {
            let Some(out) = self.announce(a, json!({"type": "boot"})).await else {
                continue;
            };
            if out.status != Status::Completed {
                return crate::refusal::refusal(
                    crate::refusal::UNHANDLED,
                    crate::refusal::text(
                        "kernel_start.boot_failed",
                        &[
                            ("id", &quote_str(&a.id.0)),
                            ("status", out.status.as_str()),
                            ("result", &out.result.to_string()),
                        ],
                    ),
                );
            }
            booted.push(a.id.0.clone());
        }
        let probe = self
            .bookkeeping(
                &store,
                json!({"type": "read", "kinds": ["call"], "limit": 1}),
                None,
            )
            .await
            .result;
        if let Some(err) = crate::refusal::error_text(&probe) {
            let hint = probe
                .get("hint")
                .and_then(Value::as_str)
                .filter(|h| !h.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| {
                    crate::refusal::text(
                        "kernel_start.store_refuses.hint",
                        &[("store", &store.id.to_string())],
                    )
                });
            return crate::refusal::refusal_hint(
                crate::refusal::UNAUTHORIZED,
                crate::refusal::text(
                    "kernel_start.store_refuses",
                    &[("store", &quote_str(&store.id.0)), ("err", &err)],
                ),
                hint,
            );
        }
        // The reserved id bound goes to the loader now (the root is booted, so its
        // record writer is listening): a crash from here on skips ids, never reuses.
        {
            let mut patch = Map::new();
            patch.insert("next_id".to_string(), Value::from(self.rows.id_reserved()));
            self.update(&root.id, patch);
        }
        // THE BLOCK IS ON DISK BEFORE ANY ROW OF IT IS STORED (#1153): the flusher starts
        // below, so a kill right after the start finds the bound written, and the next
        // boot never hands out an id the store holds.
        // a bound not written is said in the log; the start goes on
        let _ = self.secure_bound().await;
        {
            let mut st = self.exec.lock();
            st.store_id = Some(store.id.clone());
            // the window counts the calls of the processes before this one too
            st.stored_calls = probe
                .get("total")
                .and_then(Value::as_u64)
                .and_then(|n| usize::try_from(n).ok())
                .unwrap_or(0);
            st.started = true;
        }
        // a block reserved since the bound went to the root (a reservation before the start
        // puts nothing on the root) goes to it now, so its rows are not held for good
        let reserved = self.rows.id_reserved();
        let on_root = root
            .meta
            .read()
            .expect("meta poisoned")
            .get("next_id")
            .and_then(Value::as_i64);
        if on_root.is_none_or(|b| b < reserved) {
            self.persist_bound(Some(reserved));
        }
        let k = Arc::clone(self);
        let tid = self.spawn_keepalive_task(&root.id, "flush_executions", async move {
            k.flusher().await;
        });
        self.exec.lock().flusher_task = Some(tid);
        self.exec.wake.notify_one();
        // WHAT THE PREVIOUS PROCESS LEFT IN FLIGHT becomes a dead letter now, before
        // anyone boots: the agents read what concerns them while they boot.
        self.settle_cut().await;
        if boot_all {
            for id in self.agent_ids() {
                if id == root.id || id == store.id {
                    continue;
                }
                let Some(a) = self.live(&id) else { continue };
                let Some(out) = self.announce(&a, json!({"type": "boot"})).await else {
                    continue;
                };
                if out.status == Status::Completed {
                    booted.push(id.0.clone());
                } else {
                    crate::elog!(
                        "  [kernel] boot {}: {} {}",
                        quote_str(&id.0),
                        out.status.as_str(),
                        out.result
                    );
                }
            }
        }
        // SETTLES NOT YET DELIVERED — the cut calls above, and any a stopped
        // process flushed before its delivery ran — go to their receivers once,
        // now that the receivers are up.
        self.redeliver().await;
        json!({"started": true, "store": store.id.0, "booted": booted})
    }

    /// THE MEMORY STORE TAKES ROWS: `true` once the flusher's next write lands, whenever that
    /// is, so a row the store refused may be written again. `false` at once when no flusher
    /// runs (a kernel not started, or stopping).
    pub async fn store_takes_rows(&self) -> bool {
        if !self.started() || self.draining() {
            return false;
        }
        let landed = self.exec.landed.notified();
        tokio::pin!(landed);
        landed.as_mut().enable();
        self.exec.wake.notify_one();
        landed.await;
        true
    }

    /// The flush loop: wake on a new row and write what is held, at once, in
    /// bounded batches. ONE write is in flight; rows put meanwhile (their wake is
    /// kept) go in the next batch, which starts the moment this one ends. No timer
    /// is on the way of a write that succeeds, and no producer ever waits: the
    /// queue is unbounded. A refused write is retried after
    /// [`RETRY_AFTER_REFUSAL`] while rows are held: they never leave RAM unwritten,
    /// and no call waits for them (#1153).
    ///
    /// A REFUSAL STALLS, said once per episode: the first refused write is
    /// logged as a stall (its rows stay in RAM; no call waits), the retries are silent, and the write that lands again says how
    /// long the stall lasted.
    async fn flusher(self: Arc<Self>) {
        let mut stalled: Option<(tokio::time::Instant, u64)> = None;
        loop {
            self.exec.wake.notified().await;
            loop {
                if stalled.is_some() {
                    tokio::time::sleep(RETRY_AFTER_REFUSAL).await;
                }
                let out = self.flush_held().await;
                if out.get("error").is_none() {
                    self.exec.landed.notify_waiters();
                }
                match (out.get("error"), stalled.as_mut()) {
                    (Some(e), None) => {
                        crate::elog!(
                            "  [kernel] STALL: the store {} refuses the execution rows ({e}); they stay in RAM, retried every {} ms",
                            self.store_id().map_or_else(String::new, |s| quote_str(&s.0)),
                            RETRY_AFTER_REFUSAL.as_millis(),
                        );
                        stalled = Some((tokio::time::Instant::now(), 1));
                    }
                    (Some(_), Some((_, tries))) => *tries += 1,
                    (None, Some((since, tries))) => {
                        crate::elog!(
                            "  [kernel] the store accepts the execution rows again, after {} ms and {} refused write(s)",
                            since.elapsed().as_millis(),
                            tries,
                        );
                        stalled = None;
                    }
                    (None, None) => {}
                }
                if stalled.is_none() || self.rows.is_empty() {
                    break;
                }
            }
            // the store takes writes: the records whose last write did not land go again
            if stalled.is_none() {
                self.retry_records();
            }
        }
    }

    /// Write every execution row still in RAM to the memory store, as ONE batch
    /// on success the rows leave RAM and a
    /// settled execution whose settle row landed leaves the ledger (the store is
    /// its record now). All or nothing: a refused batch stays in RAM for the next
    /// flush, and the refusal is said on stderr.
    ///
    /// The write is KERNEL BOOKKEEPING ([`Kernel::bookkeeping`]): the kernel runs
    /// the store's `append` directly — not a send, so the flush mints no call or
    /// settle row of its own, and mints no row of its own either.
    pub async fn flush_executions(self: &Arc<Self>) -> Value {
        let out = self.flush_held().await;
        if let Some(e) = out.get("error") {
            crate::elog!(
                "  [kernel] flush of the execution rows to {} failed: {e}",
                self.store_id()
                    .map_or_else(String::new, |s| quote_str(&s.0)),
            );
        }
        out
    }

    /// [`Self::flush_executions`], saying nothing: the flusher says a refusal
    /// once per stall.
    async fn flush_held(self: &Arc<Self>) -> Value {
        let Some(store_id) = self.store_id() else {
            return json!({"flushed": 0});
        };
        let Some(store) = self.live(&store_id) else {
            // The plain answer on purpose (#1292): kernel bookkeeping, no agent asked.
            return json!({
                "flushed": 0,
                "error": crate::refusal::unknown_agent(store_id.as_str()),
            });
        };
        // what is held NOW, in ONE batch: rows put while this runs go to the next
        // flush, so a flush ends however busy the kernel is
        let upto = self.rows.next_id();
        let on_disk = self.started() && !self.storage.is_in_memory();
        let (mut flushed, mut pruned) = (0, 0);
        // A ROW UNDER THE WRITTEN BOUND WAITS FOR NO RECORD (#1420): the next block is
        // reserved while half of the last is left, and the record writer, woken then, writes
        // it meanwhile. The bound's write is waited for only by a row past the one on disk.
        if on_disk {
            let durable = self.exec.lock().durable_bound;
            if let Err(e) = self
                .flush_below(&store, upto.min(durable), &mut flushed, &mut pruned)
                .await
            {
                return json!({"flushed": flushed, "error": e});
            }
            if upto <= durable {
                return json!({"flushed": flushed, "pruned": pruned});
            }
        }
        let bound = match self.secure_bound().await {
            Ok(b) => b,
            Err(e) => return json!({"flushed": flushed, "error": e}),
        };
        // ONLY ROWS UNDER THE WRITTEN BOUND ARE STORED (#1153): a row of a block the root
        // does not hold on disk yet stays held until a later flush writes the block
        let upto = if on_disk { upto.min(bound) } else { upto };
        if let Err(e) = self
            .flush_below(&store, upto, &mut flushed, &mut pruned)
            .await
        {
            return json!({"flushed": flushed, "error": e});
        }
        json!({"flushed": flushed, "pruned": pruned})
    }

    /// Every row held below `upto`, stored batch by batch; what went is added to `flushed`
    /// and `pruned`, also when a later batch is refused.
    async fn flush_below(
        self: &Arc<Self>,
        store: &Arc<crate::agent::Agent>,
        upto: i64,
        flushed: &mut usize,
        pruned: &mut usize,
    ) -> Result<(), Value> {
        while let Some((n, p)) = self.flush_batch(store, upto).await? {
            *flushed += n;
            *pruned += p;
        }
        Ok(())
    }

    /// ONE BATCH of [`Self::flush_executions`]: every row held below `upto`, each
    /// rendered once into the `append`. A flush mints no row of its own.
    /// `(rows, pruned)`, `None` when nothing is held below `upto`, or the store's
    /// refusal.
    ///
    /// A ROW THE STORE ALREADY HOLDS IS WRITTEN (#860 8.4). A write that landed
    /// though its answer did not (cut, timed out) leaves rows in RAM that the store
    /// holds, and every later `append` of them is refused for good (an id twice):
    /// the flusher would retry forever and every row behind them would stay in RAM. So a refused batch asks the store which of its rows it
    /// holds; those leave RAM as written, and the rest go in the next batch. A batch the
    /// store refuses and holds none of is retried once, then written row by row. A row
    /// refused while a LATER row is taken was refused on its own: it is DEAD-LETTERED (logged,
    /// and it leaves RAM; nothing waits for it, its call acted and settled already). The rows refused after the last
    /// one taken stay held, as do all when the store takes none (a store down or full part
    /// way through): the flusher retries them, and a row that lands after them shows which
    /// was refused on its own.
    async fn flush_batch(
        self: &Arc<Self>,
        store: &Arc<crate::agent::Agent>,
        upto: i64,
    ) -> Result<Option<(usize, usize)>, Value> {
        let guard = self.exec.lock.lock().await;
        let mut held = self.rows.batch();
        held.retain(|(id, _)| *id < upto);
        if held.is_empty() {
            return Ok(None);
        }
        // each row's id, whether it is a call, and what its settle closes
        let mut rows: Vec<(i64, bool, Option<i64>)> = held
            .iter()
            .map(|(id, h)| (*id, h.row().is_call(), h.row().settles()))
            .collect();
        // THE RENDERED BATCH GOES TO THE STORE, NOTHING KEEPS A COPY (#1153): each
        // write renders it and hands it over, so once the store took it no rendered
        // row is left with the flush, and a retry renders again from the held rows
        let render = |held: &[(i64, Arc<crate::rows::Held>)]| -> Vec<Value> {
            held.iter()
                .map(|(id, h)| Value::Object(h.render_stored(*id)))
                .collect()
        };
        let mut dead: HashSet<i64> = HashSet::new();
        // a refused settle row's id: (its execution, the agent it settled, its attempts)
        let mut refused_settles: HashMap<i64, (i64, Option<String>, u32)> = HashMap::new();
        // a named call row refused twice: its execution, and its attempts
        let mut refused_calls: HashMap<i64, u32> = HashMap::new();
        if let Err(first) = self.append_rows(store, render(&held)).await {
            let all: Vec<i64> = rows.iter().map(|r| r.0).collect();
            let there = self.held_by_store(&all).await;
            if !there.is_empty() {
                crate::elog!(
                    "  [kernel] the store {} already holds {} of the {} execution rows it refused: written",
                    quote_str(&store.id.0),
                    there.len(),
                    all.len(),
                );
                rows.retain(|r| there.contains(&r.0));
            } else if self.append_rows(store, render(&held)).await.is_err() {
                // RETRIED, STILL REFUSED (#860): the rows go one by one. A store that takes
                // none is down, and the rows stay held (a stall); a row it refuses while it
                // takes a LATER one was refused ON ITS OWN, and only it is dead-lettered with
                // a line in the log: the kernel goes on. What it refuses after the last row it
                // takes (a store that fills up part way) stays held for the next flush.
                if rows.len() < 2 {
                    return Err(first);
                }
                let mut refused: Vec<(i64, Value)> = Vec::new();
                let mut kept = Vec::with_capacity(rows.len());
                for (row, (id, h)) in rows.iter().zip(&held) {
                    let one = h.render_stored(*id);
                    match self
                        .append_rows(store, vec![Value::Object(one.clone())])
                        .await
                    {
                        Ok(()) => kept.push(*row),
                        Err(e) => {
                            // A NAMED CALL ROW REFUSED ON ITS OWN (#1267) is tried once more,
                            // the same id with its payload shrunk to its digest (as an unnamed
                            // call is stored): the row is what a recall by name finds. Refused
                            // too, its record is lost (below).
                            if row.1 && one.contains_key("name") {
                                let mut small = one.clone();
                                if let Some(p) = one.get("payload") {
                                    small.insert(
                                        "payload".to_string(),
                                        crate::ledger::stored_payload(p, false, false),
                                    );
                                }
                                if self
                                    .append_rows(store, vec![Value::Object(small)])
                                    .await
                                    .is_ok()
                                {
                                    kept.push(*row);
                                    continue;
                                }
                                let attempts = one
                                    .get("attempts")
                                    .and_then(Value::as_u64)
                                    .map_or(1, |a| u32::try_from(a).unwrap_or(u32::MAX));
                                refused_calls.insert(row.0, attempts);
                            }
                            // what a refused settle row's replacement needs of it
                            if let Some(exec) = row.2 {
                                let settled = one
                                    .get("settled")
                                    .and_then(Value::as_str)
                                    .map(str::to_string);
                                let attempts = one
                                    .get("attempts")
                                    .and_then(Value::as_u64)
                                    .map_or(1, |a| u32::try_from(a).unwrap_or(u32::MAX));
                                refused_settles.insert(row.0, (exec, settled, attempts));
                            }
                            refused.push((row.0, e));
                        }
                    }
                }
                let Some(last) = kept.last().map(|k| k.0) else {
                    return Err(first);
                };
                refused.retain(|(id, _)| *id < last);
                // THE STORE MAY HAVE TAKEN ROWS AGAIN ONLY PART WAY (space came back): a row
                // refused before one it took is tried once more, now that it takes them
                let mut alone: Vec<(i64, Value)> = Vec::new();
                for (id, e) in refused {
                    let row: Vec<_> = held.iter().filter(|(h, _)| *h == id).cloned().collect();
                    if self.append_rows(store, render(&row)).await.is_ok() {
                        kept.extend(rows.iter().filter(|r| r.0 == id).copied());
                    } else {
                        alone.push((id, e));
                    }
                }
                for (id, e) in &alone {
                    crate::elog!(
                        "  [kernel] the store {} refuses execution row {id} on its own ({e}): dead-lettered, the kernel goes on",
                        quote_str(&store.id.0),
                    );
                    dead.insert(*id);
                }
                // the dead-lettered rows leave RAM with the written ones
                rows.retain(|r| dead.contains(&r.0) || kept.iter().any(|k| k.0 == r.0));
            }
        }
        // the flush lets go of the held rows BEFORE they leave RAM: when the table no
        // longer holds a row, neither does the flush
        drop(held);
        let (mut calls, mut ids, mut settled) = (0, Vec::with_capacity(rows.len()), Vec::new());
        for (id, call, settles) in rows {
            let stored = !dead.contains(&id);
            calls += usize::from(call && stored);
            ids.push(id);
            if stored {
                settled.extend(settles);
            }
        }
        // A SETTLE ROW REFUSED ON ITS OWN IS ONE DEAD LETTER (#1153): a small settle row
        // takes its place (`failed`, the store refused the record), so the store, `ledger`,
        // `ack_deadletter`, a restart and a recall by name all read the same dead letter, and
        // the execution is announced once (`on_deadletter`, with its attempts). A replacement
        // refused too is not replaced again: its execution leaves the ledger, and a restart or
        // a recall by name settles the call with no settle row as outcome unknown, told no
        // second time in this process (#1267). An unnamed CALL row refused on its own is said
        // in the log only: its settle lands, and its outcome is the real one.
        let mut announce: Vec<Deadletter> = Vec::new();
        let mut lost: Vec<i64> = Vec::new();
        let mut told: HashSet<i64> = HashSet::new();
        for (row, (exec, settled_by, attempts)) in refused_settles
            .into_iter()
            .filter(|(id, _)| dead.contains(id))
        {
            let again = self.exec.lock().replaced.remove(&row);
            if again {
                crate::elog!("  [kernel] the replacement settle row {row} of execution {exec} was refused too: the call has no settle row");
                self.exec.lock().lost_told.insert(exec);
                lost.push(exec);
                continue;
            }
            // a record lost and told already (#1267): a settle put for it later (a recall's
            // outcome unknown) refused on its own is not replaced nor announced again
            if self.exec.lock().lost_told.contains(&exec) {
                lost.push(exec);
                continue;
            }
            if !told.insert(exec) {
                continue;
            }
            match self.replace_settle(exec, settled_by, attempts) {
                Some(rid) => {
                    self.exec.lock().replaced.insert(rid);
                }
                None => {
                    self.exec.lock().lost_told.insert(exec);
                    lost.push(exec);
                }
            }
            announce.push(self.deadletter(exec, &store_refused(exec), attempts));
        }
        // A NAMED CALL ROW REFUSED TWICE (#1267): no recall can find the execution by its
        // name, so it is a dead letter (`failed`, the store refused the record), announced
        // once, and the ledger keeps it with its name for this process: a resend gets that
        // dead letter and never runs the call again. AN EXECUTION STILL RUNNING is neither
        // lost nor told here: its settle does both, and the ledger keeps its real outcome
        // ([`Self::lost_at_settle`]). With no ledger row held, nothing guards a resend: said
        // in the log, and no dead letter is announced as if it did.
        for (exec, attempts) in refused_calls
            .into_iter()
            .filter(|(id, _)| dead.contains(id))
        {
            {
                // checked and held under one lock: a settle sealed after the check takes it
                let mut st = self.exec.lock();
                if self.ledger.info(exec).is_some() && !self.ledger.is_done(exec) {
                    st.lost_pending.insert(exec, attempts);
                    continue;
                }
            }
            let out = store_refused(exec);
            if !self.ledger.lose(exec, out.clone()) {
                crate::elog!("  [kernel] the call row of execution {exec} was refused twice and the ledger holds it no more: a resend by its name is not guarded");
                continue;
            }
            if told.insert(exec) {
                announce.push(self.deadletter(exec, &out, attempts));
            }
        }
        // the rows leave RAM (nothing waited for them: each call acted and settled
        // already), and a settled execution whose settle row landed, or whose
        // replacement was refused too, leaves the ledger
        self.rows.remove_many(&ids);
        self.ledger.forget_done(settled.into_iter().chain(lost));
        let over = {
            let mut st = self.exec.lock();
            if !st.replaced.is_empty() {
                for id in &ids {
                    if !dead.contains(id) {
                        st.replaced.remove(id);
                    }
                }
            }
            st.stored_calls += calls;
            self.ledger.cap().is_some_and(|cap| st.stored_calls > cap)
        };
        drop(guard);
        for dead in announce {
            self.announce_deadletter(dead).await;
        }
        let mut pruned = 0;
        if over {
            pruned = self.prune_executions().await;
        }
        Ok(Some((ids.len(), pruned)))
    }

    /// ONE `append` of rendered `rows` to the store: kernel bookkeeping, silent on the state
    /// stream, no call of it waits for a flush (this is one). The store's refusal or failure
    /// as `Err`.
    async fn append_rows(
        self: &Arc<Self>,
        store: &Arc<crate::agent::Agent>,
        rows: Vec<Value>,
    ) -> Result<(), Value> {
        let mut payload = Map::new();
        payload.insert("type".to_string(), Value::from("append"));
        payload.insert("rows".to_string(), Value::Array(rows));
        let write = self.bookkeeping(store, Value::Object(payload), None);
        let write = crate::send::FLUSH_WRITE.scope(true, write);
        let out = crate::send::STATE_QUIET.scope(true, write).await;
        if out.status != Status::Completed || crate::refusal::is_refused(&out.result) {
            return Err(out.result);
        }
        Ok(())
    }

    /// Of `ids`, the rows the store ALREADY holds under the kernel's key, read
    /// inside the flush like its write (nothing in it waits for a flush); none
    /// when the read fails.
    async fn held_by_store(self: &Arc<Self>, ids: &[i64]) -> HashSet<i64> {
        let mut q = Map::new();
        q.insert("ids".to_string(), json!(ids));
        let asked: HashSet<i64> = ids.iter().copied().collect();
        match crate::send::FLUSH_WRITE
            .scope(true, self.store_read(q))
            .await
        {
            Ok(rows) => rows
                .iter()
                .filter_map(|r| r.get("id").and_then(Value::as_i64))
                .filter(|i| asked.contains(i))
                .collect(),
            Err(_) => HashSet::new(),
        }
    }

    /// THE STORE-SIDE RETENTION WINDOW (`ledger_cap`). Over the cap, the OLDEST
    /// settled executions leave the kernel's store — unnamed first, then named (a
    /// named one carries a dedup contract, so it goes last) — each with its settle
    /// and ack rows, and the task rows that only belonged to what was pruned: older
    /// than the newest call that goes, and named by no call that stays. The kernel's own
    /// `internal` calls have no settle and go like settled ones. A
    /// DEAD LETTER that nobody acked stays: it is waiting for a person. In-flight
    /// work is never pruned, nor the task a call in flight was made in. Returns how
    /// many executions went.
    pub async fn prune_executions(self: &Arc<Self>) -> usize {
        let Some(store_id) = self.store_id() else {
            return 0;
        };
        let rows = match self.store_read(Map::new()).await {
            Ok(r) => r,
            Err(e) => {
                crate::elog!("  [kernel] prune of the kernel's store failed: {e}");
                return 0;
            }
        };
        let calls: Vec<&Row> = rows.iter().filter(|r| kind_of(r) == Some("call")).collect();
        let mut settles: HashMap<i64, &Row> = HashMap::new();
        let mut acked: HashSet<i64> = HashSet::new();
        for r in &rows {
            let parent = r.get("parent").and_then(Value::as_i64);
            match (kind_of(r), parent) {
                (Some("settle"), Some(p)) => {
                    settles.insert(p, r);
                }
                (Some("ack"), Some(p)) => {
                    acked.insert(p);
                }
                _ => {}
            }
        }
        self.exec.lock().stored_calls = calls.len();
        let cap = self.ledger.cap().unwrap_or(0);
        if calls.len() <= cap {
            return 0;
        }
        // HYSTERESIS: down to 90% of the window, so a full store is not re-read and
        // re-pruned on every flush once it sits at the cap.
        let floor_to = if cap >= 10 { cap * 9 / 10 } else { cap };
        let over = calls.len() - floor_to;
        let prunable = |c: &Row| -> bool {
            let Some(cid) = c.get("id").and_then(Value::as_i64) else {
                return false;
            };
            if c.get("internal").and_then(Value::as_bool) == Some(true) {
                return true; // nothing settles it
            }
            let Some(st) = settles.get(&cid) else {
                return false; // in flight
            };
            if self.ledger.info(cid).is_some() {
                return false; // still live in RAM
            }
            let dead = matches!(status_of(st), Some("failed" | "timed_out" | "cancelled"));
            !dead || acked.contains(&cid)
        };
        let mut sorted: Vec<&Row> = calls.clone();
        sorted.sort_by_key(|r| r.get("id").and_then(Value::as_i64).unwrap_or(0));
        let mut doomed_calls: Vec<i64> = Vec::new();
        for named_pass in [false, true] {
            for c in &sorted {
                if doomed_calls.len() >= over {
                    break;
                }
                if (c.get("named").and_then(Value::as_bool) == Some(true)) == named_pass
                    && prunable(c)
                {
                    if let Some(id) = c.get("id").and_then(Value::as_i64) {
                        doomed_calls.push(id);
                    }
                }
            }
        }
        if doomed_calls.is_empty() {
            return 0;
        }
        let gone: HashSet<i64> = doomed_calls.iter().copied().collect();
        let mut doomed: HashSet<i64> = gone.clone();
        for r in &rows {
            if matches!(kind_of(r), Some("settle" | "ack" | "delivered"))
                && r.get("parent")
                    .and_then(Value::as_i64)
                    .is_some_and(|p| gone.contains(&p))
            {
                if let Some(id) = r.get("id").and_then(Value::as_i64) {
                    doomed.insert(id);
                }
            }
        }
        let newest_gone = gone.iter().copied().max().unwrap_or(0);
        let made_in: HashSet<i64> = calls
            .iter()
            .filter(|c| {
                c.get("id")
                    .and_then(Value::as_i64)
                    .is_some_and(|id| !gone.contains(&id))
            })
            .filter_map(|c| c.get("parent").and_then(Value::as_i64))
            .collect();
        for r in &rows {
            let Some(rid) = r.get("id").and_then(Value::as_i64) else {
                continue;
            };
            match kind_of(r) {
                // the task a call that stays was made in stays with it: a
                // restart's `settle_cut` reads it to tell the call's caller
                Some("task") if rid < newest_gone && !made_in.contains(&rid) => {
                    doomed.insert(rid);
                }
                _ => {}
            }
        }
        let mut ids: Vec<i64> = doomed.into_iter().collect();
        ids.sort_unstable();
        let Some(store) = self.live(&store_id) else {
            return 0;
        };
        let out = self
            .bookkeeping(&store, json!({"type": "prune", "ids": ids}), None)
            .await
            .result;
        if crate::refusal::is_refused(&out) {
            crate::elog!("  [kernel] prune of the kernel's store failed: {out}");
            return 0;
        }
        let mut st = self.exec.lock();
        st.stored_calls = st.stored_calls.saturating_sub(gone.len());
        gone.len()
    }

    /// Every row of the kernel's own key matching `payload`, all pages — read
    /// as kernel bookkeeping (no origin: the store answers the kernel's key).
    pub(crate) async fn store_read(
        self: &Arc<Self>,
        payload: Map<String, Value>,
    ) -> Result<Vec<Row>, String> {
        self.store_read_upto(payload, None).await
    }

    /// [`Self::store_read`], stopping at `max` rows (`None`: all). The pages follow the
    /// store's cursor (`next`, sent back as `after`), so a page costs its own rows.
    pub(crate) async fn store_read_upto(
        self: &Arc<Self>,
        payload: Map<String, Value>,
        max: Option<usize>,
    ) -> Result<Vec<Row>, String> {
        let Some(store_id) = self.store_id() else {
            return Ok(Vec::new());
        };
        let Some(store) = self.live(&store_id) else {
            return Err(crate::refusal::text(
                "kernel.store_gone",
                &[("store", &quote_str(&store_id.0))],
            ));
        };
        let mut out: Vec<Row> = Vec::new();
        let mut after: Option<Value> = None;
        loop {
            let mut q = Map::new();
            q.insert("type".to_string(), Value::from("read"));
            for (k, v) in &payload {
                q.insert(k.clone(), v.clone());
            }
            let page = max.map_or(READ_PAGE, |m| {
                READ_PAGE.min(i64::try_from(m.saturating_sub(out.len())).unwrap_or(READ_PAGE))
            });
            q.insert("limit".to_string(), Value::from(page));
            if let Some(a) = &after {
                q.insert("after".to_string(), a.clone());
            }
            // QUIET like the flush: a ledger read publishes nothing on the state
            // stream.
            let res = crate::send::STATE_QUIET
                .scope(true, self.bookkeeping(&store, Value::Object(q), None))
                .await
                .result;
            let ok = res.is_object() && !crate::refusal::is_refused(&res);
            if !ok {
                return Err(crate::refusal::text(
                    "kernel.store_read_failed",
                    &[("res", &res.to_string())],
                ));
            }
            if let Some(rows) = res.get("rows").and_then(Value::as_array) {
                out.extend(rows.iter().filter_map(|r| r.as_object().cloned()));
            }
            if max.is_some_and(|m| out.len() >= m) {
                return Ok(out);
            }
            match res.get("next") {
                Some(n) if !n.is_null() => after = Some(n.clone()),
                _ => return Ok(out),
            }
        }
    }

    /// THE LEDGER'S RECENT WINDOW from the store: the newest [`LEDGER_WINDOW`] `call` rows and
    /// the `others` kinds (rows that settle or answer a call, minted after it) from the oldest
    /// of those calls on. A store holding fewer calls is read whole. The calls come back
    /// oldest first, then the others. Nothing older than the window is read: a call that old
    /// is not listed, and a restart does not settle it.
    pub(crate) async fn ledger_window(
        self: &Arc<Self>,
        others: &[&str],
    ) -> Result<Vec<Row>, String> {
        let mut q = Map::new();
        q.insert("kinds".to_string(), json!(["call"]));
        q.insert("order".to_string(), json!("desc"));
        let mut rows = self.store_read_upto(q, Some(LEDGER_WINDOW)).await?;
        rows.sort_by_key(|r| r.get("id").and_then(Value::as_i64).unwrap_or(0));
        let floor = if rows.len() >= LEDGER_WINDOW {
            rows.first()
                .and_then(|r| r.get("id"))
                .and_then(Value::as_i64)
        } else {
            None
        };
        let mut q = Map::new();
        q.insert("kinds".to_string(), json!(others));
        if let Some(f) = floor {
            q.insert("after".to_string(), Value::from(f.saturating_sub(1)));
        }
        rows.extend(self.store_read(q).await?);
        Ok(rows)
    }

    /// The LEDGER PROJECTION: flushed `call`/`settle`/`ack` rows from the store,
    /// overlaid by what is still in RAM (live executions, unflushed rows). Each
    /// entry carries its originator as `_caller` for the verb to scope by.
    pub(crate) async fn ledger_entries(
        self: &Arc<Self>,
    ) -> Result<Vec<Map<String, Value>>, String> {
        let mut entries: BTreeMap<i64, Map<String, Value>> = BTreeMap::new();
        let mut acked: HashSet<i64> = HashSet::new();
        // RAM IS READ FIRST (#1356): a flush stores a row before it leaves RAM, so a row gone from
        // RAM now is in the store by the read after, and one a flush takes during that read is here
        let mut held = self.rows.all();
        held.retain(|r| matches!(kind_of(r), Some("call" | "settle" | "ack")));
        let live = self.ledger.entries();
        let mut rows: Vec<Row> = Vec::new();
        if self.store_id().is_some() {
            rows = self.ledger_window(&["settle", "ack"]).await?;
        }
        rows.extend(held);
        let mut settles: HashMap<i64, Row> = HashMap::new();
        for r in &rows {
            let parent = r.get("parent").and_then(Value::as_i64);
            match (kind_of(r), parent) {
                (Some("ack"), Some(p)) => {
                    acked.insert(p);
                }
                (Some("settle"), Some(p)) => {
                    settles.insert(p, r.clone());
                }
                _ => {}
            }
        }
        for r in &rows {
            if kind_of(r) != Some("call")
                || r.get("internal").and_then(Value::as_bool) == Some(true)
            {
                continue;
            }
            let Some(eid) = r.get("id").and_then(Value::as_i64) else {
                continue;
            };
            // a call row always carries its attempts and retries; one without is not a call
            let (Some(attempts), Some(retries)) = (r.get("attempts"), r.get("retries")) else {
                continue;
            };
            let attempts = attempts.clone();
            let mut e = Map::new();
            e.insert("id".to_string(), Value::from(eid));
            e.insert(
                "target".to_string(),
                r.get("agent").cloned().unwrap_or(Value::Null),
            );
            e.insert("attempts".to_string(), attempts.clone());
            e.insert("retries".to_string(), retries.clone());
            e.insert(
                "named".to_string(),
                Value::from(r.get("named").and_then(Value::as_bool) == Some(true)),
            );
            e.insert(
                "_caller".to_string(),
                r.get("caller").cloned().unwrap_or(Value::Null),
            );
            if let Some(n) = r
                .get("name")
                .filter(|n| n.as_str().is_some_and(|s| !s.is_empty()))
            {
                e.insert("name".to_string(), n.clone());
            }
            match settles.get(&eid) {
                Some(st) => {
                    let oc = st
                        .get("outcome")
                        .and_then(Value::as_object)
                        .cloned()
                        .unwrap_or_default();
                    e.insert(
                        "status".to_string(),
                        oc.get("status").cloned().unwrap_or(Value::Null),
                    );
                    let att = st.get("attempts").cloned().unwrap_or(attempts);
                    e.insert("attempts".to_string(), att.clone());
                    let mut outcome = Map::new();
                    outcome.insert("pid".to_string(), Value::from(eid));
                    for (k, v) in oc {
                        outcome.insert(k, v);
                    }
                    outcome.insert("attempts".to_string(), att);
                    e.insert("outcome".to_string(), Value::Object(outcome));
                }
                None => {
                    e.insert("status".to_string(), Value::from("in_flight"));
                }
            }
            entries.insert(eid, e);
        }
        for (eid, e, was_acked) in live {
            if was_acked {
                acked.insert(eid);
            }
            entries.insert(eid, e);
        }
        for eid in acked {
            if let Some(e) = entries.get_mut(&eid) {
                e.insert("acked".to_string(), Value::Bool(true));
            }
        }
        Ok(entries.into_values().collect())
    }

    /// Bring a flushed execution back into RAM before `send` launches an item that
    /// names it — a caller NAME not held in RAM, or an int id not in the ledger. A
    /// settled one comes back as a DONE entry holding its recorded outcome (dedup
    /// survives the flush and a restart). A call with no settle row (held or stored)
    /// and no ledger entry is outcome unknown, as `settle_cut` settles it at `start`.
    pub(crate) async fn recall_executions(self: &Arc<Self>, items: &[Item]) -> Result<(), String> {
        use crate::declared::IdOrName;
        enum Want {
            Name(String),
            Id(i64),
        }
        // The caller holds what the items name (`Ledger::hold`): none found in RAM or put back
        // here leaves it before it is joined. The store is asked for each id once.
        let mut asked: HashSet<String> = HashSet::new();
        let mut next = || {
            items.iter().filter_map(|it| it.id.as_ref()).find_map(|id| {
                let want = match id {
                    IdOrName::Name(s) if s.is_empty() || self.ledger.resolve_name(s).is_some() => {
                        return None
                    }
                    IdOrName::Id(x) if self.ledger.has(*x) => return None,
                    IdOrName::Name(s) => Want::Name(s.clone()),
                    IdOrName::Id(x) => Want::Id(*x),
                };
                asked.insert(id.to_value().to_string()).then_some(want)
            })
        };
        while let Some(w) = next() {
            let mut q = Map::new();
            q.insert("kinds".to_string(), json!(["call"]));
            match &w {
                Want::Name(n) => {
                    q.insert("match".to_string(), json!({"name": n}));
                }
                Want::Id(i) => {
                    q.insert("ids".to_string(), json!([i]));
                }
            }
            let calls = self.store_read(q).await?;
            let Some(call) = calls.last() else { continue };
            let Some(cid) = call.get("id").and_then(Value::as_i64) else {
                continue;
            };
            // A SETTLE STILL HELD IN RAM is looked for first: a flush stores a row before it
            // leaves RAM, so one gone from RAM is in the store by the read after
            let held = self
                .rows
                .batch()
                .into_iter()
                .rev()
                .find(|(_, h)| h.row().settles() == Some(cid))
                .map(|(id, h)| h.render_stored(id));
            let st = match held {
                Some(st) => st,
                None => {
                    let mut q = Map::new();
                    q.insert("kinds".to_string(), json!(["settle"]));
                    q.insert("match".to_string(), json!({"parent": cid}));
                    match self.store_read(q).await?.pop() {
                        Some(st) => st,
                        None => {
                            // A PRUNE BETWEEN THE TWO READS (#1267) takes the call with its
                            // settle, in one store call: the call is read again, and one gone
                            // now was pruned, not cut (it completed, and its record is gone).
                            let mut q = Map::new();
                            q.insert("kinds".to_string(), json!(["call"]));
                            q.insert("ids".to_string(), json!([cid]));
                            if self.store_read(q).await?.is_empty() {
                                continue;
                            }
                            // A STORED CALL WITH NO SETTLE ROW AND NO LEDGER ENTRY is outcome
                            // unknown (#1153), as a restart's cut settles it: a start that could
                            // not read the store, a call older than the window it reads, a
                            // settle the store refused. Never a new run under its name.
                            let (Some(root), Some(target), Some(attempts)) = (
                                self.root(),
                                call.get("agent").and_then(Value::as_str),
                                call.get("attempts").and_then(Value::as_u64),
                            ) else {
                                continue;
                            };
                            if call.get("internal").and_then(Value::as_bool) == Some(true) {
                                continue;
                            }
                            let attempts = u32::try_from(attempts).unwrap_or(u32::MAX);
                            let Some(dead) =
                                self.settle_unknown(&root.id, cid, call, target, attempts)
                            else {
                                continue;
                            };
                            // a record lost here was announced when it was lost (#1267)
                            if self.exec.lock().lost_told.contains(&cid) {
                                continue;
                            }
                            // TOLD AS A RESTART'S CUT IS (#1267): announced, and kept for its
                            // caller and its target to read once, the task it was made in
                            // named. Its own task: the resend has its answer already.
                            let (k, call, target) =
                                (Arc::clone(self), call.clone(), target.to_string());
                            crate::tasks::spawn_inherit(async move {
                                k.tell_cut(cid, &call, &target, dead).await;
                            });
                            continue;
                        }
                    }
                }
            };
            let st = &st;
            let oc = st
                .get("outcome")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            // a settle row carries the attempts its execution spent; one that does not
            // has no execution to rebuild
            let Some(attempts) = st
                .get("attempts")
                .or_else(|| call.get("attempts"))
                .and_then(Value::as_u64)
            else {
                continue;
            };
            let attempts = attempts as u32;
            self.ledger.put_settled(cid, call, &oc, attempts);
        }
        Ok(())
    }

    /// SETTLE WHAT A RESTART CUT: every stored `call` row with no `settle` row (and
    /// unknown to this process's ledger) had no result stored when the previous
    /// process stopped. It may have run, so it settles `failed` with
    /// [`cut_by_restart`] (outcome unknown, not `cancelled`); a resend under its name
    /// joins this settle and never runs it again — a dead letter like any: listed by `ledger`, announced
    /// (`on_deadletter`), retired by `ack_deadletter`, prunable once acked — and is
    /// kept for its caller and its target to read once ([`Kernel::take_cut`]). A
    /// store that refuses the read is named in the log; the start goes on.
    async fn settle_cut(self: &Arc<Self>) {
        let rows = match self.ledger_window(&["settle"]).await {
            Ok(r) => r,
            Err(e) => {
                crate::elog!("  [kernel] the calls a restart cut could not be read: {e}");
                return;
            }
        };
        let settled: HashSet<i64> = rows
            .iter()
            .filter(|r| kind_of(r) == Some("settle"))
            .filter_map(|r| r.get("parent").and_then(Value::as_i64))
            .collect();
        // the tasks only the calls to be settled were made in: asked for by id
        let parents: Vec<i64> = rows
            .iter()
            .filter(|r| kind_of(r) == Some("call"))
            .filter(|r| {
                r.get("id")
                    .and_then(Value::as_i64)
                    .is_some_and(|id| !settled.contains(&id) && !self.ledger.has(id))
            })
            .filter_map(|r| r.get("parent").and_then(Value::as_i64))
            .collect();
        let mut task_rows: Vec<Row> = Vec::new();
        if !parents.is_empty() {
            let mut q = Map::new();
            q.insert("kinds".to_string(), json!(["task"]));
            q.insert("ids".to_string(), json!(parents));
            match self.store_read(q).await {
                Ok(r) => task_rows = r,
                Err(e) => {
                    crate::elog!("  [kernel] the calls a restart cut could not be read: {e}");
                    return;
                }
            }
        }
        let tasks: HashMap<i64, &str> = task_rows
            .iter()
            .filter_map(|r| {
                Some((
                    r.get("id").and_then(Value::as_i64)?,
                    r.get("verb").and_then(Value::as_str)?,
                ))
            })
            .collect();
        let Some(root) = self.root() else { return };
        for call in &rows {
            if kind_of(call) != Some("call")
                || call.get("internal").and_then(Value::as_bool) == Some(true)
            {
                continue;
            }
            let Some(id) = call.get("id").and_then(Value::as_i64) else {
                continue;
            };
            // a call row always carries its attempts and retries; one without is not a call
            let (Some(attempts), Some(_)) = (
                call.get("attempts").and_then(Value::as_u64),
                call.get("retries"),
            ) else {
                continue;
            };
            let Some(target) = call.get("agent").and_then(Value::as_str) else {
                continue;
            };
            if settled.contains(&id) || self.ledger.has(id) {
                continue;
            }
            let attempts = u32::try_from(attempts).unwrap_or(u32::MAX);
            let Some(dead) = self.settle_unknown(&root.id, id, call, target, attempts) else {
                continue;
            };
            self.announce_deadletter(dead).await;
            let task = call
                .get("parent")
                .and_then(Value::as_i64)
                .and_then(|p| tasks.get(&p))
                .map(|t| (*t).to_string());
            self.keep_cut(id, call, target, task);
        }
    }

    /// The call `id` settled as outcome unknown, kept for its caller and its target to
    /// read once ([`Kernel::take_cut`]); `task` names the task it was made in.
    fn keep_cut(&self, id: i64, call: &Row, target: &str, task: Option<String>) {
        let caller = call
            .get("caller")
            .and_then(Value::as_str)
            .map(str::to_string);
        let to_caller = caller.is_some();
        self.exec.lock().cut.push((
            CutCall {
                id,
                target: target.to_string(),
                caller,
                verb: call.get("verb").and_then(Value::as_str).map(str::to_string),
                task,
            },
            to_caller,
            true,
        ));
    }

    /// A RECALL'S OUTCOME UNKNOWN, TOLD AS A RESTART'S CUT IS (#1267): the task the call was
    /// made in read from RAM or the store (none when the read fails), the call kept for its caller
    /// and its target ([`Self::keep_cut`]), then its dead letter announced.
    async fn tell_cut(self: &Arc<Self>, id: i64, call: &Row, target: &str, dead: Deadletter) {
        let verb = |r: &Row| r.get("verb").and_then(Value::as_str).map(str::to_string);
        let mut task = None;
        if let Some(parent) = call.get("parent").and_then(Value::as_i64) {
            task = self.rows.get_one(parent).as_ref().and_then(verb);
            if task.is_none() {
                let mut q = Map::new();
                q.insert("kinds".to_string(), json!(["task"]));
                q.insert("ids".to_string(), json!([parent]));
                if let Ok(rows) = self.store_read(q).await {
                    task = rows
                        .iter()
                        .find(|r| r.get("id").and_then(Value::as_i64) == Some(parent))
                        .and_then(verb);
                }
            }
        }
        self.keep_cut(id, call, target, task);
        self.announce_deadletter(dead).await;
    }

    /// OUTCOME UNKNOWN (#1153): settle the stored call `id` that has no settle row and no
    /// ledger entry `failed` with [`cut_by_restart`] — in the ledger (so a name resolves
    /// to it and a resend joins it, never runs it again) and as a settle row put for the
    /// store. Its dead letter, or `None` when the ledger already holds it (another recall
    /// settled it) or it is not a call row.
    fn settle_unknown(
        &self,
        root: &AgentId,
        id: i64,
        call: &Row,
        target: &str,
        attempts: u32,
    ) -> Option<Deadletter> {
        let named = call.get("named").and_then(Value::as_bool) == Some(true);
        let out = Outcome::new(
            Some(TaskId(id)),
            Status::Failed,
            json!({"error": cut_by_restart()}),
        );
        let kept = crate::ledger::stored_outcome(&out, named, crate::jsonsafe::BodyAs::Len);
        let Value::Object(kept_map) = &kept else {
            return None;
        };
        if !self.ledger.put_settled(id, call, kept_map, attempts) {
            return None;
        }
        let mut settle = Map::new();
        settle.insert("kind".to_string(), Value::from("settle"));
        settle.insert("parent".to_string(), Value::from(id));
        settle.insert("settled".to_string(), Value::from(target));
        settle.insert("outcome".to_string(), kept);
        settle.insert("attempts".to_string(), Value::from(attempts));
        if let Err(e) = self.rows_put(root, settle) {
            crate::elog!("  [kernel] the cut call {id} could not be settled: {e}");
        }
        Some(self.deadletter(id, &out, attempts))
    }

    /// THE REPLACEMENT of a settle row the store refused on its own (#1153): a small
    /// settle row of execution `exec`, `failed` with the store's refusal, put for the
    /// store. Its id, or `None` when no row could be put.
    fn replace_settle(&self, exec: i64, settled: Option<String>, attempts: u32) -> Option<i64> {
        let root = self.root()?;
        let info = self.ledger.info(exec);
        let named = info.as_ref().is_some_and(|(_, _, n)| n.is_some());
        let settled = settled.or_else(|| info.map(|(t, _, _)| t.0))?;
        let out = store_refused(exec);
        let mut settle = Map::new();
        settle.insert("kind".to_string(), Value::from("settle"));
        settle.insert("parent".to_string(), Value::from(exec));
        settle.insert("settled".to_string(), Value::from(settled));
        settle.insert(
            "outcome".to_string(),
            crate::ledger::stored_outcome(&out, named, crate::jsonsafe::BodyAs::Len),
        );
        settle.insert("attempts".to_string(), Value::from(attempts));
        match self.rows_put(&root.id, settle) {
            Ok(rid) => Some(rid),
            Err(e) => {
                crate::elog!("  [kernel] the refused settle row of execution {exec} could not be replaced: {e}");
                None
            }
        }
    }

    /// The calls a restart cut that concern `agent` — the ones it made and the ones
    /// made to it — each handed to it ONCE: a later call (a reboot of the agent)
    /// gets none of them again.
    pub fn take_cut(&self, agent: &AgentId) -> Vec<CutCall> {
        let mut st = self.exec.lock();
        let mut out = Vec::new();
        for (c, to_caller, to_target) in &mut st.cut {
            let made = *to_caller && c.caller.as_deref() == Some(agent.as_str());
            let got = *to_target && c.target == agent.0;
            if made {
                *to_caller = false;
            }
            if got {
                *to_target = false;
            }
            if made || got {
                out.push(c.clone());
            }
        }
        st.cut
            .retain(|(_, to_caller, to_target)| *to_caller || *to_target);
        out
    }

    /// THE SETTLE OF AN EXECUTION WHOSE NAMED CALL ROW THE STORE REFUSED TWICE WHILE IT RAN
    /// (#1267): its record is lost now. The ledger keeps it with its REAL outcome for this
    /// process (a resend gets that and never runs the call again), and its dead letter
    /// (`failed`, the store refused the record) is answered to be announced. `None` when
    /// the execution was not refused so, or the ledger holds it no more (nothing guards a
    /// resend then: said in the log, and nothing is announced as if it did).
    pub(crate) fn lost_at_settle(&self, exec: i64, out: &Outcome) -> Option<Deadletter> {
        let attempts = self.exec.lock().lost_pending.remove(&exec)?;
        if !self.ledger.lose(exec, out.clone()) {
            crate::elog!("  [kernel] the call row of execution {exec} was refused twice and the ledger holds it no more at its settle: a resend by its name is not guarded");
            return None;
        }
        Some(self.deadletter(exec, &store_refused(exec), attempts))
    }

    /// `on_deadletter` — an execution settled failed / timed_out / cancelled.
    /// Emitted on the ORIGINATING caller's own inbox (and so to whoever watches
    /// it, a UI included), or on the root for an operator send. Nothing retries
    /// it; the event is how a person learns there is something to decide.
    ///
    /// The event is READ NOW ([`Self::deadletter`]) and announced later: the flush
    /// that stores an execution's settle row also takes it off the ledger.
    pub(crate) async fn announce_deadletter(self: &Arc<Self>, dead: Deadletter) {
        let Deadletter { entry, caller } = dead;
        // STRAIGHT TO THE FANOUT, ungated. Through `emit` it was gated as the current sender, so
        // a departed caller (the src falls back to the root) had no grant left
        // and the announcement was dropped.
        let src = caller
            .and_then(|c| self.agents.get(&c).map(|e| Arc::clone(&e)))
            .or_else(|| self.root());
        if let Some(src) = src {
            self.fanout(
                &src,
                "emit",
                &crate::inbox::InboxItem::text(Value::Object(entry)),
                crate::send::current_sender().as_ref(),
            )
            .await;
        }
    }

    /// The `on_deadletter` event of execution `pid`, from what the ledger holds
    /// of it now (its target, caller and name), and who announces it.
    pub(crate) fn deadletter(&self, pid: i64, out: &Outcome, attempts: u32) -> Deadletter {
        let (target, caller, name) = match self.ledger.info(pid) {
            Some((t, c, n)) => (Some(t), c, n),
            None => (None, None, None),
        };
        let mut entry = Map::new();
        entry.insert("type".to_string(), Value::from("on_deadletter"));
        entry.insert("id".to_string(), Value::from(pid));
        entry.insert(
            "target".to_string(),
            target.map_or(Value::Null, |t| Value::from(t.0)),
        );
        entry.insert(
            "caller".to_string(),
            caller
                .as_ref()
                .map_or(Value::Null, |c| Value::from(c.0.clone())),
        );
        entry.insert("status".to_string(), Value::from(out.status.as_str()));
        entry.insert("attempts".to_string(), Value::from(attempts));
        if let Some(n) = name {
            entry.insert("name".to_string(), Value::from(n));
        }
        Deadletter { entry, caller }
    }

    /// Stop the flusher (the graceful stop's last act on the store, right after
    /// its final flush).
    ///
    /// Ended BETWEEN BATCHES (under the flush lock), so no batch is half
    /// written. Rows put since the final flush get ONE more write; what the store
    /// still does not take is said in the log (a restart cuts a call whose settle
    /// row is missing, D2). Nothing ever waited on the flusher.
    pub(crate) async fn stop_flusher(self: &Arc<Self>) {
        {
            let _batch = self.exec.lock.lock().await;
            let flusher = self.exec.lock().flusher_task.take();
            if let Some(tid) = flusher {
                self.tasks.stop_service(&tid);
            }
        }
        if !self.rows.is_empty() {
            let out = crate::send::with_shutdown(self.flush_held()).await;
            if let Some(e) = out.get("error") {
                crate::elog!("  [kernel] the last execution rows at the stop were refused: {e}");
            }
        }
        let left = self.rows.len();
        if left > 0 {
            crate::elog!("  [kernel] {left} execution row(s) the store did not take before the stop are lost with this process");
        }
    }
}

#[cfg(test)]
mod quiet_reservation_tests {
    use crate::agent::{Agent, AgentId};
    use crate::kernel::Kernel;
    use serde_json::{json, Map, Value};
    use std::sync::{Arc, Mutex};

    /// An id block reserved inside the kernel's own ledger flush
    /// publishes NOTHING on the state stream, and the root loader's writer still
    /// queues the root record — the bound lands.
    #[tokio::test]
    async fn a_block_reserved_inside_the_flush_is_quiet_and_reaches_the_loader() {
        let k = Arc::new(Kernel::new());
        let root = Agent::new(
            AgentId::from("kernel_state"),
            Some("kernel_state.tools".to_string()),
            None,
            Map::new(),
            std::env::temp_dir(),
            false,
        );
        k.register(Arc::clone(&root));
        k.set_root(Arc::clone(&root));
        let w = crate::persistence::install_persist_writer(&k, &root.id);
        k.exec.lock().started = true;
        let seen: Arc<Mutex<Vec<Value>>> = Arc::default();
        let tap = Arc::clone(&seen);
        let token = k.add_state_subscriber(Arc::new(move |v: &Value, _| {
            tap.lock().unwrap().push(v.clone());
        }));
        let before = k.rows.id_reserved();
        crate::send::STATE_QUIET.sync_scope(true, || {
            while k.rows.id_reserved() == before {
                k.mint_id();
            }
        });
        assert_eq!(*seen.lock().unwrap(), Vec::<Value>::new());
        assert_eq!(
            root.meta.read().unwrap()["next_id"],
            json!(k.rows.id_reserved())
        );
        assert_eq!(w.pending(), vec![root.id.clone()]);
        k.remove_state_subscriber(token);
    }
}

#[cfg(test)]
mod a_row_the_store_holds_tests {
    use crate::bootstrap::{bootstrap, BootstrapOptions};
    use crate::{AgentId, BundleError, BundleRegistry, Handler, Item, Kernel, Reply};
    use serde_json::{json, Value};
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    crate::stand_in_verbs!(strict_store_verbs {
        Read "read" {
            limit: Option<i64>,
            after: Option<serde_json::Value>,
            kinds: Option<serde_json::Value>,
            ids: Option<Vec<i64>>,
            r#match: Option<serde_json::Value>,
        },
        Append "append" { rows: Vec<serde_json::Value> },
        Prune "prune" { ids: Vec<serde_json::Value> },
    });

    /// A store that keeps rows by id and refuses, all or none, an `append` naming an
    /// id it already holds (as `ram_store` does).
    struct Strict {
        held: Arc<Mutex<BTreeMap<i64, Value>>>,
        /// Refuse every `append` (a store down for good).
        refuse_all: bool,
        /// Refuse an `append` that holds a row of this kind (a row the store cannot take).
        poison: Option<&'static str>,
        /// Refuse an `append` that would hold more rows than this (a disk that fills up);
        /// `usize::MAX`: no limit.
        room: Arc<AtomicUsize>,
        /// Refuse this many more `append`s (a disk that is full until space comes back).
        full_for: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl Handler for Strict {
        type Call = strict_store_verbs::Call;
        fn name(&self) -> &str {
            "store"
        }
        fn man(&self) -> &'static str {
            "A test store that refuses an id twice."
        }
        fn verbs(&self) -> &'static [crate::Verb] {
            strict_store_verbs::VERBS
        }
        fn record(&self) -> &'static crate::RecordDecl {
            crate::fixture_record!()
        }
        async fn handle(
            &self,
            _id: &AgentId,
            call: Self::Call,
            _k: &Arc<Kernel>,
        ) -> Result<Reply, BundleError> {
            use strict_store_verbs::Call;
            let mut held = self.held.lock().unwrap();
            Ok(Some(match call {
                Call::Read(a) => {
                    // ids ascending, after the `after` id, a page of `limit` with its cursor
                    let after = a.after.as_ref().and_then(Value::as_i64);
                    let limit = a
                        .limit
                        .and_then(|l| usize::try_from(l).ok())
                        .unwrap_or(usize::MAX);
                    let mut rows: Vec<Value> = held
                        .iter()
                        .filter(|(id, _)| a.ids.as_ref().is_none_or(|ids| ids.contains(id)))
                        .filter(|(id, _)| after.is_none_or(|f| **id > f))
                        .take(limit.saturating_add(1))
                        .map(|(_, r)| r.clone())
                        .collect();
                    let next = (rows.len() > limit).then(|| {
                        rows.truncate(limit);
                        rows.last().map_or(Value::Null, |r| r["id"].clone())
                    });
                    json!({"rows": rows, "next": next})
                }
                Call::Append(a) => {
                    let id = |r: &Value| r["id"].as_i64().unwrap_or(0);
                    let full = |n: usize| n.checked_sub(1);
                    if self.refuse_all
                        || self
                            .full_for
                            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, full)
                            .is_ok()
                    {
                        return Ok(Some(json!({"error": "append: the disk is full"})));
                    }
                    if held.len() + a.rows.len() > self.room.load(Ordering::SeqCst) {
                        return Ok(Some(json!({"error": "append: the disk is full"})));
                    }
                    if let Some(kind) = self
                        .poison
                        .filter(|k| a.rows.iter().any(|r| r["kind"] == *k))
                    {
                        return Ok(Some(
                            json!({"error": format!("append: a `{kind}` row cannot be stored")}),
                        ));
                    }
                    if let Some(twice) = a.rows.iter().map(id).find(|i| held.contains_key(i)) {
                        return Ok(Some(
                            json!({"error": format!("append: row {twice} already exists for this owner")}),
                        ));
                    }
                    let n = a.rows.len();
                    held.extend(a.rows.into_iter().map(|r| (id(&r), r)));
                    json!({"appended": n})
                }
                Call::Prune(a) => json!({"pruned": a.ids.len()}),
                Call::Reflect(_) => json!({"sentence": "store"}),
            }))
        }
    }

    /// #860 8.4: a write that landed though its answer did not leaves rows in RAM the
    /// store holds. The next flush is refused (an id twice), and before this fix every
    /// retry was refused the same way: the rows never left RAM and the settles behind
    /// them waited for good. The rows the store holds count as written; the rest land.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_refused_batch_whose_rows_the_store_holds_is_written_not_stalled() {
        let held = Arc::new(Mutex::new(BTreeMap::new()));
        let mut reg = BundleRegistry::new();
        reg.register(
            "strict.store",
            Strict {
                held: Arc::clone(&held),
                refuse_all: false,
                poison: None,
                room: Arc::new(AtomicUsize::new(usize::MAX)),
                full_for: Arc::default(),
            },
        );
        crate::test_support::register_root_loader(&mut reg);
        let k = Arc::clone(
            &bootstrap(reg, BootstrapOptions::in_memory())
                .expect("boot")
                .kernel,
        );
        let made = crate::test_support::send_settled(
            &k,
            vec![Item::new("kernel", json!({"type": "create_agent", "parent_id": "kernel", "handler_module": "strict.store", "id": "memory"}))],
        )
        .await
        .remove(0);
        assert!(made.result.get("error").is_none(), "{}", made.result);
        crate::test_support::use_memory_store(&k, &AgentId::from("memory"));
        for _ in 0..3 {
            crate::test_support::send_settled(
                &k,
                vec![Item::new("memory", json!({"type": "reflect"}))],
            )
            .await;
        }
        // an earlier write of the first rows LANDED, but the kernel never heard
        let in_ram: Vec<i64> = k.rows.batch().into_iter().map(|(id, _)| id).collect();
        assert!(in_ram.len() >= 4, "{in_ram:?}");
        for id in &in_ram[..2] {
            held.lock()
                .unwrap()
                .insert(*id, json!({"id": id, "kind": "landed earlier"}));
        }

        let out = k.flush_executions().await;
        assert!(
            out.get("error").is_none(),
            "the flush is not stalled: {out}"
        );
        // rows that land after the snapshot (late settles under load) may stay for the next flush
        let left: Vec<i64> = k.rows.batch().into_iter().map(|(id, _)| id).collect();
        assert!(
            in_ram.iter().all(|id| !left.contains(id)),
            "every row left RAM: {left:?}"
        );
        let stored: Vec<i64> = held.lock().unwrap().keys().copied().collect();
        assert!(
            in_ram.iter().all(|id| stored.contains(id)),
            "each row is in the store: {stored:?}"
        );
        // the two held before keep what landed then: nothing is written twice
        assert_eq!(held.lock().unwrap()[&in_ram[0]]["kind"], "landed earlier");
    }

    /// A refusal of rows the store does NOT hold stays a refusal: they stay in RAM.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_refused_batch_the_store_does_not_hold_stays_in_ram() {
        let held = Arc::new(Mutex::new(BTreeMap::new()));
        let mut reg = BundleRegistry::new();
        reg.register(
            "strict.store",
            Strict {
                held: Arc::clone(&held),
                refuse_all: true,
                poison: None,
                room: Arc::new(AtomicUsize::new(usize::MAX)),
                full_for: Arc::default(),
            },
        );
        crate::test_support::register_root_loader(&mut reg);
        let k = Arc::clone(
            &bootstrap(reg, BootstrapOptions::in_memory())
                .expect("boot")
                .kernel,
        );
        crate::test_support::send_settled(
            &k,
            vec![Item::new("kernel", json!({"type": "create_agent", "parent_id": "kernel", "handler_module": "strict.store", "id": "memory"}))],
        )
        .await;
        crate::test_support::use_memory_store(&k, &AgentId::from("memory"));
        crate::test_support::send_settled(
            &k,
            vec![Item::new("memory", json!({"type": "reflect"}))],
        )
        .await;
        let in_ram: Vec<i64> = k.rows.batch().into_iter().map(|(id, _)| id).collect();
        assert!(!in_ram.is_empty());
        let out = k.flush_executions().await;
        assert!(out.get("error").is_some(), "{out}");
        // the call answered before its delivery's row was put (nothing waits for the store),
        // so a row may join RAM meanwhile: every row that was there is still there
        let still: Vec<i64> = k.rows.batch().into_iter().map(|(id, _)| id).collect();
        assert!(
            in_ram.iter().all(|id| still.contains(id)),
            "nothing left RAM unwritten: {in_ram:?} -> {still:?}"
        );
        assert!(held.lock().unwrap().is_empty());
    }

    /// #860: a batch the store refuses and holds none of is retried, then written row by
    /// row; the row it refuses on its own is dead-lettered (it leaves RAM, with a line in
    /// the log) and the rows it takes land: the kernel is not stalled.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_row_the_store_refuses_on_its_own_is_dead_lettered_and_the_rest_land() {
        let held = Arc::new(Mutex::new(BTreeMap::new()));
        let mut reg = BundleRegistry::new();
        reg.register(
            "strict.store",
            Strict {
                held: Arc::clone(&held),
                refuse_all: false,
                poison: Some("call"),
                room: Arc::new(AtomicUsize::new(usize::MAX)),
                full_for: Arc::default(),
            },
        );
        crate::test_support::register_root_loader(&mut reg);
        let k = Arc::clone(
            &bootstrap(reg, BootstrapOptions::in_memory())
                .expect("boot")
                .kernel,
        );
        crate::test_support::send_settled(
            &k,
            vec![Item::new("kernel", json!({"type": "create_agent", "parent_id": "kernel", "handler_module": "strict.store", "id": "memory"}))],
        )
        .await;
        crate::test_support::use_memory_store(&k, &AgentId::from("memory"));
        for _ in 0..2 {
            crate::test_support::send_settled(
                &k,
                vec![Item::new("memory", json!({"type": "reflect"}))],
            )
            .await;
        }
        let in_ram: Vec<i64> = k.rows.batch().into_iter().map(|(id, _)| id).collect();
        assert!(in_ram.len() >= 4, "{in_ram:?}");
        let out = k.flush_executions().await;
        assert!(
            out.get("error").is_none(),
            "the flush is not stalled: {out}"
        );
        let left: Vec<i64> = k.rows.batch().into_iter().map(|(id, _)| id).collect();
        assert!(
            in_ram.iter().all(|id| !left.contains(id)),
            "every row left RAM: {left:?}"
        );
        let stored = held.lock().unwrap();
        assert!(
            stored.values().all(|r| r["kind"] != "call"),
            "the refused rows are not in the store"
        );
        assert!(
            stored.values().any(|r| r["kind"] == "settle"),
            "the rows it takes landed: {stored:?}"
        );
    }

    /// The `on_deadletter` ids `rx` was told, drained.
    fn told(rx: &mut crate::inbox::InboxReceiver) -> Vec<i64> {
        let mut out = Vec::new();
        while let Some(item) = rx.try_recv() {
            if item.payload["type"] == "on_deadletter" {
                out.extend(item.payload["id"].as_i64());
            }
        }
        out
    }

    /// #1153: a settle row the store refuses on its own makes its execution ONE dead
    /// letter: announced once, with a replacement settle row put in its place. A
    /// replacement refused too is not replaced again: the execution leaves the ledger
    /// (it does not stay in RAM for good) and is not announced a second time. Nothing
    /// waited for the rows: the calls had acted and settled.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_settle_row_refused_on_its_own_is_one_dead_letter_and_a_refused_replacement_is_not_replaced(
    ) {
        let held = Arc::new(Mutex::new(BTreeMap::new()));
        let k = strict_kernel(Strict {
            held: Arc::clone(&held),
            refuse_all: false,
            poison: Some("settle"),
            room: Arc::new(AtomicUsize::new(usize::MAX)),
            full_for: Arc::default(),
        })
        .await;
        let root = k.root().expect("root").id.clone();
        let tap = AgentId::from("tap_dead_row");
        let mut rx = k.ensure_inbox(&tap);
        assert!(crate::send::as_operator(k.watch(&root, tap.clone()))
            .await
            .is_none());
        // (what the set-up left held is not this test's)
        let before = k.rows.ids();
        for _ in 0..2 {
            crate::test_support::send_settled(
                &k,
                vec![Item::new("memory", json!({"type": "reflect"}))],
            )
            .await;
        }
        // the first settle is refused while the second call lands after it: on its own
        let execs: Vec<i64> = k
            .rows
            .all()
            .iter()
            .filter(|r| {
                r["kind"] == "settle" && r["id"].as_i64().is_some_and(|id| !before.contains(&id))
            })
            .filter_map(|r| r["parent"].as_i64())
            .collect();
        let first = *execs.first().expect("a settle row is held");
        let _ = k.flush_executions().await;
        assert!(
            !held.lock().unwrap().values().any(|r| r["kind"] == "settle"),
            "no settle row was stored"
        );
        let swap: Vec<Value> = k
            .rows
            .all()
            .into_iter()
            .filter(|r| r["kind"] == "settle" && r["parent"] == first)
            .map(Value::Object)
            .collect();
        assert_eq!(
            swap.len(),
            1,
            "one replacement settle row is held: {swap:?}"
        );
        assert_eq!(swap[0]["outcome"]["status"], "failed", "{swap:?}");
        assert!(
            k.ledger.info(first).is_some(),
            "the execution stays in the ledger until its replacement is stored"
        );
        // a later call lands after the replacement, which the store refuses too
        crate::test_support::send_settled(
            &k,
            vec![Item::new("memory", json!({"type": "reflect"}))],
        )
        .await;
        let _ = k.flush_executions().await;
        assert!(
            !k.rows
                .all()
                .iter()
                .any(|r| r["kind"] == "settle" && r["parent"] == first),
            "the refused replacement is not replaced again"
        );
        assert!(
            k.ledger.info(first).is_none(),
            "the dead-lettered execution left the ledger"
        );
        let ids = told(&mut rx);
        assert_eq!(
            ids.iter().filter(|i| **i == first).count(),
            1,
            "announced once: {ids:?}"
        );
    }

    /// #1153: a CALL row the store refuses on its own is said in the log only: its settle
    /// lands and its outcome is the real one, so no `on_deadletter` is announced for it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_call_row_refused_on_its_own_is_not_announced_as_a_dead_letter() {
        let held = Arc::new(Mutex::new(BTreeMap::new()));
        let k = strict_kernel(Strict {
            held: Arc::clone(&held),
            refuse_all: false,
            poison: Some("call"),
            room: Arc::new(AtomicUsize::new(usize::MAX)),
            full_for: Arc::default(),
        })
        .await;
        let root = k.root().expect("root").id.clone();
        let tap = AgentId::from("tap_dead_call");
        let mut rx = k.ensure_inbox(&tap);
        assert!(crate::send::as_operator(k.watch(&root, tap.clone()))
            .await
            .is_none());
        for _ in 0..2 {
            let out = crate::test_support::send_settled(
                &k,
                vec![Item::new("memory", json!({"type": "reflect"}))],
            )
            .await
            .remove(0);
            assert_eq!(out.status, crate::Status::Completed, "{}", out.result);
        }
        let _ = k.flush_executions().await;
        assert!(
            held.lock().unwrap().values().any(|r| r["kind"] == "settle"),
            "the settle rows landed"
        );
        assert!(
            !held.lock().unwrap().values().any(|r| r["kind"] == "call"),
            "no call row was stored"
        );
        assert_eq!(
            told(&mut rx),
            Vec::<i64>::new(),
            "a call whose settle landed is no dead letter"
        );
    }

    /// A kernel on a `Strict` store, with nothing held in RAM yet.
    async fn strict_kernel(store: Strict) -> Arc<Kernel> {
        let mut reg = BundleRegistry::new();
        reg.register("strict.store", store);
        crate::test_support::register_root_loader(&mut reg);
        let k = Arc::clone(
            &bootstrap(reg, BootstrapOptions::in_memory())
                .expect("boot")
                .kernel,
        );
        crate::test_support::send_settled(
            &k,
            vec![Item::new("kernel", json!({"type": "create_agent", "parent_id": "kernel", "handler_module": "strict.store", "id": "memory"}))],
        )
        .await;
        // the call's `delivered` row is put after its caller has the answer: a row more, put
        // while a test counts its own
        tokio::time::timeout(std::time::Duration::from_secs(20), async {
            while !k
                .rows
                .all()
                .iter()
                .any(|r| r.get("kind").and_then(Value::as_str) == Some("delivered"))
            {
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("the create's delivered row is put");
        crate::test_support::use_memory_store(&k, &AgentId::from("memory"));
        k.flush_executions().await;
        k
    }

    /// #860: a store that takes rows and then refuses every one after them (a disk that
    /// fills up part way) dead-letters nothing: the rows after the last one it took stay
    /// held in RAM (the flusher stalls on them and retries).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn rows_refused_after_the_last_one_taken_stay_held() {
        let held = Arc::new(Mutex::new(BTreeMap::new()));
        let room = Arc::new(AtomicUsize::new(usize::MAX));
        let k = strict_kernel(Strict {
            held: Arc::clone(&held),
            refuse_all: false,
            poison: None,
            room: Arc::clone(&room),
            full_for: Arc::default(),
        })
        .await;
        // two rows of room left
        room.store(held.lock().unwrap().len() + 2, Ordering::SeqCst);
        let put: Vec<i64> = (0..4).map(|_| probe_put(&k, None)).collect();
        let out = k.flush_executions().await;
        assert_eq!(out["flushed"], json!(2), "two rows landed: {out}");
        assert!(
            out.get("error").is_some(),
            "the rest is a stall, not a dead letter: {out}"
        );
        let left: Vec<i64> = k.rows.batch().into_iter().map(|(id, _)| id).collect();
        assert_eq!(
            left,
            vec![put[2], put[3]],
            "the rows after the last one taken stay held"
        );
    }

    /// #1318: space comes back while the held rows go one by one: the ones refused before it
    /// did are written too, none is dead-lettered.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn rows_refused_before_space_came_back_are_written() {
        let held = Arc::new(Mutex::new(BTreeMap::new()));
        let full_for = Arc::new(AtomicUsize::new(0));
        let k = strict_kernel(Strict {
            held: Arc::clone(&held),
            refuse_all: false,
            poison: None,
            room: Arc::new(AtomicUsize::new(usize::MAX)),
            full_for: Arc::clone(&full_for),
        })
        .await;
        let put: Vec<i64> = (0..4).map(|_| probe_put(&k, None)).collect();
        // the batch, the batch again, then the first two rows alone
        full_for.store(4, Ordering::SeqCst);
        let out = k.flush_executions().await;
        assert!(out.get("error").is_none(), "{out}");
        let stored = held.lock().unwrap();
        for id in &put {
            assert!(stored.contains_key(id), "row {id} was thrown away");
            assert!(!k.rows.contains(*id), "row {id} is still held");
        }
    }

    /// #860: a reader that lags while the flusher writes the rows it missed to the store
    /// and takes them out of RAM re-reads them from the store, page by page, then the
    /// ones RAM still holds: every row, in id order, once.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_lagging_reader_reads_the_flushed_rows_back_from_the_store() {
        use crate::rows::TAIL_BOUND;
        let held = Arc::new(Mutex::new(BTreeMap::new()));
        let k = strict_kernel(Strict {
            held: Arc::clone(&held),
            refuse_all: false,
            poison: None,
            room: Arc::new(AtomicUsize::new(usize::MAX)),
            full_for: Arc::default(),
        })
        .await;
        let mut tail = k.tail_rows(k.rows.next_id() - 1);
        let probe = |k: &Kernel| {
            let mut row = serde_json::Map::new();
            row.insert("kind".to_string(), Value::from("probe"));
            k.rows_put(&AgentId::from("probe"), row).unwrap()
        };
        let mut put: Vec<i64> = (0..3 * TAIL_BOUND + 5).map(|_| probe(&k)).collect();
        let out = k.flush_executions().await;
        assert!(out.get("error").is_none(), "{out}");
        assert!(
            put.iter().all(|id| !k.rows.contains(*id)),
            "the flusher took them out of RAM"
        );
        assert!(
            put.iter().all(|id| held.lock().unwrap().contains_key(id)),
            "the store holds them"
        );
        // and some more while it lags, still in RAM
        put.extend((0..3).map(|_| probe(&k)));
        let mut got = Vec::new();
        while got.len() < put.len() {
            let next =
                tokio::time::timeout(std::time::Duration::from_secs(20), tail.recv_row()).await;
            let (id, row) = next
                .expect("the tail goes on")
                .expect("the kernel is there");
            if row.get("kind").and_then(Value::as_str) == Some("probe") {
                got.push(id);
            }
        }
        assert_eq!(got, put, "every row, in id order, once");
    }

    /// A `probe` row put by `probe`, under its pre-minted `id` if given.
    fn probe_put(k: &Kernel, id: Option<i64>) -> i64 {
        let mut row = serde_json::Map::new();
        row.insert("kind".to_string(), Value::from("probe"));
        k.rows_put_exec(&AgentId::from("probe"), id, crate::rows::ExecRow::Open(row))
            .unwrap()
    }

    /// The id of the next `probe` row the tail yields.
    async fn next_probe(tail: &mut crate::rows::RowTail) -> i64 {
        loop {
            let next =
                tokio::time::timeout(std::time::Duration::from_secs(20), tail.recv_row()).await;
            let (id, row) = next
                .expect("the tail goes on")
                .expect("the kernel is there");
            if row.get("kind").and_then(Value::as_str) == Some("probe") {
                return id;
            }
        }
    }

    /// #860: a catch-up whose store read fails skips nothing: it stays where it was, and
    /// each row put is the wake-up that reads again; once the store answers, every row
    /// missed comes, in id order, then the rows put meanwhile.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_failed_store_read_skips_nothing_and_the_next_put_reads_again() {
        use crate::rows::TAIL_BOUND;
        use futures_util::FutureExt;
        let held = Arc::new(Mutex::new(BTreeMap::new()));
        let k = strict_kernel(Strict {
            held: Arc::clone(&held),
            refuse_all: false,
            poison: None,
            room: Arc::new(AtomicUsize::new(usize::MAX)),
            full_for: Arc::default(),
        })
        .await;
        let mut tail = k.tail_rows(k.rows.next_id() - 1);
        let mut put: Vec<i64> = (0..2 * TAIL_BOUND + 5)
            .map(|_| probe_put(&k, None))
            .collect();
        let out = k.flush_executions().await;
        assert!(out.get("error").is_none(), "{out}");
        let mut got = Vec::new();
        for _ in 0..TAIL_BOUND {
            got.push(next_probe(&mut tail).await);
        }
        // the store is not there: the rows it missed cannot be read back
        k.use_store(&AgentId::from("gone"));
        assert!(
            tail.recv_row().now_or_never().is_none(),
            "the read failed: nothing skipped, it waits"
        );
        put.push(probe_put(&k, None));
        assert!(
            tail.recv_row().now_or_never().is_none(),
            "a put reads again; still failing, nothing skipped"
        );
        k.use_store(&AgentId::from("memory"));
        put.push(probe_put(&k, None));
        while got.len() < put.len() {
            got.push(next_probe(&mut tail).await);
        }
        assert_eq!(got, put, "every row, in id order, once");
    }

    /// #860: a tail that lags AGAIN during a catch-up, and whose store read then fails, does
    /// not stall for good: it reads every row its channel holds into the catch-up, is sent
    /// rows again, and the next row put once the store is back wakes it to read again.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_tail_that_lags_again_while_its_store_read_fails_resumes_at_the_next_put() {
        use crate::rows::TAIL_BOUND;
        use futures_util::FutureExt;
        let held = Arc::new(Mutex::new(BTreeMap::new()));
        let k = strict_kernel(Strict {
            held: Arc::clone(&held),
            refuse_all: false,
            poison: None,
            room: Arc::new(AtomicUsize::new(usize::MAX)),
            full_for: Arc::default(),
        })
        .await;
        let mut tail = k.tail_rows(k.rows.next_id() - 1);
        let mut put: Vec<i64> = (0..2 * TAIL_BOUND + 5)
            .map(|_| probe_put(&k, None))
            .collect();
        let out = k.flush_executions().await;
        assert!(out.get("error").is_none(), "{out}");
        // the channel, then the first row of the catch-up: its first page was read
        let mut got = Vec::new();
        for _ in 0..=TAIL_BOUND {
            got.push(next_probe(&mut tail).await);
        }
        // the catch-up is under way, and the tail lags again: its channel fills
        put.extend((0..TAIL_BOUND + 3).map(|_| probe_put(&k, None)));
        assert_eq!(
            k.rows.tail_backlog(),
            vec![(TAIL_BOUND, true)],
            "the channel is full and the tail lags again"
        );
        // the store is not there: the rest of the catch-up cannot be read
        k.use_store(&AgentId::from("gone"));
        // every failed read takes one row of the channel: read on until the reader waits
        // (no co-op budget: it would stop this part way)
        while let Some(Some((id, row))) = tokio::task::unconstrained(tail.recv_row()).now_or_never()
        {
            if row.get("kind").and_then(Value::as_str) == Some("probe") {
                got.push(id);
            }
        }
        assert_eq!(
            k.rows.tail_backlog(),
            vec![(0, false)],
            "the channel was read into the catch-up, and the tail is sent rows again"
        );
        k.use_store(&AgentId::from("memory"));
        put.push(probe_put(&k, None));
        while got.len() < put.len() {
            got.push(next_probe(&mut tail).await);
        }
        assert_eq!(got, put, "every row, in id order, once");
    }

    /// #860: a row whose pre-minted id lies inside a catch-up, put after the catch-up began
    /// and flushed before its page was read, is yielded once: from the page, not again from
    /// the channel, however many rows the catch-up yields in between.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_row_put_late_inside_a_catch_up_is_yielded_once() {
        use crate::rows::TAIL_BOUND;
        use futures_util::FutureExt;
        let held = Arc::new(Mutex::new(BTreeMap::new()));
        let k = strict_kernel(Strict {
            held: Arc::clone(&held),
            refuse_all: false,
            poison: None,
            room: Arc::new(AtomicUsize::new(usize::MAX)),
            full_for: Arc::default(),
        })
        .await;
        let mut tail = k.tail_rows(k.rows.next_id() - 1);
        let mut put: Vec<i64> = (0..2 * TAIL_BOUND + 10)
            .map(|_| probe_put(&k, None))
            .collect();
        // minted while the tail lags, past the first page of the catch-up; put later
        let late = k.mint_id();
        put.push(late);
        put.extend((0..3 * TAIL_BOUND).map(|_| probe_put(&k, None)));
        let out = k.flush_executions().await;
        assert!(out.get("error").is_none(), "{out}");
        // what the channel holds, then the first row of the catch-up: it began
        let mut got = Vec::new();
        for _ in 0..=TAIL_BOUND {
            got.push(next_probe(&mut tail).await);
        }
        // put now (the tail no longer lags: it goes in the channel too), and stored
        assert_eq!(probe_put(&k, Some(late)), late);
        let out = k.flush_executions().await;
        assert!(out.get("error").is_none(), "{out}");
        while got.len() < put.len() {
            got.push(next_probe(&mut tail).await);
        }
        assert_eq!(got, put, "every row, in id order");
        assert!(
            tail.recv_row().now_or_never().is_none(),
            "the late row is not yielded twice"
        );
    }

    /// #1153: a block reserved since the bound was last written is written by the flush
    /// before any of its rows is stored.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_flush_writes_a_newly_reserved_bound_before_its_rows() {
        let held = Arc::new(Mutex::new(BTreeMap::new()));
        let k = strict_kernel(Strict {
            held,
            refuse_all: false,
            poison: None,
            room: Arc::new(AtomicUsize::new(usize::MAX)),
            full_for: Arc::default(),
        })
        .await;
        assert_eq!(k.exec.lock().durable_bound, k.rows.id_reserved());
        let before = k.rows.id_reserved();
        while k.rows.id_reserved() == before {
            k.mint_id();
        }
        assert!(
            k.exec.lock().durable_bound < k.rows.id_reserved(),
            "a new block, not written yet"
        );
        probe_put(&k, None);
        let out = k.flush_executions().await;
        assert!(out.get("error").is_none(), "{out}");
        assert_eq!(
            k.exec.lock().durable_bound,
            k.rows.id_reserved(),
            "the bound was written by the flush"
        );
    }
}

#[cfg(test)]
mod a_restart_reads_a_window_tests {
    use super::LEDGER_WINDOW;
    use crate::bootstrap::{bootstrap, BootstrapOptions};
    use crate::{AgentId, BundleError, BundleRegistry, Handler, Item, Kernel, Reply};
    use serde_json::{json, Value};
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    crate::stand_in_verbs!(counting_store_verbs {
        Read "read" {
            limit: Option<i64>,
            after: Option<serde_json::Value>,
            kinds: Option<serde_json::Value>,
            ids: Option<Vec<i64>>,
            order: Option<String>,
        },
        Append "append" { rows: Vec<serde_json::Value> },
        Prune "prune" { ids: Vec<serde_json::Value> },
    });

    /// A store holding seeded rows that answers `read` as the real stores do (kinds, ids,
    /// the `after` cursor, `order`, `limit`, `next`) and counts every row it hands out.
    struct Counting {
        held: Mutex<BTreeMap<i64, Value>>,
        served: Arc<AtomicUsize>,
        /// Set: a flush lands between the next read of settles and its answer.
        flush: Arc<AtomicBool>,
    }

    #[async_trait::async_trait]
    impl Handler for Counting {
        type Call = counting_store_verbs::Call;
        fn name(&self) -> &str {
            "store"
        }
        fn man(&self) -> &'static str {
            "A test store that counts the rows it serves."
        }
        fn verbs(&self) -> &'static [crate::Verb] {
            counting_store_verbs::VERBS
        }
        fn record(&self) -> &'static crate::RecordDecl {
            crate::fixture_record!()
        }
        async fn handle(
            &self,
            _id: &AgentId,
            call: Self::Call,
            k: &Arc<Kernel>,
        ) -> Result<Reply, BundleError> {
            use counting_store_verbs::Call;
            let settles = matches!(&call, Call::Read(a) if a.kinds.as_ref().is_some_and(|k| k.to_string().contains("settle")));
            let out = self.answer(call);
            if settles && self.flush.swap(false, Ordering::SeqCst) {
                let flushed = k.flush_executions().await;
                assert!(flushed["flushed"].as_u64() > Some(0), "{flushed}");
            }
            Ok(Some(out))
        }
    }

    impl Counting {
        fn answer(&self, call: counting_store_verbs::Call) -> Value {
            use counting_store_verbs::Call;
            let mut held = self.held.lock().unwrap();
            match call {
                Call::Read(a) => {
                    let desc = a.order.as_deref() == Some("desc");
                    let after = a.after.as_ref().and_then(Value::as_i64);
                    let kinds: Option<Vec<&str>> = a
                        .kinds
                        .as_ref()
                        .and_then(Value::as_array)
                        .map(|k| k.iter().filter_map(Value::as_str).collect());
                    let ids: Option<std::collections::HashSet<i64>> =
                        a.ids.as_ref().map(|ids| ids.iter().copied().collect());
                    let fits = |(id, r): &(&i64, &Value)| {
                        ids.as_ref().is_none_or(|ids| ids.contains(id))
                            && kinds
                                .as_ref()
                                .is_none_or(|k| k.contains(&r["kind"].as_str().unwrap_or("")))
                            && after.is_none_or(|x| if desc { **id < x } else { **id > x })
                    };
                    let mut all: Vec<(&i64, &Value)> = held.iter().collect();
                    if desc {
                        all.reverse();
                    }
                    let all: Vec<(&i64, &Value)> = all.into_iter().filter(fits).collect();
                    let limit = a
                        .limit
                        .map_or(all.len(), |l| usize::try_from(l).unwrap_or(0));
                    let page: Vec<&Value> = all.iter().take(limit).map(|(_, r)| *r).collect();
                    self.served.fetch_add(page.len(), Ordering::SeqCst);
                    let next = if all.len() > page.len() {
                        page.last().map_or(Value::Null, |r| r["id"].clone())
                    } else {
                        Value::Null
                    };
                    json!({"rows": page, "next": next, "total": all.len()})
                }
                Call::Append(a) => {
                    let n = a.rows.len();
                    held.extend(
                        a.rows
                            .into_iter()
                            .filter_map(|r| Some((r["id"].as_i64()?, r))),
                    );
                    json!({"appended": n})
                }
                Call::Prune(a) => json!({"pruned": a.ids.len()}),
                Call::Reflect(_) => json!({"sentence": "store"}),
            }
        }
    }

    /// `settled` calls each with a settle row of a large result, then two calls with no settle
    /// (one made in a task that is stored), all in one store.
    fn seeded(settled: i64) -> (BTreeMap<i64, Value>, i64) {
        let mut held = BTreeMap::new();
        let big = "r".repeat(2000);
        for i in 0..settled {
            let call = i * 2 + 1;
            held.insert(call, json!({"id": call, "kind": "call", "agent": "a", "verb": "v", "attempts": 1, "retries": 0}));
            held.insert(call + 1, json!({"id": call + 1, "kind": "settle", "parent": call, "attempts": 1, "outcome": {"status": "completed", "result": big}}));
        }
        let task = settled * 2 + 1;
        held.insert(task, json!({"id": task, "kind": "task", "verb": "slow"}));
        let (first, second) = (task + 1, task + 2);
        held.insert(first, json!({"id": first, "kind": "call", "agent": "a", "verb": "v", "attempts": 1, "retries": 0, "parent": task, "caller": "b"}));
        held.insert(second, json!({"id": second, "kind": "call", "agent": "a", "verb": "w", "attempts": 1, "retries": 0}));
        (held, first)
    }

    async fn kernel_over(held: BTreeMap<i64, Value>) -> (Arc<Kernel>, Arc<AtomicUsize>) {
        kernel_flushing(held, Arc::default()).await
    }

    /// [`kernel_over`], a flush landing beside a read of its store once `flush` is set.
    async fn kernel_flushing(
        held: BTreeMap<i64, Value>,
        flush: Arc<AtomicBool>,
    ) -> (Arc<Kernel>, Arc<AtomicUsize>) {
        let served = Arc::new(AtomicUsize::new(0));
        let mut reg = BundleRegistry::new();
        reg.register("told", Told::default());
        reg.register(
            "counting.store",
            Counting {
                held: Mutex::new(held),
                served: Arc::clone(&served),
                flush,
            },
        );
        crate::test_support::register_root_loader(&mut reg);
        let k = Arc::clone(
            &bootstrap(reg, BootstrapOptions::in_memory())
                .expect("boot")
                .kernel,
        );
        made(&k, "memory", "counting.store").await;
        crate::test_support::use_memory_store(&k, &AgentId::from("memory"));
        (k, served)
    }

    async fn made(k: &Arc<Kernel>, id: &str, module: &str) {
        let made = crate::test_support::send_settled(
            k,
            vec![Item::new("kernel", json!({"type": "create_agent", "parent_id": "kernel", "handler_module": module, "id": id}))],
        )
        .await
        .remove(0);
        assert!(made.result.get("error").is_none(), "{}", made.result);
    }

    crate::stand_in_verbs!(told_verbs {
        Told "reply" { re: Option<i64>, target: Option<String>, verb: Option<String>, status: Option<String>, result: Option<serde_json::Value> },
    });

    /// A receiver of replies, which keeps what it is told on the kernel.
    #[derive(Default)]
    struct Told;

    /// `(re, status)` of each reply told.
    #[derive(Default)]
    struct Replies(Mutex<Vec<(Option<i64>, Option<String>)>>);

    #[async_trait::async_trait]
    impl Handler for Told {
        type Call = told_verbs::Call;
        fn name(&self) -> &str {
            "told"
        }
        fn man(&self) -> &'static str {
            "A test receiver."
        }
        fn verbs(&self) -> &'static [crate::Verb] {
            told_verbs::VERBS
        }
        fn record(&self) -> &'static crate::RecordDecl {
            crate::fixture_record!()
        }
        async fn handle(
            &self,
            _id: &AgentId,
            call: Self::Call,
            k: &Arc<Kernel>,
        ) -> Result<Reply, BundleError> {
            if let told_verbs::Call::Told(a) = call {
                let told = k.extension::<Replies>("told");
                told.0.lock().unwrap().push((a.re, a.status));
            }
            Ok(Some(Value::Null))
        }
    }

    /// #1356: the store answers a read with the rows as they were when it began, and a flush
    /// lands beside it. A settle that flush takes out of RAM is in neither place for a reader
    /// that asks the store first: the ledger lists its outcome, a start delivers it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_settle_flushed_beside_a_read_is_read() {
        let flush = Arc::new(AtomicBool::new(false));
        for reads_the_ledger in [true, false] {
            // past the ids this kernel mints itself
            let (mut held, first) = seeded(50);
            held.get_mut(&first).unwrap()["reply_to"] = json!("told");
            let (k, _) = kernel_flushing(held, Arc::clone(&flush)).await;
            made(&k, "told", "told").await;
            // the settle a restart's cut writes for the call, in RAM until the flush
            k.settle_cut().await;
            flush.store(true, Ordering::SeqCst);
            if reads_the_ledger {
                let entries = k.ledger_entries().await.expect("the ledger reads");
                let call = entries.iter().find(|e| e["id"] == json!(first)).unwrap();
                assert_eq!(call["status"], json!("failed"), "{call:?}");
            } else {
                k.redeliver().await;
                let told = k.extension::<Replies>("told");
                let told = || told.0.lock().unwrap().clone();
                for _ in 0..400 {
                    if !told().is_empty() {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
                assert_eq!(told(), [(Some(first), Some("failed".to_string()))]);
            }
            assert!(!flush.load(Ordering::SeqCst), "a flush landed");
        }
    }

    /// A restart over a store of many settled calls with large results reads a window of its
    /// newest calls and what settles them, not the store: the calls with no settle are found
    /// and cut, and the rows read are a bounded number, not proportional to the store.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_restart_over_a_large_store_reads_a_bounded_number_of_rows() {
        let settled = i64::try_from(LEDGER_WINDOW).unwrap() * 3;
        let (held, first) = seeded(settled);
        let total = held.len();
        let (k, served) = kernel_over(held).await;
        k.settle_cut().await;
        let read = served.load(Ordering::SeqCst);
        assert!(
            read <= 2 * LEDGER_WINDOW + 10,
            "{read} rows read of {total}"
        );
        assert!(read * 2 < total, "{read} rows read of {total}");
        let cut: Vec<(i64, Option<String>, Option<String>)> = k
            .exec
            .lock()
            .cut
            .iter()
            .map(|(c, _, _)| (c.id, c.caller.clone(), c.task.clone()))
            .collect();
        assert_eq!(
            cut,
            vec![
                (first, Some("b".to_string()), Some("slow".to_string())),
                (first + 1, None, None)
            ]
        );
    }

    /// #1325: the whole start reads a bounded number of rows, the search for results not
    /// delivered before the stop included.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_start_over_a_large_store_reads_a_bounded_number_of_rows() {
        let settled = i64::try_from(LEDGER_WINDOW).unwrap() * 3;
        let (held, _) = seeded(settled);
        let total = held.len();
        let (k, served) = kernel_over(held).await;
        let mut patch = serde_json::Map::new();
        patch.insert("memory_store_id".to_string(), json!("memory"));
        let root = k.root().unwrap().id.clone();
        crate::test_support::update(&k, &root, patch);
        let out = k.start(false).await;
        assert_eq!(out["started"], json!(true), "{out}");
        let read = served.load(Ordering::SeqCst);
        assert!(
            read <= 4 * LEDGER_WINDOW + 20,
            "{read} rows read of {total}"
        );
    }

    /// The ledger projection reads the same window.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_ledger_reads_a_bounded_window_newest_first() {
        let settled = i64::try_from(LEDGER_WINDOW).unwrap() * 3;
        let (held, first) = seeded(settled);
        let total = held.len();
        let (k, served) = kernel_over(held).await;
        let entries = k.ledger_entries().await.expect("the ledger reads");
        let read = served.load(Ordering::SeqCst);
        assert!(
            read <= 2 * LEDGER_WINDOW + 10 && read * 2 < total,
            "{read} rows read of {total}"
        );
        // the window, and the kernel's own call of this test (made in RAM)
        assert!(
            (LEDGER_WINDOW..=LEDGER_WINDOW + 3).contains(&entries.len()),
            "{}",
            entries.len()
        );
        let status_of = |id: i64| {
            entries
                .iter()
                .find(|e| e["id"] == json!(id))
                .map(|e| e["status"].clone())
        };
        assert_eq!(status_of(first), Some(json!("in_flight")));
        assert_eq!(status_of(first + 1), Some(json!("in_flight")));
        assert_eq!(
            status_of(first - 3),
            Some(json!("completed")),
            "the newest settled call is listed"
        );
        assert_eq!(status_of(201), None, "an old call is outside the window");
    }

    /// A store holding fewer calls than the window is read whole, as before.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_small_store_is_read_whole() {
        let (held, first) = seeded(50);
        let (k, _) = kernel_over(held).await;
        let entries = k.ledger_entries().await.expect("the ledger reads");
        assert_eq!(entries.len(), 52);
        k.settle_cut().await;
        assert_eq!(k.exec.lock().cut.len(), 2);
        assert_eq!(k.exec.lock().cut[0].0.id, first);
    }
}

#[cfg(test)]
mod a_stop_over_a_stuck_store_tests {
    use crate::bootstrap::{bootstrap, BootstrapOptions};
    use crate::{AgentId, BundleError, BundleRegistry, Handler, Item, Kernel, Reply};
    use serde_json::json;
    use std::sync::Arc;

    crate::stand_in_verbs!(stuck_store_verbs {
        Read "read" { limit: Option<i64> },
        Append "append" { rows: Vec<serde_json::Value> },
    });

    /// A store whose every write (and so every flush of the execution rows) never answers.
    struct Stuck;

    #[async_trait::async_trait]
    impl Handler for Stuck {
        type Call = stuck_store_verbs::Call;
        fn name(&self) -> &str {
            "store"
        }
        fn man(&self) -> &'static str {
            "A test store whose writes never answer."
        }
        fn verbs(&self) -> &'static [crate::Verb] {
            stuck_store_verbs::VERBS
        }
        fn record(&self) -> &'static crate::RecordDecl {
            crate::fixture_record!()
        }
        async fn handle(
            &self,
            _id: &AgentId,
            call: Self::Call,
            _k: &Arc<Kernel>,
        ) -> Result<Reply, BundleError> {
            use stuck_store_verbs::Call;
            Ok(Some(match call {
                Call::Read(_) => json!({"rows": [], "next": null}),
                Call::Append(_) => std::future::pending().await,
                Call::Reflect(_) => json!({"sentence": "store"}),
            }))
        }
    }

    async fn kernel_with_rows_to_flush() -> Arc<Kernel> {
        let mut reg = BundleRegistry::new();
        reg.register("stuck.store", Stuck);
        crate::test_support::register_root_loader(&mut reg);
        let k = Arc::clone(
            &bootstrap(reg, BootstrapOptions::in_memory())
                .expect("boot")
                .kernel,
        );
        crate::test_support::send_settled(
            &k,
            vec![Item::new("kernel", json!({"type": "create_agent", "parent_id": "kernel", "handler_module": "stuck.store", "id": "memory"}))],
        )
        .await;
        crate::test_support::use_memory_store(&k, &AgentId::from("memory"));
        k.exec.lock().started = true;
        crate::test_support::send_settled(
            &k,
            vec![Item::new("memory", json!({"type": "reflect"}))],
        )
        .await;
        assert!(!k.rows.is_empty(), "rows wait for the flush");
        k
    }

    /// The bound a stop holds with a stuck store: each of its flush steps (the root's records,
    /// the last flush, the flusher's stop) gets the flush step limit and the walk its own, in
    /// virtual time here.
    fn bound() -> std::time::Duration {
        std::time::Duration::from_secs_f64(
            crate::kernel::FLUSH_STEP_TIMEOUT * 3.0 + crate::kernel::SHUTDOWN_VERB_TIMEOUT + 20.0,
        )
    }

    #[tokio::test(start_paused = true)]
    async fn a_stop_with_a_store_that_never_answers_returns_within_the_bound() {
        let k = kernel_with_rows_to_flush().await;
        let began = tokio::time::Instant::now();
        tokio::time::timeout(bound(), k.shutdown())
            .await
            .expect("the stop ends within its bound");
        assert!(began.elapsed() <= bound());
    }

    #[tokio::test(start_paused = true)]
    async fn a_hurried_stop_with_a_store_that_never_answers_returns_within_the_bound() {
        let k = kernel_with_rows_to_flush().await;
        k.hurry_shutdown();
        tokio::time::timeout(bound(), k.shutdown())
            .await
            .expect("the hurried stop ends within its bound");
    }
}

#[cfg(test)]
mod a_bound_not_written_tests {
    use crate::test_support::declared_fixtures::store_verbs::Call;
    use crate::test_support::{boot_root, register_root_loader, wire_fake_store, FakeStore};
    use crate::{Agent, AgentId, BundleError, BundleRegistry, Handler, Kernel, Reply, StorageMode};
    use serde_json::{json, Map, Value};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use tokio::sync::{Notify, Semaphore};

    /// The fake file store, with the ROOT record's write failing (a full disk) or held until
    /// `gate` is closed (a slow disk), as the test says.
    struct RootStore {
        inner: FakeStore,
        fail: Arc<AtomicBool>,
        /// Every CHILD record's write refused (a folder the store does not allow).
        fail_child: Arc<AtomicBool>,
        hold: Arc<AtomicBool>,
        gate: Arc<Semaphore>,
        entered: Arc<Notify>,
        /// The child whose record write alone is refused.
        fail_one: Arc<std::sync::Mutex<String>>,
        /// Why a start from the disk is refused, tried each time a file was renamed into
        /// place or a folder removed.
        dead: Arc<std::sync::Mutex<Vec<String>>>,
        /// The files renamed into place, in order.
        wrote: Arc<std::sync::Mutex<Vec<String>>>,
    }

    #[async_trait::async_trait]
    impl Handler for RootStore {
        type Call = Call;
        fn man(&self) -> &'static str {
            "A test stand-in."
        }
        fn name(&self) -> &str {
            "file_bridge"
        }
        fn verbs(&self) -> &'static [crate::Verb] {
            crate::test_support::declared_fixtures::store_verbs::VERBS
        }
        fn record(&self) -> &'static crate::RecordDecl {
            crate::fixture_record!()
        }
        async fn handle(
            &self,
            id: &AgentId,
            call: Call,
            k: &Arc<Kernel>,
        ) -> Result<Reply, BundleError> {
            self.inner.handle(id, call, k).await
        }
        async fn handle_binary(
            &self,
            id: &AgentId,
            call: Call,
            body: Option<crate::Blob>,
            k: &Arc<Kernel>,
        ) -> Result<(Reply, Option<crate::Blob>), BundleError> {
            let header = call.payload();
            let what = match &call {
                Call::Rename(a) => Some(format!("{} written", a.new_path)),
                Call::Delete(a) => Some(format!("{} removed", a.path)),
                _ => None,
            };
            let root_write = header.get("type").and_then(Value::as_str) == Some("write_stream")
                && header
                    .get("path")
                    .and_then(Value::as_str)
                    .is_some_and(|p| p.starts_with("agent.yaml"));
            let child_write = header.get("type").and_then(Value::as_str) == Some("write_stream")
                && header
                    .get("path")
                    .and_then(Value::as_str)
                    .is_some_and(|p| p.contains("/agent.yaml") && !p.starts_with("agent.yaml"));
            let one = format!("agents/{}/agent.yaml", self.fail_one.lock().unwrap());
            let one = header
                .get("path")
                .and_then(Value::as_str)
                .is_some_and(|p| p.contains(&one));
            if child_write && (one || self.fail_child.load(Ordering::SeqCst)) {
                return Ok((Some(json!({"error": "this folder is not allowed"})), None));
            }
            if root_write && self.fail.load(Ordering::SeqCst) {
                return Ok((Some(json!({"error": "no space left on device"})), None));
            }
            if root_write && self.hold.load(Ordering::SeqCst) {
                self.entered.notify_one();
                // closed ⇒ `Err` at once: the gate is open
                let _ = self.gate.acquire().await;
            }
            if let Call::Rename(a) = &call {
                self.wrote.lock().unwrap().push(a.new_path.clone());
            }
            let out = self.inner.handle_binary(id, call, body, k).await;
            if let Some(what) = what {
                if let Err(why) = start_from(&self.inner.root) {
                    self.dead.lock().unwrap().push(format!("{what}: {why}"));
                }
            }
            out
        }
    }

    /// The bundles of [`disk_kernel`] but its store.
    fn bundles() -> BundleRegistry {
        let mut reg = BundleRegistry::new();
        register_root_loader(&mut reg);
        reg.register("keep.store", Keep::default());
        reg.register("flush_on_delete", FlushOnDelete);
        reg
    }

    /// The tree a start would load from the records under `dir` now, or why it is refused.
    fn start_from(dir: &Path) -> Result<Kernel, String> {
        use crate::persistence::{read_record_clamped, walk_tree};
        let mut k = Kernel::new();
        k.bundles = bundles();
        crate::test_support::register_fake_store(&mut k.bundles, dir);
        let Some(root) = read_record_clamped(dir, "agent.yaml", &mut vec![])? else {
            return Ok(k);
        };
        let id = root["id"].clone();
        let mut records = vec![Value::Object(root)];
        walk_tree(dir, "agents", &id, &mut records, "agents", &mut vec![])?;
        let records = records.iter().filter_map(|r| r.as_object().cloned());
        k.load_records(records.collect())
            .map_err(|e| e.to_string())?;
        Ok(k)
    }

    struct Disk {
        k: Arc<Kernel>,
        dir: PathBuf,
        fail: Arc<AtomicBool>,
        fail_child: Arc<AtomicBool>,
        hold: Arc<AtomicBool>,
        gate: Arc<Semaphore>,
        entered: Arc<Notify>,
        fail_one: Arc<std::sync::Mutex<String>>,
        dead: Arc<std::sync::Mutex<Vec<String>>>,
        wrote: Arc<std::sync::Mutex<Vec<String>>>,
    }

    /// An agent whose delete hook has the pending records written, as any other agent's work
    /// going on meanwhile would.
    struct FlushOnDelete;

    #[async_trait::async_trait]
    impl Handler for FlushOnDelete {
        type Call = crate::test_support::NoCall;
        fn man(&self) -> &'static str {
            "A test stand-in."
        }
        fn name(&self) -> &str {
            "flush_on_delete"
        }
        fn verbs(&self) -> &'static [crate::Verb] {
            crate::test_support::no_verbs()
        }
        fn record(&self) -> &'static crate::RecordDecl {
            crate::fixture_record!()
        }
        async fn handle(
            &self,
            _id: &AgentId,
            _call: Self::Call,
            _k: &Arc<Kernel>,
        ) -> Result<Reply, BundleError> {
            Ok(None)
        }
        async fn on_delete(&self, _id: &AgentId, k: &Arc<Kernel>) -> Result<(), BundleError> {
            k.flush_records().await;
            Ok(())
        }
    }

    /// A started kernel whose root record is written through [`RootStore`] under `dir`, its
    /// bound written once.
    async fn disk_kernel(dir: &Path) -> Disk {
        let (fail, hold) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let fail_child = Arc::new(AtomicBool::new(false));
        let (gate, entered) = (Arc::new(Semaphore::new(0)), Arc::new(Notify::new()));
        let (fail_one, dead) = (Arc::default(), Arc::default());
        let wrote: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
        let mut kernel = Kernel::with_storage(StorageMode::Disk {
            state_dir: dir.join(".fantastic"),
            work_dir: dir.to_path_buf(),
        });
        let mut reg = bundles();
        reg.register(
            "file_bridge.tools",
            RootStore {
                inner: FakeStore {
                    root: dir.to_path_buf(),
                },
                fail: Arc::clone(&fail),
                fail_child: Arc::clone(&fail_child),
                hold: Arc::clone(&hold),
                gate: Arc::clone(&gate),
                entered: Arc::clone(&entered),
                fail_one: Arc::clone(&fail_one),
                dead: Arc::clone(&dead),
                wrote: Arc::clone(&wrote),
            },
        );
        kernel.bundles = reg;
        let k = Arc::new(kernel);
        let root = Agent::new(
            AgentId::from("kernel_state"),
            Some("kernel_state.tools".to_string()),
            None,
            Map::new(),
            dir.to_path_buf(),
            false,
        );
        crate::test_support::register(&k, Arc::clone(&root));
        k.set_root(root);
        boot_root(&k).await;
        wire_fake_store(&k, dir).await;
        // the bound goes to the root record, as `kernel_start` puts it there
        let mut patch = Map::new();
        patch.insert("next_id".to_string(), Value::from(k.rows.id_reserved()));
        k.update(&AgentId::from("kernel_state"), patch);
        k.flush_records().await;
        k.exec.lock().started = true;
        let first = k.secure_bound().await.expect("the first bound is written");
        assert_eq!(next_id_on_disk(dir), first);
        Disk {
            k,
            dir: dir.to_path_buf(),
            fail,
            fail_child,
            hold,
            gate,
            entered,
            fail_one,
            dead,
            wrote,
        }
    }

    crate::stand_in_verbs!(keep_store_verbs {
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

    /// A memory store that keeps the ids of the rows it is given, and reads nothing back.
    #[derive(Default)]
    struct Keep {
        ids: Arc<std::sync::Mutex<Vec<i64>>>,
    }

    #[async_trait::async_trait]
    impl Handler for Keep {
        type Call = keep_store_verbs::Call;
        fn man(&self) -> &'static str {
            "A test stand-in."
        }
        fn name(&self) -> &str {
            "store"
        }
        fn verbs(&self) -> &'static [crate::Verb] {
            keep_store_verbs::VERBS
        }
        fn record(&self) -> &'static crate::RecordDecl {
            crate::fixture_record!()
        }
        async fn handle(
            &self,
            _id: &AgentId,
            call: Self::Call,
            _k: &Arc<Kernel>,
        ) -> Result<Reply, BundleError> {
            use keep_store_verbs::Call;
            Ok(Some(match call {
                Call::Append(a) => {
                    self.ids
                        .lock()
                        .unwrap()
                        .extend(a.rows.iter().filter_map(|r| r["id"].as_i64()));
                    json!({"appended": a.rows.len()})
                }
                Call::Read(_) => json!({"rows": [], "next": null}),
                Call::Prune(a) => json!({"pruned": a.ids.len()}),
                Call::Reflect(_) => json!({"sentence": "store"}),
            }))
        }
    }

    /// The `next_id` the root record on disk holds.
    fn next_id_on_disk(dir: &Path) -> i64 {
        let text = std::fs::read_to_string(dir.join("agent.yaml")).expect("the root record");
        text.lines()
            .find_map(|l| l.strip_prefix("next_id:"))
            .and_then(|v| v.trim().parse().ok())
            .expect("next_id in the root record")
    }

    /// Mint until a new block is reserved; its bound.
    fn new_block(k: &Kernel) -> i64 {
        let before = k.rows.id_reserved();
        while k.rows.id_reserved() == before {
            k.mint_id();
        }
        k.rows.id_reserved()
    }

    /// #1153: a root record write the store refuses (a full disk) is not taken as saved:
    /// the bound stays unmarked, and the next try writes the root again.
    #[tokio::test]
    async fn a_failed_root_write_leaves_the_bound_unsaved_and_the_next_try_writes_it() {
        let tmp = tempfile::TempDir::new().unwrap();
        let d = disk_kernel(tmp.path()).await;
        d.fail.store(true, Ordering::SeqCst);
        let bound = new_block(&d.k);
        assert!(
            d.k.secure_bound().await.is_err(),
            "a refused root write is an error"
        );
        assert!(
            d.k.exec.lock().durable_bound < bound,
            "the bound is not marked saved"
        );
        assert!(next_id_on_disk(&d.dir) < bound);
        d.fail.store(false, Ordering::SeqCst);
        assert_eq!(
            d.k.secure_bound().await,
            Ok(bound),
            "the next try writes the root"
        );
        assert_eq!(d.k.exec.lock().durable_bound, bound);
        assert_eq!(next_id_on_disk(&d.dir), bound);
        d.k.shutdown().await;
    }

    /// #1153: a root write cut part way (a slow disk; the flush given up on) is not taken as
    /// saved, and the record it took goes back on the queue: the next try writes it.
    #[tokio::test]
    async fn a_cut_root_write_leaves_the_bound_unsaved_and_the_next_try_writes_it() {
        let tmp = tempfile::TempDir::new().unwrap();
        let d = disk_kernel(tmp.path()).await;
        d.hold.store(true, Ordering::SeqCst);
        let bound = new_block(&d.k);
        let cut = tokio::select! {
            r = d.k.secure_bound() => Some(r),
            () = d.entered.notified() => None,
        };
        assert!(
            cut.is_none(),
            "the root write is held: the try is cut mid-write"
        );
        assert!(
            d.k.exec.lock().durable_bound < bound,
            "the bound is not marked saved"
        );
        d.hold.store(false, Ordering::SeqCst);
        d.gate.close();
        assert_eq!(
            d.k.secure_bound().await,
            Ok(bound),
            "the next try writes the root again"
        );
        assert_eq!(d.k.exec.lock().durable_bound, bound);
        assert_eq!(next_id_on_disk(&d.dir), bound);
        d.k.shutdown().await;
    }

    /// #1420: a row under the bound on disk is stored while the root's write of the next
    /// block is still going on; a row past it waits for that write.
    #[tokio::test]
    async fn a_row_under_the_written_bound_does_not_wait_for_the_next_block() {
        let tmp = tempfile::TempDir::new().unwrap();
        let d = disk_kernel(tmp.path()).await;
        operator(&d.k, vec![create("kernel", "memory", "keep.store")]).await;
        d.k.flush_records().await;
        crate::test_support::use_memory_store(&d.k, &AgentId::from("memory"));
        let _ = d.k.flush_executions().await;
        let on_disk = next_id_on_disk(&d.dir);
        let put = || {
            let mut row = Map::new();
            row.insert("kind".to_string(), Value::from("probe"));
            d.k.rows_put(&AgentId::from("memory"), row).expect("put")
        };
        d.hold.store(true, Ordering::SeqCst);
        let _ = new_block(&d.k);
        let under = put();
        assert!(under < on_disk, "{under} is under {on_disk}");
        let out = tokio::time::timeout(std::time::Duration::from_secs(5), d.k.flush_executions())
            .await
            .expect("the flush waited for the root's write");
        assert!(out.get("error").is_none(), "{out}");
        assert!(!d.k.rows.contains(under), "the row is stored");
        // past the bound on disk, with one more row under it
        let under = put();
        while d.k.rows.next_id() < on_disk {
            let _ = d.k.rows.mint();
        }
        let past = put();
        let flush = tokio::spawn({
            let k = Arc::clone(&d.k);
            async move { k.flush_executions().await }
        });
        d.entered.notified().await;
        let stored = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while d.k.rows.contains(under) {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        });
        stored.await.expect("the row under the bound is stored");
        assert!(d.k.rows.contains(past), "the one past it waits");
        d.hold.store(false, Ordering::SeqCst);
        d.gate.close();
        let out = flush.await.expect("the flush");
        assert!(out.get("error").is_none(), "{out}");
        assert!(!d.k.rows.contains(past), "stored once its block is written");
        assert!(next_id_on_disk(&d.dir) > past);
        d.k.shutdown().await;
    }

    /// #1420: the root's record goes ahead of the records queued before it, also when it is
    /// queued while a drain is at work.
    #[tokio::test]
    async fn the_root_record_is_written_ahead_of_the_others() {
        let tmp = tempfile::TempDir::new().unwrap();
        let d = disk_kernel(tmp.path()).await;
        d.wrote.lock().unwrap().clear();
        d.hold.store(true, Ordering::SeqCst);
        let new = ["a", "b", "c"].map(|id| create("kernel", id, "keep.store"));
        operator(&d.k, new.to_vec()).await;
        new_block(&d.k);
        let drain = tokio::spawn({
            let k = Arc::clone(&d.k);
            async move { k.flush_records().await }
        });
        d.entered.notified().await;
        // the root is being written: its next block is queued behind the three
        let bound = new_block(&d.k);
        d.hold.store(false, Ordering::SeqCst);
        d.gate.close();
        drain.await.expect("the drain");
        let wrote = d.wrote.lock().unwrap().clone();
        let records: Vec<&str> = wrote
            .iter()
            .map(String::as_str)
            .filter(|p| p.ends_with("agent.yaml"))
            .collect();
        assert_eq!(
            records,
            [
                "agent.yaml",
                "agent.yaml",
                "agents/a/agent.yaml",
                "agents/b/agent.yaml",
                "agents/c/agent.yaml"
            ]
        );
        assert_eq!(next_id_on_disk(&d.dir), bound);
        d.k.shutdown().await;
    }

    /// The operator's calls, each answered with no error.
    async fn operator(k: &Arc<Kernel>, payloads: Vec<Value>) {
        for p in payloads {
            let out =
                crate::test_support::send_settled(k, vec![crate::Item::new("kernel", p.clone())])
                    .await
                    .remove(0)
                    .result;
            assert!(out.get("error").is_none(), "{p}: {out}");
        }
    }

    fn create(parent: &str, id: &str, bundle: &str) -> Value {
        json!({"type": "create_agent", "parent_id": parent, "handler_module": bundle, "id": id})
    }

    /// #1324, #1274: a child record that did not land is written with the next rows the
    /// flusher stores, no other record having changed.
    #[tokio::test]
    async fn a_record_that_did_not_land_is_written_after_the_next_stored_rows() {
        let tmp = tempfile::TempDir::new().unwrap();
        let d = disk_kernel(tmp.path()).await;
        operator(&d.k, vec![create("kernel", "memory", "keep.store")]).await;
        d.k.flush_records().await;
        crate::test_support::use_memory_store(&d.k, &AgentId::from("memory"));
        let flusher = tokio::spawn(Arc::clone(&d.k).flusher());
        d.fail_child.store(true, Ordering::SeqCst);
        operator(&d.k, vec![create("kernel", "late", "keep.store")]).await;
        // the writer's own try, then nothing of its queue wakes it again
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        assert!(d.k.record_write_failed(&AgentId::from("late")));
        d.fail_child.store(false, Ordering::SeqCst);
        let mut row = Map::new();
        row.insert("kind".to_string(), Value::from("probe"));
        d.k.rows_put(&AgentId::from("memory"), row).expect("put");
        let record = d.dir.join("agents/late/agent.yaml");
        let written = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while !record.exists() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await;
        assert!(written.is_ok(), "the record was not tried again");
        flusher.abort();
        d.k.shutdown().await;
    }

    /// #1324: whenever the process is killed, the next start loads the records on disk: a
    /// line lands after the record of the agent it is on, and a deleted agent's folder goes
    /// after the lines on it.
    #[tokio::test]
    async fn a_start_after_any_write_finds_every_agent_a_line_names() {
        let tmp = tempfile::TempDir::new().unwrap();
        let d = disk_kernel(tmp.path()).await;
        let gives = |to: &str| json!({"type": "update_agent", "id": "holder", "can": {to: {"call": ["reflect"]}}});
        let held = || std::fs::read_to_string(d.dir.join("agents/holder/agent.yaml")).unwrap();
        let dead = || std::mem::take(&mut *d.dead.lock().unwrap());
        operator(&d.k, vec![create("kernel", "holder", "keep.store")]).await;
        d.k.flush_records().await;

        // the holder is queued first, then the agents (one under another) its line names
        operator(
            &d.k,
            vec![
                json!({"type": "update_agent", "id": "holder", "note": "queued first"}),
                create("kernel", "top", "keep.store"),
                create("top", "leaf", "keep.store"),
                create("top", "slow", "flush_on_delete"),
                gives("leaf"),
            ],
        )
        .await;
        d.k.flush_records().await;
        assert_eq!(dead(), Vec::<String>::new(), "made, then named");
        assert!(held().contains("leaf"), "{}", held());

        // the records are written in the middle of the delete of a tree
        operator(&d.k, vec![json!({"type": "delete_agent", "id": "top"})]).await;
        d.k.flush_records().await;
        assert_eq!(dead(), Vec::<String>::new(), "a tree deleted");
        assert!(!d.dir.join("agents/top").exists());

        // the holder's write fails while the agent it named goes
        operator(
            &d.k,
            vec![create("kernel", "kept", "keep.store"), gives("kept")],
        )
        .await;
        d.k.flush_records().await;
        d.fail_child.store(true, Ordering::SeqCst);
        operator(&d.k, vec![json!({"type": "delete_agent", "id": "kept"})]).await;
        d.k.flush_records().await;
        d.fail_child.store(false, Ordering::SeqCst);
        d.k.flush_records().await;
        assert_eq!(dead(), Vec::<String>::new(), "a write that failed");
        assert!(!d.dir.join("agents/kept").exists());
        d.k.shutdown().await;
    }

    /// #1324: a child's line is on disk only while its parent's record there holds it, through
    /// a create, a widening, a narrowing over three levels and a delete, whatever the order
    /// the records were queued in; the whole of it is on disk at the end.
    #[tokio::test]
    async fn a_start_after_any_write_finds_no_line_over_its_parents_cap() {
        let tmp = tempfile::TempDir::new().unwrap();
        let d = disk_kernel(tmp.path()).await;
        let calls = |t: &str, verbs: Value| json!({ t: { "call": verbs } });
        let made = |parent: &str, id: &str, can: Value| {
            let mut c = create(parent, id, "keep.store");
            c["can"] = can;
            c
        };
        let set = |id: &str, can: Value| json!({"type": "update_agent", "id": id, "can": can});
        let touched = |id: &str| json!({"type": "update_agent", "id": id, "note": "queued first"});
        let makes = |b: &str| json!({"s": {"create": {"who": ["*"], "what": {b: {"*": "*"}}}}});
        let steps: Vec<(&str, Vec<Value>)> = vec![
            (
                "made before the agent the lines are on",
                vec![
                    made("kernel", "p", json!({})),
                    create("kernel", "s", "keep.store"),
                    set("p", calls("s", json!(["read"]))),
                    made("p", "c", calls("s", json!(["read"]))),
                    made("c", "g", calls("s", json!(["read"]))),
                ],
            ),
            (
                "widened, the child queued first",
                vec![
                    touched("g"),
                    touched("c"),
                    set("p", calls("s", json!(["read", "append"]))),
                    set("c", calls("s", json!(["read", "append"]))),
                    set("g", calls("s", json!(["read", "append"]))),
                ],
            ),
            (
                "one verb for another, the parent queued first",
                vec![
                    touched("p"),
                    touched("c"),
                    set("p", calls("s", json!(["append", "prune"]))),
                    set("c", calls("s", json!(["append", "prune"]))),
                ],
            ),
            (
                "every verb",
                vec![
                    set("p", calls("s", json!(["*"]))),
                    set("c", calls("s", json!(["*"]))),
                ],
            ),
            (
                "one level for another",
                vec![
                    touched("p"),
                    set("p", makes("keep.store")),
                    set("c", makes("keep.store")),
                    set("g", makes("keep.store")),
                ],
            ),
            (
                "one bundle for another",
                vec![
                    touched("p"),
                    set("p", makes("flush_on_delete")),
                    set("c", makes("flush_on_delete")),
                ],
            ),
            (
                "narrowed, the parent queued first",
                vec![
                    set("p", calls("s", json!(["*"]))),
                    set("c", calls("s", json!(["read"]))),
                    set("g", calls("s", json!(["read"]))),
                    touched("p"),
                    set("p", json!({})),
                ],
            ),
            (
                "lines on each other, all deleted",
                vec![
                    create("s", "leaf", "keep.store"),
                    set("p", calls("s", json!(["read"]))),
                    set("c", calls("leaf", json!(["read"]))),
                    set("s", calls("g", json!(["read"]))),
                ],
            ),
            (
                "deleted",
                vec![
                    touched("p"),
                    json!({"type": "delete_agent", "id": "s"}),
                    json!({"type": "delete_agent", "id": "p"}),
                ],
            ),
        ];
        for (step, calls) in steps {
            operator(&d.k, calls).await;
            d.k.flush_records().await;
            let refused = std::mem::take(&mut *d.dead.lock().unwrap());
            assert_eq!(refused, Vec::<String>::new(), "{step}");
            let disk = start_from(&d.dir).expect("loads");
            for id in ["p", "c", "g", "s"] {
                let can = |k: &Kernel| {
                    let a = k.resolve_target(id)?;
                    Some(a.record().meta.get("can").cloned().unwrap_or(json!({})))
                };
                assert_eq!(can(&disk), can(&d.k), "{step}: {id}");
            }
        }
        d.k.shutdown().await;
    }

    /// #1324: a record that cannot be written holds back the folder of the agent it still
    /// names on disk, and no other: any other deleted agent is gone after a stop.
    #[tokio::test]
    async fn a_record_that_cannot_be_written_holds_back_only_the_folder_it_names() {
        let tmp = tempfile::TempDir::new().unwrap();
        let d = disk_kernel(tmp.path()).await;
        let mut stuck = create("kernel", "stuck", "keep.store");
        stuck["can"] = json!({"named": {"call": ["read"]}});
        operator(
            &d.k,
            vec![
                create("kernel", "gone", "keep.store"),
                create("gone", "under", "keep.store"),
                create("kernel", "above", "keep.store"),
                create("above", "named", "keep.store"),
                stuck,
            ],
        )
        .await;
        d.k.flush_records().await;
        *d.fail_one.lock().unwrap() = "stuck".to_string();
        operator(
            &d.k,
            vec![
                json!({"type": "delete_agent", "id": "gone"}),
                json!({"type": "delete_agent", "id": "above"}),
            ],
        )
        .await;
        d.k.flush_records().await;
        d.k.shutdown().await;
        assert!(!d.dir.join("agents/gone").exists());
        assert!(d.dir.join("agents/above/agents/named/agent.yaml").exists());
        assert_eq!(*d.dead.lock().unwrap(), Vec::<String>::new());
    }

    /// #1323: a start whose record store is not there (its record sits under an agent this
    /// runtime has no bundle for) stores no execution row: the root's counter cannot be
    /// written, so the next start would hand the same ids out again.
    #[tokio::test]
    async fn no_row_is_stored_when_the_record_store_did_not_load() {
        let tmp = tempfile::TempDir::new().unwrap();
        let state = tmp.path().join(".fantastic");
        for (dir, text) in [
            ("", "id: kernel_state\nhandler_module: kernel_state.tools\nstore_id: store\nmemory_store_id: memory\nguid: g\nnext_id: 100\n"),
            ("agents/memory", "id: memory\nhandler_module: keep.store\n"),
            ("agents/old", "id: old\nhandler_module: gone.tools\n"),
            ("agents/old/agents/store", "id: store\nhandler_module: file_bridge.tools\nroot: '@state'\nallow:\n  - .\n"),
        ] {
            std::fs::create_dir_all(state.join(dir)).unwrap();
            std::fs::write(state.join(dir).join("agent.yaml"), text).unwrap();
        }
        let ids: Arc<std::sync::Mutex<Vec<i64>>> = Arc::default();
        let mut reg = BundleRegistry::new();
        register_root_loader(&mut reg);
        reg.register(
            "keep.store",
            Keep {
                ids: Arc::clone(&ids),
            },
        );
        crate::test_support::register_fake_store(&mut reg, &state);
        let opts = crate::bootstrap::BootstrapOptions::one_shot(&state, tmp.path());
        let k = crate::bootstrap::bootstrap(reg, opts).expect("boot").kernel;
        assert!(!k.exists("store"));
        let started = k.start(true).await;
        assert_eq!(started["started"], true, "{started}");
        operator(&k, vec![json!({"type": "reflect"})]).await;
        let out = k.flush_executions().await;
        k.shutdown().await;
        assert_eq!(*ids.lock().unwrap(), Vec::<i64>::new(), "no row is stored");
        assert_eq!(next_id_on_disk(&state), 100);
        assert!(out.get("error").is_some(), "the flush says why: {out}");
    }

    /// #1153: a child record the store will not write (a folder its `allow` list does not
    /// cover) does not stop the rows: only the root's write gates the id bound, the child
    /// stays queued for the record writer, and the flush stores the rows.
    #[tokio::test]
    async fn an_unwritable_child_record_does_not_stop_the_rows() {
        let tmp = tempfile::TempDir::new().unwrap();
        let d = disk_kernel(tmp.path()).await;
        crate::test_support::send_settled(
            &d.k,
            vec![
                crate::Item::new("kernel", json!({"type": "create_agent", "parent_id": "kernel", "handler_module": "keep.store", "id": "memory"})),
            ],
        )
        .await;
        d.k.flush_records().await;
        crate::test_support::use_memory_store(&d.k, &AgentId::from("memory"));
        d.fail_child.store(true, Ordering::SeqCst);
        // a child record to write, and a new block for the root, with a row of it
        crate::test_support::send_settled(
            &d.k,
            vec![crate::Item::new("kernel", json!({"type": "create_agent", "parent_id": "kernel", "handler_module": "keep.store", "id": "unwritable"}))],
        )
        .await;
        let on_disk = next_id_on_disk(&d.dir);
        while d.k.rows.next_id() < on_disk {
            d.k.mint_id();
        }
        let bound = d.k.rows.id_reserved();
        let mut row = Map::new();
        row.insert("kind".to_string(), Value::from("probe"));
        d.k.rows_put(&AgentId::from("memory"), row).expect("put");
        let out = d.k.flush_executions().await;
        assert!(
            out.get("error").is_none(),
            "one child record that cannot be written stops no row: {out}"
        );
        assert!(
            d.k.rows.is_empty(),
            "the rows landed: {} held",
            d.k.rows.len()
        );
        assert_eq!(
            next_id_on_disk(&d.dir),
            bound,
            "the root's bound was written"
        );
        assert!(d.k.exec.lock().durable_bound >= bound);
        assert!(
            d.k.record_write_failed(&AgentId::from("unwritable")),
            "the child is queued again"
        );
        d.fail_child.store(false, Ordering::SeqCst);
        d.k.shutdown().await;
    }

    /// #1153: `update` changes the root's meta before it queues the root's write. A flush in
    /// that gap finds the new bound on the meta and nothing queued: it marks only the bound
    /// the root's landed write carried, which is the one on disk.
    #[tokio::test]
    async fn a_bound_on_the_meta_but_not_queued_yet_is_not_marked_saved() {
        let tmp = tempfile::TempDir::new().unwrap();
        let d = disk_kernel(tmp.path()).await;
        let before = d.k.rows.id_reserved();
        while d.k.rows.id_reserved() == before {
            let _ = d.k.rows.mint();
        }
        // the meta holds the new block; its write is not queued yet
        let mut patch = Map::new();
        patch.insert("next_id".to_string(), Value::from(d.k.rows.id_reserved()));
        d.k.root().expect("root").update_meta(patch);
        let marked = d.k.secure_bound().await.expect("the flush goes on");
        let on_disk = next_id_on_disk(&d.dir);
        assert!(
            marked <= on_disk,
            "the bound marked ({marked}) is on the root record ({on_disk})"
        );
        assert!(
            d.k.exec.lock().durable_bound <= on_disk,
            "a bound the root record does not hold ({}) is marked saved ({on_disk} on disk)",
            d.k.exec.lock().durable_bound
        );
        d.k.shutdown().await;
    }

    /// #1153: a row whose id is past the bound the root holds on disk is not stored: it stays
    /// held until a flush has written its block to the root, and is stored then.
    #[tokio::test]
    async fn a_row_past_the_written_bound_stays_held_until_the_root_holds_its_block() {
        let tmp = tempfile::TempDir::new().unwrap();
        let d = disk_kernel(tmp.path()).await;
        crate::test_support::send_settled(
            &d.k,
            vec![crate::Item::new("kernel", json!({"type": "create_agent", "parent_id": "kernel", "handler_module": "keep.store", "id": "memory"}))],
        )
        .await;
        d.k.flush_records().await;
        crate::test_support::use_memory_store(&d.k, &AgentId::from("memory"));
        let _ = d.k.flush_executions().await;
        let on_disk = next_id_on_disk(&d.dir);
        // a block reserved, not on the root yet, and a row of it
        while d.k.rows.next_id() <= on_disk {
            let _ = d.k.rows.mint();
        }
        let mut row = Map::new();
        row.insert("kind".to_string(), Value::from("probe"));
        let rid =
            d.k.rows_put(&AgentId::from("kernel_state"), row)
                .expect("put");
        assert!(
            rid >= on_disk,
            "the row ({rid}) is past the bound on disk ({on_disk})"
        );
        let _ = d.k.flush_executions().await;
        assert!(
            d.k.rows.contains(rid),
            "a row past the bound on disk is not stored"
        );
        // the block goes to the root: the next flush writes it, then stores the row
        d.k.persist_bound(Some(d.k.rows.id_reserved()));
        let _ = d.k.flush_executions().await;
        assert!(next_id_on_disk(&d.dir) > rid);
        assert!(
            !d.k.rows.contains(rid),
            "the row is stored once its block is on the root"
        );
        d.k.shutdown().await;
    }

    /// #1153: a deleted agent whose last record write did not land leaves the list of
    /// failed writes: nothing asks for it any more, and the list does not keep it.
    #[tokio::test]
    async fn a_deleted_agent_leaves_the_failed_writes() {
        let tmp = tempfile::TempDir::new().unwrap();
        let d = disk_kernel(tmp.path()).await;
        d.fail_child.store(true, Ordering::SeqCst);
        crate::test_support::send_settled(
            &d.k,
            vec![crate::Item::new("kernel", json!({"type": "create_agent", "parent_id": "kernel", "handler_module": "keep.store", "id": "unwritable"}))],
        )
        .await;
        d.k.flush_records().await;
        assert!(
            d.k.record_write_failed(&AgentId::from("unwritable")),
            "its write did not land"
        );
        let gone = crate::test_support::send_settled(
            &d.k,
            vec![crate::Item::new(
                "kernel",
                json!({"type": "delete_agent", "id": "unwritable"}),
            )],
        )
        .await
        .remove(0);
        assert!(gone.result.get("error").is_none(), "{}", gone.result);
        d.fail_child.store(false, Ordering::SeqCst);
        d.k.flush_records().await;
        assert!(
            !d.k.record_write_failed(&AgentId::from("unwritable")),
            "a deleted agent is not kept as a failed write"
        );
        d.k.shutdown().await;
    }

    /// #1153: a block reserved under the rows lock but not on the root yet (a mint between
    /// its reservation and its root update) is not marked saved by a flush running in that
    /// gap: the bound marked is the one the root holds, and the root record carries it.
    #[tokio::test]
    async fn a_block_reserved_but_not_on_the_root_yet_is_not_marked_saved() {
        let tmp = tempfile::TempDir::new().unwrap();
        let d = disk_kernel(tmp.path()).await;
        let before = d.k.rows.id_reserved();
        // the reservation alone, as a mint makes it before its root update
        while d.k.rows.id_reserved() == before {
            let _ = d.k.rows.mint();
        }
        let marked = d.k.secure_bound().await.expect("the flush goes on");
        let on_disk = next_id_on_disk(&d.dir);
        assert!(
            marked <= on_disk,
            "the bound marked ({marked}) is on the root record ({on_disk})"
        );
        assert!(
            d.k.exec.lock().durable_bound <= on_disk,
            "a bound the root record does not hold ({}) is marked saved ({on_disk} on disk)",
            d.k.exec.lock().durable_bound
        );
        d.k.shutdown().await;
    }
}

#[cfg(test)]
mod a_lost_record_tests {
    //! #1267: a store that refuses rows on its own, a prune between a recall's reads, a
    //! recall that settles a call as outcome unknown.
    use crate::bootstrap::{bootstrap, BootstrapOptions};
    use crate::{AgentId, BundleError, BundleRegistry, Handler, Item, Kernel, Reply, Status};
    use serde_json::{json, Value};
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

    crate::stand_in_verbs!(filtered_store_verbs {
        Read "read" {
            limit: Option<i64>,
            after: Option<serde_json::Value>,
            kinds: Option<Vec<serde_json::Value>>,
            ids: Option<Vec<i64>>,
            r#match: Option<serde_json::Map<String, serde_json::Value>>,
        },
        Append "append" { rows: Vec<serde_json::Value> },
        Prune "prune" { ids: Vec<i64> },
    });

    /// A store that keeps rows by id and reads them as a memory store does (`ids`,
    /// `kinds`, `match`, `after`, `limit`).
    #[derive(Default, Clone)]
    struct Filtered {
        held: Arc<Mutex<BTreeMap<i64, Value>>>,
        /// Refuse an `append` that holds a row of this kind.
        poison: Option<&'static str>,
        /// A prune lands just before the read of this execution's settle: its call
        /// and every row naming it as parent go.
        prune_before_settle_read: Arc<Mutex<Option<i64>>>,
        /// The read of this name waits: told once it is there, answered once opened.
        name_read: Option<(&'static str, Arc<[tokio::sync::Notify; 2]>)>,
    }

    #[async_trait::async_trait]
    impl Handler for Filtered {
        type Call = filtered_store_verbs::Call;
        fn name(&self) -> &str {
            "store"
        }
        fn man(&self) -> &'static str {
            "A test store that reads by filter."
        }
        fn verbs(&self) -> &'static [crate::Verb] {
            filtered_store_verbs::VERBS
        }
        fn record(&self) -> &'static crate::RecordDecl {
            crate::fixture_record!()
        }
        async fn handle(
            &self,
            _id: &AgentId,
            call: Self::Call,
            _k: &Arc<Kernel>,
        ) -> Result<Reply, BundleError> {
            use filtered_store_verbs::Call;
            if let (Call::Read(a), Some((name, gate))) = (&call, &self.name_read) {
                let asked = a.r#match.as_ref().and_then(|m| m.get("name"));
                if asked == Some(&json!(name)) {
                    gate[0].notify_one();
                    gate[1].notified().await;
                }
            }
            let mut held = self.held.lock().unwrap();
            Ok(Some(match call {
                Call::Read(a) => {
                    let parent = a
                        .r#match
                        .as_ref()
                        .and_then(|m| m.get("parent"))
                        .and_then(Value::as_i64);
                    let doomed = *self.prune_before_settle_read.lock().unwrap();
                    if parent.is_some() && parent == doomed {
                        held.retain(|id, r| Some(*id) != doomed && r["parent"].as_i64() != doomed);
                    }
                    let after = a.after.as_ref().and_then(Value::as_i64);
                    let limit = a
                        .limit
                        .and_then(|l| usize::try_from(l).ok())
                        .unwrap_or(usize::MAX);
                    let rows: Vec<Value> = held
                        .iter()
                        .filter(|(id, _)| a.ids.as_ref().is_none_or(|ids| ids.contains(id)))
                        .filter(|(id, _)| after.is_none_or(|f| **id > f))
                        .filter(|(_, r)| {
                            a.kinds
                                .as_ref()
                                .is_none_or(|k| k.contains(r.get("kind").unwrap_or(&Value::Null)))
                        })
                        .filter(|(_, r)| {
                            a.r#match.as_ref().is_none_or(|m| {
                                m.iter().all(|(k, v)| r.get(k).unwrap_or(&Value::Null) == v)
                            })
                        })
                        .take(limit)
                        .map(|(_, r)| r.clone())
                        .collect();
                    json!({"rows": rows, "next": null})
                }
                Call::Append(a) => {
                    if let Some(kind) = self
                        .poison
                        .filter(|k| a.rows.iter().any(|r| r["kind"] == *k))
                    {
                        return Ok(Some(
                            json!({"error": format!("append: a `{kind}` row cannot be stored")}),
                        ));
                    }
                    let id = |r: &Value| r["id"].as_i64().unwrap_or(0);
                    if let Some(twice) = a.rows.iter().map(id).find(|i| held.contains_key(i)) {
                        return Ok(Some(
                            json!({"error": format!("append: row {twice} already exists for this owner")}),
                        ));
                    }
                    let n = a.rows.len();
                    held.extend(a.rows.into_iter().map(|r| (id(&r), r)));
                    json!({"appended": n})
                }
                Call::Prune(a) => {
                    for id in &a.ids {
                        held.remove(id);
                    }
                    json!({"pruned": a.ids.len()})
                }
                Call::Reflect(_) => json!({"sentence": "store"}),
            }))
        }
    }

    /// A kernel on `store` (agent `memory`), nothing held in RAM, and an inbox that
    /// watches the root (where an operator's dead letters are announced).
    async fn kernel_on(store: Filtered) -> (Arc<Kernel>, crate::inbox::InboxReceiver) {
        let mut reg = BundleRegistry::new();
        reg.register("filtered.store", store);
        crate::test_support::register_root_loader(&mut reg);
        let k = Arc::clone(
            &bootstrap(reg, BootstrapOptions::in_memory())
                .expect("boot")
                .kernel,
        );
        crate::test_support::send_settled(
            &k,
            vec![Item::new("kernel", json!({"type": "create_agent", "parent_id": "kernel", "handler_module": "filtered.store", "id": "memory"}))],
        )
        .await;
        crate::test_support::use_memory_store(&k, &AgentId::from("memory"));
        k.flush_executions().await;
        let root = k.root().expect("root").id.clone();
        let tap = AgentId::from("tap_lost_record");
        let rx = k.ensure_inbox(&tap);
        assert!(crate::send::as_operator(k.watch(&root, tap.clone()))
            .await
            .is_none());
        (k, rx)
    }

    async fn reflect_named(k: &Arc<Kernel>, name: &str) -> crate::Outcome {
        crate::test_support::send_settled(
            k,
            vec![Item::new("memory", json!({"type": "reflect"})).with_id(name)],
        )
        .await
        .remove(0)
    }

    async fn reflect(k: &Arc<Kernel>) {
        crate::test_support::send_settled(k, vec![Item::new("memory", json!({"type": "reflect"}))])
            .await;
    }

    /// The `on_deadletter` ids `rx` was told, drained.
    fn told(rx: &mut crate::inbox::InboxReceiver) -> Vec<i64> {
        let mut out = Vec::new();
        while let Some(item) = rx.try_recv() {
            if item.payload["type"] == "on_deadletter" {
                out.extend(item.payload["id"].as_i64());
            }
        }
        out
    }

    /// The next `on_deadletter` id `rx` is told, waited for as an event.
    async fn next_told(rx: &mut crate::inbox::InboxReceiver) -> i64 {
        let wait = async {
            loop {
                let item = rx.recv().await.expect("the tap is open");
                if item.payload["type"] == "on_deadletter" {
                    return item.payload["id"].as_i64().expect("an id");
                }
            }
        };
        tokio::time::timeout(std::time::Duration::from_secs(20), wait)
            .await
            .expect("a dead letter is announced")
    }

    /// (a) A NAMED CALL whose call row the store refuses on its own, whole and shrunk to
    /// its digest, is a dead letter announced once, and the ledger keeps its name: a
    /// resend gets that dead letter (its pid the execution's) and never runs it again.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_named_call_whose_call_row_is_refused_twice_is_never_run_again() {
        let store = Filtered {
            poison: Some("call"),
            ..Filtered::default()
        };
        let held = Arc::clone(&store.held);
        let (k, mut rx) = kernel_on(store).await;
        let first = reflect_named(&k, "pay-42").await;
        assert_eq!(first.status, Status::Completed, "{}", first.result);
        let exec = first.pid.expect("a pid").get();
        // a later call lands after it: the call row was refused on its own
        reflect(&k).await;
        let _ = k.flush_executions().await;
        assert!(
            !held.lock().unwrap().values().any(|r| r["kind"] == "call"),
            "no call row was stored"
        );
        assert_eq!(told(&mut rx), vec![exec], "one dead letter");
        let again = reflect_named(&k, "pay-42").await;
        assert_eq!(again.status, Status::Failed, "{}", again.result);
        assert_eq!(
            again.result["reason"],
            json!(crate::refusal::STORE_REFUSED),
            "{}",
            again.result
        );
        assert_eq!(again.pid.map(|p| p.get()), Some(exec), "its pid");
        let _ = k.flush_executions().await;
        assert!(!told(&mut rx).contains(&exec), "told once");
    }

    /// One send names a call held in RAM and one the store is asked for; the first is stored
    /// and leaves RAM while that read is out: it is found in the store, never run again.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_named_call_stored_while_another_is_looked_up_is_not_run_again() {
        let gate = Arc::new([tokio::sync::Notify::new(), tokio::sync::Notify::new()]);
        let store = Filtered {
            name_read: Some(("other", Arc::clone(&gate))),
            ..Filtered::default()
        };
        let (k, _rx) = kernel_on(store).await;
        let first = reflect_named(&k, "pay-9").await;
        let k2 = Arc::clone(&k);
        let again = tokio::spawn(async move {
            let named =
                |n: &str| Item::new("memory", json!({"type": "reflect"})).with_id(n.to_string());
            crate::test_support::send_settled(&k2, vec![named("pay-9"), named("other")]).await
        });
        gate[0].notified().await;
        k.flush_executions().await;
        assert_eq!(
            k.ledger.resolve_name("pay-9"),
            first.pid.map(|p| p.get()),
            "it stays while a send joins it"
        );
        gate[1].notify_one();
        let again = again.await.unwrap();
        assert_eq!(again[0].pid, first.pid, "the call ran twice");
        assert_eq!(k.ledger.resolve_name("pay-9"), None, "then it left RAM");
        assert_eq!(again[0].result, first.result);
        assert_ne!(again[1].pid, first.pid);
    }

    /// A resend of a call a restart cut settles it as outcome unknown, and that settle row may be
    /// stored before the resend has joined the call: it gets the outcome all the same, and the
    /// call is not run again.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_cut_call_whose_settle_is_stored_before_its_resend_joins_it_is_not_run_again() {
        let gate = Arc::new([tokio::sync::Notify::new(), tokio::sync::Notify::new()]);
        let store = Filtered {
            name_read: Some(("other", Arc::clone(&gate))),
            ..Filtered::default()
        };
        store.held.lock().unwrap().insert(
            900_000,
            json!({"id": 900_000, "kind": "call", "verb": "reflect", "parent": null,
                "caller": null, "payload": {"type": "reflect"}, "named": true,
                "reply_to": null, "retries": 0, "attempts": 1, "timeout": null,
                "name": "pay-cut", "agent": "memory", "ts": 1.0}),
        );
        let (k, _rx) = kernel_on(store).await;
        let k2 = Arc::clone(&k);
        let again = tokio::spawn(async move {
            let named =
                |n: &str| Item::new("memory", json!({"type": "reflect"})).with_id(n.to_string());
            crate::test_support::send_settled(&k2, vec![named("pay-cut"), named("other")]).await
        });
        gate[0].notified().await;
        k.flush_executions().await;
        gate[1].notify_one();
        let again = again.await.unwrap();
        assert_eq!(again[0].pid.map(|p| p.get()), Some(900_000), "its pid");
        assert_eq!(again[0].status, Status::Failed, "{}", again[0].result);
        assert_eq!(k.ledger.resolve_name("pay-cut"), None, "then it left RAM");
    }

    /// (a) A NAMED CALL whose call row the store refuses twice WHILE IT RUNS is neither lost
    /// nor told then: at its settle the record is lost with its REAL outcome, one dead letter
    /// is announced, and a resend gets that outcome without running the call again.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_named_call_row_refused_twice_mid_run_is_lost_at_its_settle_with_its_real_outcome() {
        crate::stand_in_verbs!(gate_verbs { Hold "hold" {} });
        /// A target whose `hold` says it started, then runs until it is let go.
        #[derive(Clone, Default)]
        struct Gate {
            started: Arc<tokio::sync::Notify>,
            go: Arc<tokio::sync::Notify>,
            runs: Arc<Mutex<u32>>,
        }
        #[async_trait::async_trait]
        impl Handler for Gate {
            type Call = gate_verbs::Call;
            fn name(&self) -> &str {
                "gate"
            }
            fn man(&self) -> &'static str {
                "A test target that runs until it is let go."
            }
            fn verbs(&self) -> &'static [crate::Verb] {
                gate_verbs::VERBS
            }
            fn record(&self) -> &'static crate::RecordDecl {
                crate::fixture_record!()
            }
            async fn handle(
                &self,
                _id: &AgentId,
                call: Self::Call,
                _k: &Arc<Kernel>,
            ) -> Result<Reply, BundleError> {
                if let gate_verbs::Call::Hold(_) = call {
                    *self.runs.lock().unwrap() += 1;
                    self.started.notify_one();
                    self.go.notified().await;
                    return Ok(Some(json!({"held": "done"})));
                }
                Ok(Some(json!({"sentence": "gate"})))
            }
        }
        let store = Filtered {
            poison: Some("call"),
            ..Filtered::default()
        };
        let gate = Gate::default();
        let mut reg = BundleRegistry::new();
        reg.register("filtered.store", store);
        reg.register("gate.tools", gate.clone());
        crate::test_support::register_root_loader(&mut reg);
        let k = Arc::clone(
            &bootstrap(reg, BootstrapOptions::in_memory())
                .expect("boot")
                .kernel,
        );
        crate::test_support::send_settled(
            &k,
            vec![
                Item::new("kernel", json!({"type": "create_agent", "parent_id": "kernel", "handler_module": "filtered.store", "id": "memory"})),
                Item::new("kernel", json!({"type": "create_agent", "parent_id": "kernel", "handler_module": "gate.tools", "id": "gate"})),
            ],
        )
        .await;
        crate::test_support::use_memory_store(&k, &AgentId::from("memory"));
        k.flush_executions().await;
        let root = k.root().expect("root").id.clone();
        let tap = AgentId::from("tap_lost_mid_run");
        let mut rx = k.ensure_inbox(&tap);
        assert!(crate::send::as_operator(k.watch(&root, tap.clone()))
            .await
            .is_none());
        let hold = |k: &Arc<Kernel>| {
            let k = Arc::clone(k);
            tokio::spawn(async move {
                crate::test_support::send_settled(
                    &k,
                    vec![Item::new("gate", json!({"type": "hold"})).with_id("hold-9")],
                )
                .await
                .remove(0)
            })
        };
        let running = hold(&k);
        gate.started.notified().await;
        let exec = k
            .ledger
            .resolve_name("hold-9")
            .expect("the call is on the ledger");
        // a later call lands after it: the running call's row is refused whole and as its digest
        reflect(&k).await;
        let _ = k.flush_executions().await;
        assert!(!k.ledger.is_done(exec), "still running");
        assert!(!told(&mut rx).contains(&exec), "not told while it runs");
        // it settles: the record is lost now, with its real outcome
        gate.go.notify_one();
        let first = running.await.expect("the call");
        assert_eq!(first.status, Status::Completed, "{}", first.result);
        assert_eq!(next_told(&mut rx).await, exec, "told at its settle");
        let _ = k.flush_executions().await;
        let entry = k
            .ledger
            .entries()
            .into_iter()
            .find(|(id, _, _)| *id == exec)
            .expect("the ledger keeps the lost record")
            .1;
        assert_eq!(entry["status"], json!("completed"), "{entry:?}");
        // a resend gets the real outcome, and the call never runs again
        let again = hold(&k).await.expect("the resend");
        assert_eq!(again.status, Status::Completed, "{}", again.result);
        assert_eq!(again.pid.map(|p| p.get()), Some(exec), "its pid");
        assert_eq!(*gate.runs.lock().unwrap(), 1, "run once");
        let _ = k.flush_executions().await;
        assert!(!told(&mut rx).contains(&exec), "told once");
    }

    /// (a) The retry: a named call row refused whole is stored with its payload as its
    /// digest, under the same id, and a recall by name finds it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_named_call_row_refused_whole_is_stored_as_its_digest() {
        // a store that refuses a named call row carrying its whole payload
        #[derive(Clone, Default)]
        struct NoWhole(Filtered);
        #[async_trait::async_trait]
        impl Handler for NoWhole {
            type Call = filtered_store_verbs::Call;
            fn name(&self) -> &str {
                "store"
            }
            fn man(&self) -> &'static str {
                "A test store that refuses a whole named payload."
            }
            fn verbs(&self) -> &'static [crate::Verb] {
                filtered_store_verbs::VERBS
            }
            fn record(&self) -> &'static crate::RecordDecl {
                crate::fixture_record!()
            }
            async fn handle(
                &self,
                id: &AgentId,
                call: Self::Call,
                k: &Arc<Kernel>,
            ) -> Result<Reply, BundleError> {
                if let filtered_store_verbs::Call::Append(a) = &call {
                    if a.rows.iter().any(|r| {
                        r["kind"] == "call"
                            && r.get("name").is_some()
                            && r["payload"].get("bytes").is_none()
                    }) {
                        return Ok(Some(json!({"error": "append: the row is too large"})));
                    }
                }
                self.0.handle(id, call, k).await
            }
        }
        let inner = Filtered::default();
        let held = Arc::clone(&inner.held);
        let mut reg = BundleRegistry::new();
        reg.register("nowhole.store", NoWhole(inner));
        crate::test_support::register_root_loader(&mut reg);
        let k = Arc::clone(
            &bootstrap(reg, BootstrapOptions::in_memory())
                .expect("boot")
                .kernel,
        );
        crate::test_support::send_settled(
            &k,
            vec![Item::new("kernel", json!({"type": "create_agent", "parent_id": "kernel", "handler_module": "nowhole.store", "id": "memory"}))],
        )
        .await;
        crate::test_support::use_memory_store(&k, &AgentId::from("memory"));
        k.flush_executions().await;
        let first = reflect_named(&k, "pay-7").await;
        let exec = first.pid.expect("a pid").get();
        reflect(&k).await;
        let _ = k.flush_executions().await;
        let stored = held
            .lock()
            .unwrap()
            .get(&exec)
            .cloned()
            .expect("the call row is stored");
        assert_eq!(stored["payload"]["type"], "reflect", "{stored}");
        assert!(stored["payload"]["bytes"].is_u64(), "its digest: {stored}");
        assert!(k.ledger.info(exec).is_none(), "the ledger let it go");
        let again = reflect_named(&k, "pay-7").await;
        assert_eq!(again.status, Status::Completed, "{}", again.result);
        assert_eq!(
            again.pid.map(|p| p.get()),
            Some(exec),
            "recalled, not run again"
        );
    }

    /// (b) A PRUNE BETWEEN A RECALL'S READS takes the call with its settle: the execution
    /// completed and its record is gone, so it is no outcome-unknown dead letter.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_prune_between_a_recalls_reads_is_no_dead_letter() {
        let store = Filtered::default();
        store.held.lock().unwrap().extend([
            (
                900_000,
                json!({"id": 900_000, "kind": "call", "verb": "reflect", "parent": null,
                    "caller": null, "payload": {"type": "reflect"}, "named": true,
                    "reply_to": null, "retries": 0, "attempts": 1, "timeout": null,
                    "name": "n-pruned", "agent": "memory", "ts": 1.0}),
            ),
            (
                900_001,
                json!({"id": 900_001, "kind": "settle", "parent": 900_000,
                    "settled": "memory", "outcome": {"status": "completed", "result": {}},
                    "attempts": 1, "agent": "kernel", "ts": 1.0}),
            ),
        ]);
        *store.prune_before_settle_read.lock().unwrap() = Some(900_000);
        let (k, mut rx) = kernel_on(store).await;
        let out = reflect_named(&k, "n-pruned").await;
        assert_eq!(out.status, Status::Completed, "{}", out.result);
        assert!(!told(&mut rx).contains(&900_000), "no dead letter");
    }

    /// (d) A RECALL THAT SETTLES A CALL AS OUTCOME UNKNOWN tells it as a restart's cut
    /// does: announced, and kept for its caller and its target, its task named.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_recall_that_settles_outcome_unknown_keeps_the_cut_for_caller_and_target() {
        let store = Filtered::default();
        store.held.lock().unwrap().extend([
            (
                900_010,
                json!({"id": 900_010, "kind": "task", "verb": "work", "agent": "asker",
                    "ts": 1.0}),
            ),
            (
                900_011,
                json!({"id": 900_011, "kind": "call", "verb": "reflect", "parent": 900_010,
                    "caller": "asker", "payload": {"type": "reflect"}, "named": true,
                    "reply_to": null, "retries": 0, "attempts": 1, "timeout": null,
                    "name": "n-cut", "agent": "memory", "ts": 1.0}),
            ),
        ]);
        let (k, mut rx) = kernel_on(store).await;
        let out = reflect_named(&k, "n-cut").await;
        assert_eq!(out.status, Status::Failed, "{}", out.result);
        assert_eq!(next_told(&mut rx).await, 900_011);
        let want = super::CutCall {
            id: 900_011,
            target: "memory".into(),
            caller: Some("asker".into()),
            verb: Some("reflect".into()),
            task: Some("work".into()),
        };
        assert_eq!(k.take_cut(&AgentId::from("memory")), vec![want.clone()]);
        assert_eq!(k.take_cut(&AgentId::from("asker")), vec![want]);
    }

    /// (d) A replacement settle refused too, after its dead letter was announced, is not
    /// announced again when a recall by name later settles the call as outcome unknown.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_replacement_refused_twice_is_not_announced_again() {
        let store = Filtered {
            poison: Some("settle"),
            ..Filtered::default()
        };
        let (k, mut rx) = kernel_on(store).await;
        let first = reflect_named(&k, "n-lost").await;
        let exec = first.pid.expect("a pid").get();
        reflect(&k).await;
        let _ = k.flush_executions().await;
        let ids = told(&mut rx);
        assert_eq!(
            ids.iter().filter(|i| **i == exec).count(),
            1,
            "announced at the first refusal: {ids:?}"
        );
        // a later call lands after the replacement, which the store refuses too
        reflect(&k).await;
        let _ = k.flush_executions().await;
        assert!(
            k.ledger.info(exec).is_none(),
            "the execution left the ledger"
        );
        let again = reflect_named(&k, "n-lost").await;
        assert_eq!(again.status, Status::Failed, "{}", again.result);
        assert_eq!(
            again.pid.map(|p| p.get()),
            Some(exec),
            "recalled, not run again"
        );
        // the recall's own settle row is refused on its own too: a later call lands after it
        reflect(&k).await;
        let _ = k.flush_executions().await;
        assert!(!told(&mut rx).contains(&exec), "not announced again");
    }
}

#[cfg(test)]
mod a_store_that_is_gone_or_down_tests {
    use crate::tasks::tests::{mk_agent, mk_kernel};
    use crate::test_support::{send_settled, use_memory_store};
    use crate::{AgentId, Item, Kernel};
    use serde_json::json;
    use std::sync::Arc;

    /// A kernel whose execution rows wait in RAM for the store `named` is.
    async fn holding_rows(named: &str) -> (Arc<Kernel>, Vec<i64>) {
        let k = mk_kernel(Arc::default());
        // it answers neither `append` nor `read`: a store that is down for everything
        let deaf = mk_agent(&k, "deaf").await;
        use_memory_store(&k, &AgentId::from(named));
        send_settled(&k, vec![Item::new(deaf, json!({"type": "fast"}))]).await;
        let held = k.rows.ids();
        assert!(!held.is_empty());
        (k, held)
    }

    #[tokio::test]
    async fn a_kernel_with_no_root_does_not_start() {
        let k = Arc::new(Kernel::new());
        assert_eq!(
            k.start(true).await,
            json!({"error": "kernel: no root agent registered"})
        );
        assert!(!k.started());
    }

    #[tokio::test]
    async fn a_flush_to_a_store_that_left_the_tree_is_refused_and_keeps_the_rows() {
        let (k, held) = holding_rows("nobody").await;
        let out = k.flush_executions().await;
        assert_eq!(out["flushed"], 0);
        assert_eq!(out["error"], crate::refusal::unknown_agent("nobody"));
        let left = k.rows.ids();
        assert!(held.iter().all(|id| left.contains(id)), "{held:?} {left:?}");
    }

    /// The store refuses the rows AND the question which of them it already holds: none is
    /// taken as written.
    #[tokio::test]
    async fn a_store_that_refuses_the_write_and_the_read_leaves_every_row_in_ram() {
        let (k, held) = holding_rows("deaf").await;
        let out = k.flush_executions().await;
        assert_eq!(out["flushed"], 0, "{out}");
        assert!(crate::refusal::is_refused(&out["error"]), "{out}");
        let left = k.rows.ids();
        assert!(held.iter().all(|id| left.contains(id)), "{held:?} {left:?}");
    }

    /// The stop's last write is refused: the stop ends, and the rows are not taken as stored.
    #[tokio::test]
    async fn the_stops_last_write_refused_ends_the_stop_with_the_rows_still_held() {
        let (k, held) = holding_rows("deaf").await;
        k.stop_flusher().await;
        let left = k.rows.ids();
        assert!(held.iter().all(|id| left.contains(id)), "{held:?} {left:?}");
    }
}
