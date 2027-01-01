//! THE AGENT'S LIFE (#795): an AI agent is a machine woken by messages.
//!
//! - An ARRIVAL (a `send`, a reply to a call its answer made, an inquiry, a harness
//!   notice) is stored as a row of its memory first, then put on the agent's `unread`
//!   list ([`arrive`]). A `send` is acked once its row is stored.
//! - A PASS starts when the agent is idle and something is unread ([`wake`]): it takes
//!   every unread message, reads its history, sends its request to the model and its
//!   step ENDS ([`crate::agent_loop::start`]). The request's settle is the next step: a
//!   re-ask, or the answer stored and routed. The pass ends once its answer row is
//!   written ([`end`]); messages that arrived meanwhile are read by exactly ONE next
//!   pass.
//! - Nothing waits: no lock is held across a call, no sender waits for a pass, and no
//!   pass waits for another agent. A pass is a record handed from step to step, never
//!   a task that sleeps.
//!
//! The model decides what to answer, when and to whom: a peer's question is answered by
//! the model's own `send` back (`re` set), never by the harness.

use std::sync::Arc;

use fantastic_kernel::{AgentId, Kernel};
use serde_json::{json, Value};

use crate::helpers::{mint_send_id, now_secs};
use crate::machine::{NOT_ARRIVALS, PASS_ENDS};
use crate::memory::MemResult;
use crate::state::{state_for, Arrival, CurrentEntry};

/// A message to store and wake on.
pub(crate) struct Incoming {
    /// Its text, as the model reads it (with its `[from …]` header).
    pub(crate) text: String,
    /// The sanitised client id it came with.
    pub(crate) client_id: String,
    /// The sender (the calling agent, else the client id).
    pub(crate) origin: String,
    /// This layer's own text to its own agent: stored as `kind: "notice"`.
    pub(crate) notice: bool,
    /// The images it attached.
    pub(crate) attached: Option<crate::images::Attached>,
}

/// THE ARRIVAL, as a step: `m` stored as a row of `self_id`'s memory, then — once the
/// store took it — put on the unread list and, when `wakes`, a pass started if none
/// runs. The next step gets the row's id, or the store's refusal (nothing was put on
/// the list).
pub(crate) async fn arrive<R, F, Fut>(
    kernel: &Arc<Kernel>,
    self_id: &AgentId,
    m: Incoming,
    wakes: bool,
    rec: R,
    next: F,
) where
    R: Send + 'static,
    F: FnOnce(R, MemResult<i64>) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    arrive_with(
        kernel,
        self_id,
        m,
        if wakes { Wake::Yes } else { Wake::No },
        rec,
        next,
    )
    .await;
}

/// What an arrival does once it is stored.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Wake {
    /// Stored only.
    No,
    /// Stored only, a notice of the pass itself: its parent is the last row the pass read.
    Own(i64),
    /// Put on the unread list; a pass starts when none runs.
    Yes,
    /// A `send` with `force`: the pass in flight is cut first ([`crate::force::cut`]), then
    /// as [`Wake::Yes`].
    Force,
}

/// [`arrive`] with the arrival's [`Wake`].
pub(crate) async fn arrive_with<R, F, Fut>(
    kernel: &Arc<Kernel>,
    self_id: &AgentId,
    m: Incoming,
    wake_mode: Wake,
    rec: R,
    next: F,
) where
    R: Send + 'static,
    F: FnOnce(R, MemResult<i64>) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    // ONE ARRIVAL AT A TIME from the id to the landed row (#868): two replies that arrive
    // together are stored in the order of their ids, so a request built between them never
    // lacks the lower one, and the sent order (a sort by id) cannot move a row a request
    // already carried
    // owed from here: the agent is not idle while its row waits for its turn; the guard gives
    // it back if the arrival is dropped before its callback owns it
    let owed = Owed::new(kernel, self_id);
    let gate = Arc::clone(&state_for(kernel, self_id).arrivals)
        .lock_owned()
        .await;
    // THE ROW ID IS MINTED AT THE APPEND: stamped now (its `ts` and UTC offset), its
    // images and its sender on it
    let id = kernel.mint_id();
    let mut owed = owed;
    if wake_mode == Wake::Yes {
        owed.lands(id);
    }
    let mut row = crate::images::stamped(
        crate::agent_loop::incoming_row(
            &m.text,
            id,
            match wake_mode {
                Wake::Own(read) => Some(read),
                _ => crate::agent_loop::incoming_parent(&m.text, &m.origin, self_id.as_str()),
            },
            m.notice,
        ),
        m.attached.as_ref(),
    );
    crate::row_attrs::Stamp::now().apply(&mut row);
    let row = crate::row_attrs::with_source(row, &m.origin);
    let (k, me) = (Arc::clone(kernel), self_id.clone());
    crate::steps::append(
        self_id,
        kernel,
        &[row],
        (rec, m),
        move |(rec, m), r| async move {
            let r = r.map(|_| id);
            // landed in the head: the next arrival may mint its id
            drop(gate);
            if r.is_err() || matches!(wake_mode, Wake::No | Wake::Own(_)) {
                owed.release();
                return next(rec, r).await;
            }
            let arrival = Arrival {
                row_id: id,
                client_id: m.client_id,
                origin: m.origin,
                text: m.text,
                send_id: mint_send_id(),
                at: now_secs(),
                notice: m.notice,
            };
            let (k2, me2) = (Arc::clone(&k), me.clone());
            let landed = move || async move {
                wake(&k2, &me2);
                owed.release();
                next(rec, r).await;
            };
            if wake_mode == Wake::Force {
                crate::force::cut(&k, &me, arrival, Box::new(move || Box::pin(landed()))).await;
            } else {
                land(&k, &me, arrival);
                landed().await;
            }
        },
    )
    .await;
}

/// THE ROW OF `arrival` IS STORED: it goes on the unread list, unless the pass in flight read it
/// already. A pass reads the store itself, so it may hold a row before the store's answer to the
/// write is here; that message is in its request and wakes no pass after it.
fn land(kernel: &Kernel, self_id: &AgentId, arrival: Arrival) {
    let state = state_for(kernel, self_id);
    {
        let mut life = state.life.lock().expect("life poisoned");
        let read_by = life.landing.remove(&arrival.row_id).flatten();
        if read_by == Some(life.epoch) {
            if let Some(c) = state
                .current_meta
                .lock()
                .expect("current poisoned")
                .as_mut()
            {
                c.tail.push(arrival);
            }
        } else {
            life.unread.push(arrival);
        }
    }
    state.changed();
}

/// The pass in flight, ended without a stop (a pause, a clear): its request's
/// settle acts on nothing, the messages not read yet stay on the unread list, and no stop is
/// counted (a reply to a call an earlier pass made is still read). A pass no request of which
/// went out has read nothing: its messages are unread again. The entry of the pass it ended.
pub(crate) fn supersede(kernel: &Kernel, self_id: &AgentId) -> Option<CurrentEntry> {
    let state = state_for(kernel, self_id);
    let entry = {
        let mut life = state.life.lock().expect("life poisoned");
        let entry = superseded(&state, &mut life, |_| true)?;
        life.running = false;
        entry
    };
    state.changed();
    Some(entry)
}

/// [`supersede`] for a forced message, `arrival`, unread from this same moment. Nothing when no
/// pass runs or its answer is finished: the message is read by the next pass. The agent runs
/// until the cut is over, [`end`] of the number given here: what arrives meanwhile is read
/// with the forced message, by one pass.
pub(crate) fn force(
    kernel: &Kernel,
    self_id: &AgentId,
    arrival: Arrival,
) -> Option<(CurrentEntry, u64)> {
    let state = state_for(kernel, self_id);
    let cut = {
        let mut life = state.life.lock().expect("life poisoned");
        let entry = superseded(&state, &mut life, |c| c.answer.is_none());
        life.unread.push(arrival);
        entry.map(|e| (e, life.epoch))
    };
    state.changed();
    cut
}

/// The entry of the pass in flight, when `ends` says so of it: that pass is not the current
/// one any more, and what it took without asking is unread again.
fn superseded(
    state: &crate::state::BackendState,
    life: &mut crate::state::Life,
    ends: fn(&CurrentEntry) -> bool,
) -> Option<CurrentEntry> {
    let entry = state
        .current_meta
        .lock()
        .expect("current poisoned")
        .take_if(|c| ends(c))?;
    life.epoch += 1;
    if entry.request == 0 {
        life.unread.splice(0..0, entry.tail.iter().cloned());
    }
    Some(entry)
}

/// THE CLEAR ROW IS STORED (a `context_clear`): the messages not read yet and the calls out
/// belong to the old thread and wake nothing, except those the new one holds (stored after the
/// clear). The entry of a pass woken on the old thread meanwhile, ended here.
pub(crate) fn new_thread(kernel: &Kernel, self_id: &AgentId) -> Option<CurrentEntry> {
    let held: std::collections::HashSet<i64> = crate::memory::cached_head(self_id, kernel)
        .unwrap_or_default()
        .iter()
        .filter_map(|r| r.get("id").and_then(Value::as_i64))
        .collect();
    let state = state_for(kernel, self_id);
    let entry = {
        let mut life = state.life.lock().expect("life poisoned");
        life.unread.retain(|a| held.contains(&a.row_id));
        life.clears += 1;
        life.asked = None;
        let old = state
            .current_meta
            .lock()
            .expect("current poisoned")
            .take_if(|c| !c.tail.iter().any(|a| held.contains(&a.row_id)));
        if old.is_some() {
            life.running = false;
            life.epoch += 1;
        }
        old
    };
    state.changed();
    entry
}

/// `f` on the entry of the pass `epoch`; `None` when that pass is not in flight any more.
pub(crate) fn with_entry<T>(
    kernel: &Kernel,
    self_id: &AgentId,
    epoch: u64,
    f: impl FnOnce(&mut CurrentEntry) -> T,
) -> Option<T> {
    let state = state_for(kernel, self_id);
    let life = state.life.lock().expect("life poisoned");
    if !(life.running && life.epoch == epoch) {
        return None;
    }
    let mut cur = state.current_meta.lock().expect("current poisoned");
    cur.as_mut().map(f)
}

/// The entry of the pass `epoch`, taken by the step that closes it; `None` when a stop
/// closed that pass already (the entry there now is another pass's).
pub(crate) fn take_entry(kernel: &Kernel, self_id: &AgentId, epoch: u64) -> Option<CurrentEntry> {
    let state = state_for(kernel, self_id);
    let life = state.life.lock().expect("life poisoned");
    if !(life.running && life.epoch == epoch) {
        return None;
    }
    let taken = state.current_meta.lock().expect("current poisoned").take();
    taken
}

/// ONE OWED ARRIVAL (`owe(+1)`), given back (`owe(-1)`) exactly once: by [`Owed::release`] when
/// the arrival's callback ends, or by the drop of an arrival cancelled before that.
pub(crate) struct Owed(Option<(Arc<Kernel>, AgentId)>, Option<i64>);

impl Owed {
    pub(crate) fn new(kernel: &Arc<Kernel>, self_id: &AgentId) -> Self {
        owe(kernel, self_id, 1);
        Self(Some((Arc::clone(kernel), self_id.clone())), None)
    }

    /// The arrival's row `id` is on its way to the store ([`crate::state::Life::landing`]).
    fn lands(&mut self, id: i64) {
        if let Some((kernel, me)) = &self.0 {
            let state = state_for(kernel, me);
            let mut life = state.life.lock().expect("life poisoned");
            life.landing.insert(id, None);
            self.1 = Some(id);
        }
    }

    /// The callback ends: the arrival is given back here, the drop does nothing.
    pub(crate) fn release(mut self) {
        self.give_back();
    }

    fn give_back(&mut self) {
        let Some((kernel, me)) = self.0.take() else {
            return;
        };
        if let Some(id) = self.1.take() {
            let state = state_for(&kernel, &me);
            state
                .life
                .lock()
                .expect("life poisoned")
                .landing
                .remove(&id);
        }
        owe(&kernel, &me, -1);
    }
}

impl Drop for Owed {
    fn drop(&mut self) {
        self.give_back();
    }
}

/// TESTS: [`arrive`] driven to its end — the row's id, or the store's refusal.
#[cfg(test)]
pub(crate) async fn arrived(
    kernel: &Arc<Kernel>,
    self_id: &AgentId,
    m: Incoming,
    wakes: bool,
) -> MemResult<i64> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    arrive(kernel, self_id, m, wakes, (), move |(), r| async move {
        let _ = tx.send(r);
    })
    .await;
    rx.await.unwrap_or_else(|_| {
        Err(crate::memory::MemoryStoreError(
            "the arrival was dropped".into(),
        ))
    })
}

/// Harness text to the agent itself (a restart's dead letters, an undelivered inquiry
/// answer): stored as a notice and woken on. A store that refuses it is said.
pub(crate) async fn notice(kernel: &Arc<Kernel>, self_id: &AgentId, text: &str, client_id: &str) {
    notice_then(kernel, self_id, text, client_id, || async {}).await;
}

/// [`notice`], and `next` once the store took it or refused it.
pub(crate) async fn notice_then<F, Fut>(
    kernel: &Arc<Kernel>,
    self_id: &AgentId,
    text: &str,
    client_id: &str,
    next: F,
) where
    F: FnOnce() -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let m = Incoming {
        text: text.to_string(),
        client_id: client_id.to_string(),
        origin: self_id.as_str().to_string(),
        notice: true,
        attached: None,
    };
    let me = self_id.clone();
    arrive(kernel, self_id, m, true, (), move |(), r| async move {
        if let Err(e) = r {
            fantastic_kernel::elog!("  [ai] {me}: a notice could not be stored: {}", e.0);
        }
        next().await;
    })
    .await;
}

/// THE NEWEST ANSWER'S CALLS, held by its routing and by each call whose reply comes back to
/// the agent: gone once the last of them is answered, however it ended. What waited for them
/// ([`behind`]) is read then.
pub(crate) struct Asked {
    kernel: Arc<Kernel>,
    me: AgentId,
    row: i64,
    /// Counted in [`crate::state::Life::waits`].
    waits: bool,
}

impl Asked {
    /// `row` is the agent's newest answer; `waits`: a reply to a call of it comes back.
    pub(crate) fn new(
        kernel: &Arc<Kernel>,
        self_id: &AgentId,
        row: i64,
        waits: bool,
    ) -> Arc<Self> {
        let state = state_for(kernel, self_id);
        {
            let mut life = state.life.lock().expect("life poisoned");
            life.asked = Some(row);
            life.waits += usize::from(waits);
        }
        Arc::new(Self {
            kernel: Arc::clone(kernel),
            me: self_id.clone(),
            row,
            waits,
        })
    }
}

impl Drop for Asked {
    fn drop(&mut self) {
        let (kernel, me) = (&self.kernel, &self.me);
        // an agent deleted meanwhile has none
        let Some(state) = crate::state::existing(kernel, me) else {
            return;
        };
        let mine = {
            let mut life = state.life.lock().expect("life poisoned");
            life.waits = life.waits.saturating_sub(usize::from(self.waits));
            life.asked.take_if(|r| *r == self.row).is_some()
        };
        // a runtime that is gone takes no pass
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        if mine {
            wake(kernel, me);
        }
        at_rest(kernel, me);
    }
}

/// THE AGENT WAITS FOR NOTHING ANY MORE: the last pass's end said it waits, and every reply came
/// without waking one (an ack, a stop before it). It says `idle`, `waits: false`.
pub(crate) fn at_rest(kernel: &Arc<Kernel>, self_id: &AgentId) {
    let Some(state) = crate::state::existing(kernel, self_id) else {
        return;
    };
    {
        let mut life = state.life.lock().expect("life poisoned");
        if !life.told_waits || life.waits > 0 || life.running || life.paused {
            return;
        }
        life.told_waits = false;
    }
    let (k, me) = (Arc::clone(kernel), self_id.clone());
    fantastic_kernel::spawn_inherit(async move {
        let mut detail = serde_json::Map::new();
        detail.insert("waits".to_string(), serde_json::json!(false));
        let (state, by) = (state_for(&k, &me), me.as_str());
        crate::events::emit_status(&k, &state, &me, by, "idle", detail).await;
    });
}

/// Whether a reply to a call of the chat is still out, as its state holds it, never creating
/// the state.
#[must_use]
pub fn waits(kernel: &Kernel, agent_id: &AgentId) -> bool {
    crate::state::existing(kernel, agent_id)
        .is_some_and(|s| s.life.lock().expect("life poisoned").waits > 0)
}

/// LATE REPLIES START NO PASS while the newest answer's own calls are unanswered: each unread
/// message answers a call of an older answer, which the model has gone on from. They are read
/// with the first reply to a newer call. Any other message is a reason to start.
fn behind(life: &crate::state::Life, self_id: &AgentId) -> bool {
    let up = |a: &Arrival| crate::agent_loop::incoming_parent(&a.text, &a.origin, self_id.as_str());
    life.asked
        .is_some_and(|row| life.unread.iter().all(|a| up(a).is_some_and(|p| p != row)))
}

/// WAKE: start ONE pass over everything unread, when no pass runs and the agent is
/// not paused, more than late replies is there ([`behind`]) and the kernel is not stopping
/// (a stop takes in no new pass: what is unread stays stored, and the next start reads it,
/// [`restore_unread`]). Its first step runs as a task of the agent's own (a `ps` row while
/// it assembles); it ends when the request is sent.
pub(crate) fn wake(kernel: &Arc<Kernel>, self_id: &AgentId) {
    let state = state_for(kernel, self_id);
    let next = {
        let mut life = state.life.lock().expect("life poisoned");
        if life.running
            || life.paused
            || life.booting
            || life.unread.is_empty()
            || behind(&life, self_id)
            || kernel.draining()
        {
            None
        } else {
            life.running = true;
            life.epoch += 1;
            life.asked = None;
            life.told_waits = false;
            let tail = std::mem::take(&mut life.unread);
            // the pass is there to stop from its first moment, its reads included
            *state.current_meta.lock().expect("current poisoned") =
                crate::agent_loop::entry_of(&tail);
            Some((life.epoch, tail))
        }
    };
    let Some((epoch, tail)) = next else { return };
    state.changed();
    let (k, me) = (Arc::clone(kernel), self_id.clone());
    // THE AGENT'S OWN WORK, not a step of the call that woke it: a cancel of that call
    // must not end the pass
    fantastic_kernel::spawn_inherit(async move {
        let kernel = Arc::clone(&k);
        kernel.spawn_task(&me.clone(), "pass", async move {
            crate::agent_loop::start(k, me, epoch, tail).await;
        });
    });
}

/// THE VIEW IS REWRITTEN BY A VERB that asks the model for a summary (`context_fold`): the
/// agent runs as for a pass, so what arrives meanwhile waits unread until [`end`] of the
/// number given here. `None` when a pass runs.
pub(crate) fn hold(kernel: &Kernel, self_id: &AgentId) -> Option<u64> {
    let state = state_for(kernel, self_id);
    let epoch = {
        let mut life = state.life.lock().expect("life poisoned");
        if life.running {
            return None;
        }
        life.running = true;
        life.epoch += 1;
        life.epoch
    };
    state.changed();
    Some(epoch)
}

/// Whether `epoch` is still the pass in flight.
pub(crate) fn is_current(kernel: &Kernel, self_id: &AgentId, epoch: u64) -> bool {
    let state = state_for(kernel, self_id);
    let life = state.life.lock().expect("life poisoned");
    life.running && life.epoch == epoch
}

/// THE PASS ENDED (its answer row written, or it failed or was stopped): the in-flight
/// entry goes, and what arrived meanwhile wakes exactly one next pass. A pass a `stop`
/// already ended (an older `epoch`) changes nothing. `true` when this ended it.
pub(crate) fn end(kernel: &Arc<Kernel>, self_id: &AgentId, epoch: u64) -> bool {
    let state = state_for(kernel, self_id);
    {
        let mut life = state.life.lock().expect("life poisoned");
        if !(life.running && life.epoch == epoch) {
            return false;
        }
        life.running = false;
        // under the same lock: the next pass's entry is not taken for this one's
        *state.current_meta.lock().expect("current poisoned") = None;
    }
    state.changed();
    wake(kernel, self_id);
    give_back_freed();
    true
}

/// How many times freed memory was given back (tests read it).
#[cfg(test)]
pub(crate) static GIVEN_BACK: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// WHAT A PASS FREED GOES BACK TO THE SYSTEM (and what a deleted chat held,
/// [`crate::chat::on_delete`]). A pass builds its request several times
/// over (the rows, their text for the model, the payload, its bytes) and frees all of it
/// when it ends. glibc keeps freed memory in the arena of the thread that took it and
/// gives back only the top of each arena, so over many passes of a long chat the process
/// holds many times what is live. `malloc_trim` gives the freed pages of every arena
/// back. Other C libraries have no such call, and nothing is done there.
pub(crate) fn give_back_freed() {
    #[cfg(test)]
    GIVEN_BACK.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: `malloc_trim` takes no pointer; glibc allows it at any time, from any thread.
    unsafe {
        libc::malloc_trim(0);
    }
}

/// END THE PASS IN FLIGHT NOW (a `stop`): its request's settle will act on nothing, and
/// what is unread stays unread (#1245): the `stop` wakes the next pass over it. The entry of
/// the pass it ended.
pub(crate) fn abandon(kernel: &Kernel, self_id: &AgentId) -> Option<CurrentEntry> {
    let state = state_for(kernel, self_id);
    let entry = {
        let mut life = state.life.lock().expect("life poisoned");
        life.running = false;
        life.epoch += 1;
        life.stops += 1;
        life.asked = None;
        state.current_meta.lock().expect("current poisoned").take()
    };
    state.changed();
    entry
}

/// A NEW INCARNATION reads what is unread from the store again ([`restore_unread`]): the list
/// of the old one goes.
pub(crate) fn forget_unread(kernel: &Kernel, self_id: &AgentId) {
    let state = state_for(kernel, self_id);
    {
        let mut life = state.life.lock().expect("life poisoned");
        life.unread.clear();
        life.asked = None;
    }
    state.changed();
}

/// How many times the agent's work was stopped, and how many times it was cleared: a routed
/// reply reads them when the routing decided, and one that lands after a later one is `late`.
pub(crate) fn ends(kernel: &Kernel, self_id: &AgentId) -> (u64, u64) {
    let state = state_for(kernel, self_id);
    let life = state.life.lock().expect("life poisoned");
    (life.stops, life.clears)
}

/// A call an answer sent is in flight (`+1`) or its reply was taken (`-1`).
pub(crate) fn owe(kernel: &Kernel, self_id: &AgentId, delta: isize) {
    let state = state_for(kernel, self_id);
    {
        let mut life = state.life.lock().expect("life poisoned");
        life.open = life.open.saturating_add_signed(delta);
    }
    state.changed();
}

/// The boot's reads are out (`true`) or have all run: while booting, arrivals are
/// stored and no pass starts.
pub(crate) fn set_booting(kernel: &Kernel, self_id: &AgentId, booting: bool) {
    let state = state_for(kernel, self_id);
    state.life.lock().expect("life poisoned").booting = booting;
    state.changed();
}

/// Paused (`true`) or resumed: a paused agent stores its arrivals and runs no pass.
pub(crate) fn set_paused(kernel: &Kernel, self_id: &AgentId, paused: bool) {
    let state = state_for(kernel, self_id);
    state.life.lock().expect("life poisoned").paused = paused;
    state.changed();
}

/// The unread messages among `read` (the rows a pass's history read held) are read
/// by that pass: they leave the unread list, and those still landing do not come on it ([`land`]).
pub(crate) fn read_by_pass(kernel: &Kernel, self_id: &AgentId, read: &[i64]) {
    let state = state_for(kernel, self_id);
    let gone = {
        let mut life = state.life.lock().expect("life poisoned");
        let before = life.unread.len();
        let read: std::collections::HashSet<i64> = read.iter().copied().collect();
        let epoch = life.epoch;
        for (_, by) in life.landing.iter_mut().filter(|(id, _)| read.contains(id)) {
            *by = Some(epoch);
        }
        let (took, left) = std::mem::take(&mut life.unread)
            .into_iter()
            .partition(|a| read.contains(&a.row_id));
        life.unread = left;
        if let Some(c) = state
            .current_meta
            .lock()
            .expect("current poisoned")
            .as_mut()
        {
            c.tail.extend::<Vec<Arrival>>(took);
        }
        before != life.unread.len()
    };
    if gone {
        state.changed();
    }
}

/// How many messages are stored and unread: what a pause holds and a resume releases. A
/// notice on the list (a restart notice, #1153) is read by the next pass but is not a
/// message, so it is not counted.
pub(crate) fn unread_count(kernel: &Kernel, self_id: &AgentId) -> usize {
    let state = state_for(kernel, self_id);
    let n = state
        .life
        .lock()
        .expect("life poisoned")
        .unread
        .iter()
        .filter(|a| !a.notice)
        .count();
    n
}

/// Is the message `text` of the agent `from` stored and unread? On the unread list, or taken by
/// a pass whose first request has not gone out. A stored message of another agent opens with
/// its sender's line; the text is what follows it. `None` before the first boot of this process
/// put the stored messages back on the list ([`restore_unread`]).
pub(crate) fn unread_from(
    kernel: &Kernel,
    self_id: &AgentId,
    from: &AgentId,
    text: &str,
) -> Option<bool> {
    let state = state_for(kernel, self_id);
    let life = state.life.lock().expect("life poisoned");
    if life.booting || crate::state::incarnation(kernel, self_id) == 0 {
        return None;
    }
    let same = |a: &Arrival| {
        a.origin == from.as_str()
            && a.text
                .split_once('\n')
                .is_some_and(|(_, said)| said == text)
    };
    let taken = state.current_meta.lock().expect("current poisoned");
    let held = life.unread.iter().any(same)
        || taken
            .as_ref()
            .is_some_and(|c| c.request == 0 && c.tail.iter().any(same));
    Some(held)
}

/// The rows on the unread list.
pub(crate) fn unread_ids(kernel: &Kernel, self_id: &AgentId) -> Vec<i64> {
    let state = state_for(kernel, self_id);
    let life = state.life.lock().expect("life poisoned");
    life.unread.iter().map(|a| a.row_id).collect()
}

/// Whether anything is on the unread list, a notice included: what a resume wakes on.
pub(crate) fn has_unread(kernel: &Kernel, self_id: &AgentId) -> bool {
    let state = state_for(kernel, self_id);
    let any = !state.life.lock().expect("life poisoned").unread.is_empty();
    any
}

/// What an earlier process left an agent with, as its store shows it.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Left {
    /// The messages no pass read.
    pub(crate) unread: usize,
    /// The calls of its last answer, when nothing of its own is stored after that answer: no
    /// reply, no refusal, no notice.
    pub(crate) unheard: usize,
}

/// AT BOOT (#795), as a step: the messages the store holds after the last answer —
/// stored, acked, never read by a pass because the process stopped first — go back on
/// the unread list, so the next wake reads them. Read from the store's tail; the
/// conversation is not loaded. The next step gets what was left ([`Left`]: a stored
/// notice — the harness's own text, a restart notice among them — goes back on the list
/// but is not counted), or the store's refusal of the read.
pub(crate) async fn restore_unread<R, F, Fut>(
    kernel: &Arc<Kernel>,
    self_id: &AgentId,
    rec: R,
    next: F,
) where
    R: Send + 'static,
    F: FnOnce(R, MemResult<Left>) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let ask = json!({"type": "read", "from_last_kind": "clear", "order": "desc", "limit": 64});
    let (k, me) = (Arc::clone(kernel), self_id.clone());
    crate::steps::rows(self_id, kernel, ask, rec, move |rec, rows| async move {
        next(rec, rows.map(|rows| unread_back(&k, &me, &rows))).await;
    })
    .await;
}

/// The last row the pass that `end` closes read: the parent of its answer or its error row.
/// A `stopped` row stands under what the pass had said, when it had said something: that
/// row's parent then.
fn last_read(rows: &[Value], end: &Value) -> Option<i64> {
    let parent = |r: &Value| r.get("parent").and_then(Value::as_i64);
    let p = parent(end)?;
    if end.get("kind").and_then(Value::as_str) != Some("stopped") {
        return Some(p);
    }
    let said = rows.iter().find(|r| {
        r.get("id").and_then(Value::as_i64) == Some(p)
            && r.get("role").and_then(Value::as_str) == Some("assistant")
    });
    said.map_or(Some(p), parent)
}

/// The messages among the store's tail `rows` (newest first) that no pass read, put
/// back on the unread list; how many of them are messages an EARLIER process stored
/// (notices are not counted: a restart notice left unread is never told again as a
/// message; nor is a message that arrived in this process while the agent booted, which
/// did not wait through a stop, #1153).
fn unread_back(kernel: &Kernel, self_id: &AgentId, rows: &[Value]) -> Left {
    let mut back: Vec<Arrival> = Vec::new();
    // the arrivals an EARLIER process stored: by id under the bound this process loaded,
    // or written before this process loaded it (#1267: a process killed before its newest
    // bound reached the record minted ids above the bound loaded here)
    let (earlier, loaded_at) = (kernel.rows.restored_bound(), kernel.rows.restored_at());
    let mut before: std::collections::HashSet<i64> = std::collections::HashSet::new();
    // the last row the newest ended pass read: what came in after it, while that pass
    // worked, no pass has read
    let mut read_to: Option<i64> = None;
    // whether an earlier process stored `r`
    let was_before = |r: &Value| {
        let ts = r.pointer("/attributes/ts").and_then(Value::as_f64);
        r.get("id")
            .and_then(Value::as_i64)
            .is_some_and(|id| id < earlier)
            || ts.is_some_and(|t| t < loaded_at)
    };
    let mut unheard = 0;
    // a row of the agent's own stands after its newest answer
    let mut own_after = false;
    for r in rows {
        let kind = r.get("kind").and_then(Value::as_str);
        let role = r.get("role").and_then(Value::as_str);
        let ends = role == Some("assistant") || kind.is_some_and(|k| PASS_ENDS.contains(&k));
        if read_to.is_none() {
            if role == Some("assistant") && !own_after && was_before(r) {
                let said = r.get("content").and_then(Value::as_str).unwrap_or_default();
                unheard = crate::route::awaited(self_id.as_str(), said);
            }
            let source = r.pointer("/attributes/source").and_then(Value::as_str);
            own_after |= role == Some("user")
                && (kind.is_some() || source.is_none_or(|s| s == self_id.as_str()));
        }
        match read_to {
            None if ends => match last_read(rows, r) {
                Some(p) => {
                    read_to = Some(p);
                    continue;
                }
                None => break,
            },
            // the pass's own rows lie beside what came in from outside; a notice of its own
            // stands under what it read
            Some(p)
                if ends
                    || (kind == Some("notice")
                        && r.get("parent")
                            .and_then(Value::as_i64)
                            .is_some_and(|read| read >= p))
                    || r.get("id").and_then(Value::as_i64).is_none_or(|id| id <= p)
                    || kind.is_some_and(|k| !["notice", "reply", "message"].contains(&k)) =>
            {
                continue
            }
            _ => {}
        }
        let text = r.get("content").and_then(Value::as_str).unwrap_or_default();
        let origin = r
            .pointer("/attributes/source")
            .and_then(Value::as_str)
            .unwrap_or(self_id.as_str());
        // an ack of a message sent to an AI is stored, never woken on (Q2); read only on a
        // row the chat wrote: a person's typed `[reply to …]` is plain text (#1243)
        if role != Some("user")
            || kind.is_some_and(|k| NOT_ARRIVALS.contains(&k))
            || (origin == self_id.as_str() && crate::route::is_ack_text(text))
        {
            continue;
        }
        let Some(row_id) = r.get("id").and_then(Value::as_i64) else {
            continue;
        };
        if was_before(r) {
            before.insert(row_id);
        }
        // the row keeps its sender, not its client: the sender stands as the client
        back.push(Arrival {
            row_id,
            client_id: origin.to_string(),
            origin: origin.to_string(),
            text: text.to_string(),
            send_id: mint_send_id(),
            at: now_secs(),
            notice: kind == Some("notice"),
        });
    }
    back.reverse();
    let n = back
        .iter()
        .filter(|a| !a.notice && before.contains(&a.row_id))
        .count();
    let state = state_for(kernel, self_id);
    {
        let mut life = state.life.lock().expect("life poisoned");
        let known: std::collections::HashSet<i64> = life.unread.iter().map(|a| a.row_id).collect();
        let mut merged: Vec<Arrival> = back
            .into_iter()
            .filter(|a| !known.contains(&a.row_id))
            .collect();
        merged.append(&mut life.unread);
        life.unread = merged;
    }
    state.changed();
    Left { unread: n, unheard }
}

#[cfg(test)]
mod tests_owed {
    use super::*;

    fn open_of(kernel: &Kernel, id: &AgentId) -> usize {
        state_for(kernel, id).life.lock().unwrap().open
    }

    #[test]
    fn an_owed_arrival_dropped_before_its_callback_is_given_back_once() {
        let kernel = Arc::new(Kernel::new());
        let id = AgentId::from("owed_drop_probe");
        let o = Owed::new(&kernel, &id);
        assert_eq!(open_of(&kernel, &id), 1);
        drop(o);
        assert_eq!(
            open_of(&kernel, &id),
            0,
            "a cancelled arrival leaks no debt"
        );
    }

    /// #1153: a restart notice left unread goes back on the list but is not counted as a
    /// message, so the next restart does not tell it again as one.
    #[test]
    fn an_unread_notice_is_put_back_but_not_counted_as_a_message() {
        let kernel = Arc::new(Kernel::new());
        kernel.rows.restore_counter(Some(10));
        let id = AgentId::from("unread_count_probe");
        let rows = vec![
            json!({"id": 3, "role": "user", "kind": "notice", "content": "a notice"}),
            json!({"id": 2, "role": "user", "content": "a message", "attributes": {"source": "p"}}),
        ];
        assert_eq!(
            unread_back(&kernel, &id, &rows).unread,
            1,
            "only the message counts"
        );
        assert_eq!(unread_count(&kernel, &id), 1, "a pause holds one message");
        let listed = state_for(&kernel, &id).life.lock().unwrap().unread.len();
        assert_eq!(listed, 2, "both are read by the next pass");
    }

    /// #1153: a message that arrived in THIS process while the agent booted (stored before
    /// the boot read the store's tail) goes back on the list, but it did not wait through a
    /// stop: it is not counted as unread at the stop, so no restart notice tells of it (a
    /// notice that woke a second pass beside the one that reads the message).
    #[test]
    fn a_message_that_arrived_while_booting_is_not_counted_as_unread_at_the_stop() {
        let kernel = Arc::new(Kernel::new());
        kernel.rows.restore_counter(Some(100));
        let id = AgentId::from("unread_boot_probe");
        let rows = vec![
            json!({"id": 150, "role": "user", "content": "arrived at this boot", "attributes": {"source": "p"}}),
            json!({"id": 50, "role": "user", "content": "unread at the stop", "attributes": {"source": "p"}}),
        ];
        assert_eq!(
            unread_back(&kernel, &id, &rows).unread,
            1,
            "only the earlier process's message counts"
        );
        let listed = state_for(&kernel, &id).life.lock().unwrap().unread.len();
        assert_eq!(listed, 2, "both are read by the next pass");
    }

    /// #1267: a process killed before its newest reserved bound reached the record stored
    /// a message with an id above the bound the next process loads. It was written before
    /// that load, so it counts as unread at the stop; one written after it does not.
    #[test]
    fn a_message_above_the_loaded_bound_written_before_the_load_counts_as_unread() {
        let kernel = Arc::new(Kernel::new());
        kernel.rows.restore_counter(Some(100));
        let at = kernel.rows.restored_at();
        assert!(at > 0.0, "the load is timed");
        let id = AgentId::from("unread_above_bound_probe");
        let rows = vec![
            json!({"id": 160, "role": "user", "content": "arrived at this boot", "attributes": {"source": "p", "ts": at + 5.0}}),
            json!({"id": 150, "role": "user", "content": "unread at the kill", "attributes": {"source": "p", "ts": at - 5.0}}),
        ];
        assert_eq!(
            unread_back(&kernel, &id, &rows).unread,
            1,
            "the earlier process's message counts, this process's does not"
        );
    }

    #[test]
    fn a_released_arrival_is_given_back_once_not_twice() {
        let kernel = Arc::new(Kernel::new());
        let id = AgentId::from("owed_release_probe");
        let (a, b) = (Owed::new(&kernel, &id), Owed::new(&kernel, &id));
        assert_eq!(open_of(&kernel, &id), 2);
        a.release();
        assert_eq!(
            open_of(&kernel, &id),
            1,
            "release does not count again at its drop"
        );
        drop(b);
        assert_eq!(open_of(&kernel, &id), 0);
    }
}
