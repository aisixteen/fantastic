//! THE PASS, step by step (#795): an AI agent's pass is a record handed from one
//! message to the next, never a task that waits.
//!
//! 1. [`start`] (woken by [`crate::life::wake`]): the pass takes every unread message
//!    (its TAIL, already stored) and reads what it needs — its history and its own
//!    `reflect` — each as a STEP ([`crate::steps`]: one call, whose settle is the next
//!    step); then it assembles its view, folds it to fit the window, and sends its
//!    request to the model ([`crate::provider::begin`]). The step ENDS there.
//! 2. The request's SETTLE is the next step ([`settled`]): the WHOLE answer is read once
//!    with the dialect's parse ([`crate::model_format::read`]) — the stream fed only the live view. An answer whose calls
//!    are malformed or foreign is re-asked with a second request,
//!    up to [`CALL_RETRIES`] times, with the failed answer and its report; each failed
//!    attempt and its re-ask are stored as rows (`kind: attempt`, #862), never routed
//!    and never taken as run. After the last one the harness stops the
//!    pass with the `stop` call. An attempt whose thinking the harness cut at the
//!    chat's cap (`stop_reason` [`THINKING_CUT`], #782) is re-asked ONCE with a short
//!    "answer now" note; a second cut stops it the same way. An answer with text and
//!    neither a call nor `done` is asked about ONCE in its pass (#1527), unless a reply to
//!    one of its calls is still out: with nothing added it is accepted as it stands, and no
//!    trace of the question is kept; with a call added the two are one answer. One with no
//!    text and no call is asked again as it was, up to the record's
//!    `empty_retries` times, then it fails the pass.
//! 3. An ACCEPTED answer is stored as the pass's assistant row (a step), its trace rows
//!    written (steps), the pass ENDS ([`crate::life::end`]), and its calls go out
//!    ([`crate::route::route_reply`]), each through [`fantastic_kernel::Kernel::call`];
//!    each reply is a later message.
//!
//! A failed request (the link, the provider, its deadline) ends the pass with its error
//! row and a `failed` status; a link failure is first retried, visibly, up to the
//! record's `transport_retries`. A cancel of the request ends the pass as stopped.

use crate::constants::CALL_RETRIES;
use crate::context::estimate_tokens;
use crate::events::{emit_status, to_caller, PartPublisher, PassParts};
use crate::memory::MemoryStoreError;
use crate::model_format::cache::View;
use crate::model_format::pass::{Mode, Pass};
use crate::provider::{Provider, ProviderError};
use crate::row::Row;
use crate::state::{state_for, Arrival, BackendState, CurrentEntry};
use crate::stream_parts::{cut_marker, PartSplitter};
use crate::think::THINKING_CUT;
use crate::used::{Counts, Window};
use async_trait::async_trait;
use fantastic_kernel::{AgentId, Kernel};
use serde_json::{json, Map, Value};
use std::sync::Arc;

/// Per-backend knobs threaded through every pass so a single path serves every
/// backend. The provider is the seam.
#[derive(Clone, Copy, Debug)]
pub struct BackendConfig {
    /// Backend error-message prefix (e.g. `"ollama_backend"`), used by the
    /// context-projection seam's `too_small` / config-error messages.
    pub name: &'static str,
    /// THE MODEL'S OWN WINDOW, in tokens — what `context_window` resolves to
    /// when the record names neither `context_window` nor `num_ctx`
    /// ([`crate::context::resolve_context_window`]). A server backend cannot
    /// know its model's window and keeps [`crate::constants::DEFAULT_CONTEXT_WINDOW`]
    /// (the record's `context_window` is the lever); a backend that can READ the
    /// real one says so here. Its schema's `context_window` default is the same number
    /// ([`crate::schema::schema_with_window`]).
    pub model_window: i64,
}

/// Why a pass produced no answer: each is said in its `failed` status, and the pass
/// ends ([`failed`]).
#[derive(Clone)]
pub enum GenFailure {
    /// The context-projection seam refused (an unknown strategy, a request `none` does
    /// not shrink): its refusal.
    Projection(Value),
    /// The provider pass failed. See [`ProviderError`].
    Provider(ProviderError),
    /// The agent's memory store refused or is unreachable — FAIL FAST, no pass
    /// (`MemoryStoreError`, caught by the pass).
    Store(MemoryStoreError),
    /// `system_prompt_file` is set and cannot be the block — FAIL LOUD, no pass
    /// on another block (`PromptFileError`, caught by the pass).
    PromptFile(crate::prompt_file::PromptFileError),
    /// A fold's summary would not fit its budget after every re-summarise — FAIL
    /// LOUD, no pass on an unfolded view (`FoldSummaryError`, caught by
    /// the pass).
    FoldSummary(crate::strategies::fold::FoldSummaryError),
    /// A fold's anchor cannot be known — the `ValueError` out of
    /// `member_anchor`, which the pass reports and re-raises.
    FoldAnchor(crate::folds::FoldAnchorError),
}

impl From<MemoryStoreError> for GenFailure {
    fn from(e: MemoryStoreError) -> Self {
        Self::Store(e)
    }
}

impl From<crate::assembly::BlockFail> for GenFailure {
    fn from(e: crate::assembly::BlockFail) -> Self {
        match e {
            crate::assembly::BlockFail::Store(e) => Self::Store(e),
            crate::assembly::BlockFail::PromptFile(e) => Self::PromptFile(e),
            crate::assembly::BlockFail::FoldSummary(e) => Self::FoldSummary(e),
            crate::assembly::BlockFail::FoldAnchor(e) => Self::FoldAnchor(e),
            // the helper's steps answer every task request before they end
            crate::assembly::BlockFail::Pending => Self::Store(MemoryStoreError(
                crate::REFUSALS.text("helper_unanswered").to_string(),
            )),
        }
    }
}

/// The incoming user row; `kind: "notice"` when it is this layer's own text to
/// its own agent (`_notice_kind`) — the row otherwise keeps its role as its
/// kind.
#[must_use]
pub fn incoming_row(text: &str, id: i64, parent: Option<i64>, notice: bool) -> Value {
    let mut row = json!({"role": "user", "content": text, "id": id, "parent": parent});
    if notice {
        row["kind"] = json!("notice");
    }
    row
}

/// The in-flight entry of a pass over `tail`; `None` for no message.
pub(crate) fn entry_of(tail: &[Arrival]) -> Option<CurrentEntry> {
    let (first, last) = (tail.first()?, tail.last()?);
    Some(CurrentEntry {
        client_id: first.client_id.clone(),
        text: last.text.clone(),
        send_id: first.send_id.clone(),
        queued_at: first.at,
        origin: last.origin.clone(),
        started_at: crate::helpers::now_secs(),
        phase: "thinking".to_string(),
        text_so_far: String::new(),
        last_tool: None,
        task_id: None,
        parts: None,
        stopped_by: None,
        notice: tail.iter().all(|a| a.notice),
        abort: Arc::new(tokio::sync::Notify::new()),
        answers: last.row_id,
        tail: tail.to_vec(),
        answer: None,
        whole: false,
        request: 0,
        reask: Vec::new(),
    })
}

/// What one pass is: whose, which, what it reads, and how it asks.
pub(crate) struct Run {
    kernel: Arc<Kernel>,
    self_id: AgentId,
    state: Arc<BackendState>,
    cfg: BackendConfig,
    provider: Arc<dyn Provider>,
    /// The pass's number ([`crate::life::is_current`]).
    epoch: u64,
    /// The messages it reads, in arrival order.
    tail: Vec<Arrival>,
    /// The client id its events carry: its first message's.
    client_id: String,
    /// The row its answer answers: the newest it reads.
    parent: i64,
    /// Link failures retried so far (`transport_retries`).
    retried: u32,
    /// The conversation the pass reads, as its history step read it ([`gather`]).
    history: crate::memory::MemResult<Vec<Row>>,
    /// The agent's own `reflect`, as its reflect step read it: the system block's self.
    me: Value,
    /// A test that drives one pass reads how it ended here, and its answer is not routed.
    #[cfg_attr(not(test), allow(dead_code))]
    observe: Observer,
}

#[cfg(test)]
type Observer = Option<tokio::sync::oneshot::Sender<Result<Generation, GenFailure>>>;
#[cfg(not(test))]
type Observer = ();

/// TESTS: how a driven pass ended ([`run_generation`]).
#[cfg(test)]
pub(crate) enum Generation {
    /// Its answer row: the raw text, the row, whether it was cut.
    Answered {
        text: String,
        message_id: i64,
        cut: bool,
    },
    /// The harness stopped it: the reason and the `stop` row.
    Stopped { reason: String, message_id: i64 },
}

/// TESTS: ONE PASS of `self_id` over `user_text`, driven to its end: the message stored,
/// the pass run, how it ended. Its answer is not routed.
#[cfg(test)]
pub(crate) async fn run_generation(
    provider: &Arc<dyn Provider>,
    self_id: &AgentId,
    state: &Arc<BackendState>,
    user_text: &str,
    kernel: &Arc<Kernel>,
    client_id: &str,
    cfg: BackendConfig,
) -> Result<Generation, GenFailure> {
    let m = crate::life::Incoming {
        text: user_text.to_string(),
        client_id: client_id.to_string(),
        origin: client_id.to_string(),
        notice: false,
        attached: None,
    };
    let row_id = crate::life::arrived(kernel, self_id, m, false).await?;
    let epoch = {
        let mut life = state.life.lock().expect("life poisoned");
        life.running = true;
        life.epoch += 1;
        life.epoch
    };
    let p = Arc::clone(provider);
    *state.machine.lock().expect("machine poisoned") = Some(crate::state::Machine {
        provider: Arc::new(move |_| Arc::clone(&p)),
        cfg,
    });
    let (tx, rx) = tokio::sync::oneshot::channel();
    let tail = vec![Arrival {
        row_id,
        client_id: client_id.to_string(),
        origin: client_id.to_string(),
        text: user_text.to_string(),
        send_id: crate::helpers::mint_send_id(),
        at: crate::helpers::now_secs(),
        notice: false,
    }];
    *state.current_meta.lock().expect("current poisoned") = entry_of(&tail);
    begin_pass(Arc::clone(kernel), self_id.clone(), epoch, tail, Some(tx)).await;
    rx.await.unwrap_or_else(|_| {
        Err(GenFailure::Provider(ProviderError::cancelled(
            "the pass ended unobserved",
        )))
    })
}

/// A driven pass ended: its test is told (tests only).
#[cfg(test)]
fn observed(run: &mut Run, how: Result<Generation, GenFailure>) {
    if let Some(tx) = run.observe.take() {
        let _ = tx.send(how);
    }
}

/// THE WAKE NOTICE: the messages a pass reads arrived while the previous pass was
/// working; they follow its answer (the sent order, [`crate::memory::sent_order`]), and
/// the notice is the request's last message, after them. No imperative: the model decides
/// what to answer.
fn arrived_notice(n: usize) -> String {
    crate::REFUSALS.render("loop.arrived", &[("n", &n.to_string())])
}

/// A PASS'S FIRST STEP: take the tail, assemble, send the request; the step ends there.
pub(crate) async fn start(kernel: Arc<Kernel>, self_id: AgentId, epoch: u64, tail: Vec<Arrival>) {
    #[cfg(test)]
    begin_pass(kernel, self_id, epoch, tail, None).await;
    #[cfg(not(test))]
    begin_pass(kernel, self_id, epoch, tail, ()).await;
}

async fn begin_pass(
    kernel: Arc<Kernel>,
    self_id: AgentId,
    epoch: u64,
    tail: Vec<Arrival>,
    observe: Observer,
) {
    let state = state_for(&kernel, &self_id);
    let machine = state.machine.lock().expect("machine poisoned").clone();
    let Some(machine) = machine else {
        fantastic_kernel::elog!(
            "  [ai] {self_id}: a pass cannot start: no call to the agent has run yet"
        );
        crate::life::end(&kernel, &self_id, epoch);
        return;
    };
    // a pass reads at least one message ([`crate::life::wake`]); its events carry the first's client
    let Some(client_id) = tail.first().map(|a| a.client_id.clone()) else {
        fantastic_kernel::elog!("  [ai] {self_id}: a pass cannot start: it has no message to read");
        crate::life::end(&kernel, &self_id, epoch);
        return;
    };
    let b = Begin {
        kernel: Arc::clone(&kernel),
        self_id: self_id.clone(),
        state,
        machine,
        epoch,
        tail,
        client_id,
        observe,
    };
    // THE REQUEST ENDS WITH A USER MESSAGE: the history is read first (a step), and a
    // tail that arrived while the last pass worked lies before its answer row
    crate::steps::history(&self_id, &kernel, b, |b, rows| b.read(rows)).await;
}

/// A pass starting: what its first steps hand on until its run is built.
struct Begin {
    kernel: Arc<Kernel>,
    self_id: AgentId,
    state: Arc<BackendState>,
    machine: crate::state::Machine,
    epoch: u64,
    tail: Vec<Arrival>,
    client_id: String,
    observe: Observer,
}

impl Begin {
    /// The history read: a tail that arrived while the previous pass worked (stored before
    /// its answer row; in the sent order it follows that answer) gets the wake notice after
    /// it (a step), then the run is built.
    async fn read(self, rows: crate::memory::MemResult<Vec<Row>>) {
        // a `stop` meanwhile ended the pass: nothing of it goes on
        if !crate::life::is_current(&self.kernel, &self.self_id, self.epoch) {
            return;
        }
        let answered = rows.as_ref().ok().and_then(|rows| {
            rows.iter()
                .rev()
                .find(|r| r.get("role").and_then(Value::as_str) == Some("assistant"))
                .and_then(|r| r.get("id"))
                .and_then(Value::as_i64)
        });
        let first = self.tail.iter().map(|a| a.row_id).min();
        let meanwhile = matches!((answered, first), (Some(a), Some(f)) if f < a);
        let Some(last) = self.tail.last().map(|a| a.row_id).filter(|_| meanwhile) else {
            return self.run().await;
        };
        let text = arrived_notice(self.tail.len());
        let m = crate::life::Incoming {
            text: text.clone(),
            client_id: self.client_id.clone(),
            origin: self.self_id.as_str().to_string(),
            notice: true,
            attached: None,
        };
        let (k, me) = (Arc::clone(&self.kernel), self.self_id.clone());
        let own = crate::life::Wake::Own(last);
        crate::life::arrive_with(&k, &me, m, own, self, move |mut b, r| async move {
            if let Ok(row_id) = r {
                b.tail.push(Arrival {
                    row_id,
                    client_id: b.client_id.clone(),
                    origin: b.self_id.as_str().to_string(),
                    text,
                    send_id: crate::helpers::mint_send_id(),
                    at: crate::helpers::now_secs(),
                    notice: true,
                });
            }
            b.run().await;
        })
        .await;
    }

    /// The pass's entry is set, `thinking` said, and its run gathered and asked.
    async fn run(self) {
        let Begin {
            kernel,
            self_id,
            state,
            machine,
            epoch,
            tail,
            client_id,
            observe,
        } = self;
        let Some(last) = tail.last().cloned() else {
            crate::life::end(&kernel, &self_id, epoch);
            return;
        };
        // the tail as it is now, the wake notice included
        let notice = tail.iter().all(|a| a.notice);
        let current = crate::life::with_entry(&kernel, &self_id, epoch, |c| {
            c.text = last.text.clone();
            c.origin = last.origin.clone();
            c.notice = notice;
            c.answers = last.row_id;
        });
        if current.is_none() {
            return;
        }
        let provider = (machine.provider)(&kernel);
        let run = Run {
            kernel,
            self_id,
            state,
            cfg: machine.cfg,
            provider,
            epoch,
            tail,
            client_id,
            parent: last.row_id,
            retried: 0,
            history: Ok(Vec::new()),
            me: Value::Null,
            observe,
        };
        emit_status(
            &run.kernel,
            &run.state,
            &run.self_id,
            &run.client_id,
            "thinking",
            Map::new(),
        )
        .await;
        gather(run).await;
    }
}

/// WHAT THE PASS READS, as STEPS (#795): its conversation (the history step) and its own
/// `reflect` (the system block's self), each one call whose settle is the next step;
/// then the pass is assembled and asked. A link retry gathers again.
fn gather(run: Run) -> futures_util::future::BoxFuture<'static, ()> {
    Box::pin(async move {
        let (k, me) = (Arc::clone(&run.kernel), run.self_id.clone());
        crate::steps::history(&me, &k, run, |mut run, rows| async move {
            // a `stop` meanwhile ended the pass: nothing of it goes on
            if !crate::life::is_current(&run.kernel, &run.self_id, run.epoch) {
                return;
            }
            // THE PASS'S PARENT IS THE NEWEST ROW ITS REQUEST HOLDS: a row that landed after
            // the wake but before this read (the rest of a batch's replies) is in the request,
            // so it is no mid-pass arrival ([`crate::memory::sent_order`])
            if let Ok(h) = &rows {
                if let Some(newest) = h
                    .iter()
                    .filter_map(|r| r.get("id").and_then(Value::as_i64))
                    .max()
                {
                    run.parent = run.parent.max(newest);
                    let read = run.parent;
                    crate::life::with_entry(&run.kernel, &run.self_id, run.epoch, |c| {
                        c.answers = read;
                    });
                }
            }
            run.history = rows;
            let (k, me) = (Arc::clone(&run.kernel), run.self_id.clone());
            crate::steps::own_reflect(&me, &k, run, |mut run, reflected| async move {
                if !crate::life::is_current(&run.kernel, &run.self_id, run.epoch) {
                    return;
                }
                run.me = reflected;
                prepare_and_ask(run).await;
            })
            .await;
        })
        .await;
    })
}

/// The pass's ceiling (`send_timeout`), from now.
fn ceiling_from_now(kernel: &Kernel) -> std::time::Instant {
    std::time::Instant::now()
        + std::time::Duration::from_secs_f64(crate::constants::send_timeout_secs(kernel))
}

/// Assemble the pass and send its first request, or fail it: the provider's readiness
/// and the caching mode are checked first, then the pass's type is resolved (a step:
/// [`Pass::begin`]) and the previous pass's type read (a step:
/// [`crate::model_format::trace::previous_type`]); [`Prep`] goes on from there.
fn prepare_and_ask(run: Run) -> futures_util::future::BoxFuture<'static, ()> {
    Box::pin(async move {
        // A PROVIDER THAT CANNOT RUN REFUSES THE PASS FIRST, before the owed recall, the
        // assembly and the projection.
        if let Err(e) = run.provider.ready() {
            return failed(run, GenFailure::Provider(e)).await;
        }
        // THE CACHING MODE IS CHECKED FIRST TOO: a record that asks for provider caching
        // on a backend that cannot cache is refused before any row is written.
        let caching = match crate::caching::settings(&crate::helpers::agent_meta(
            &run.self_id,
            &run.kernel,
        )) {
            Ok(c) => c,
            Err(why) => {
                return failed(run, GenFailure::Provider(ProviderError::value_error(why))).await
            }
        };
        // THE PASS PATH (#766): every model request of this pass goes through it, its own
        // and its helpers' (the owed recall, the projection's fold summaries).
        let rows = run.history.clone().unwrap_or_default();
        let (k, me, st, p) = (
            Arc::clone(&run.kernel),
            run.self_id.clone(),
            Arc::clone(&run.state),
            Arc::clone(&run.provider),
        );
        Pass::begin(
            p,
            &me,
            &st,
            &k,
            rows,
            (run, caching),
            |(run, caching), mut pass| async move {
                // its helpers' requests end with this pass
                pass.epoch = Some(run.epoch);
                if !crate::life::is_current(&run.kernel, &run.self_id, run.epoch) {
                    return;
                }
                // NO MODEL, NO WORK: before the recall, the assembly and the projection, whose
                // helpers are requests of their own
                if let Some(fault) = pass.no_model() {
                    // its `status` says so until the record or its provider names one
                    let meta = crate::helpers::agent_meta(&run.self_id, &run.kernel);
                    crate::model_format::model_id::note_no_model(&meta, &run.state);
                    return failed(run, GenFailure::Provider(fault_error(fault))).await;
                }
                crate::model_format::model_id::note_model(&run.state);
                let (k, me, st) = (
                    Arc::clone(&run.kernel),
                    run.self_id.clone(),
                    Arc::clone(&run.state),
                );
                let prep = Prep { run, caching, pass };
                crate::model_format::trace::previous_type(&me, &k, &st, prep, |prep, from| {
                    prep.typed(from)
                })
                .await;
            },
        )
        .await;
    })
}

/// A pass being assembled: what its steps hand on until its first request.
struct Prep {
    run: Run,
    caching: (crate::caching::Caching, Option<i64>),
    pass: Pass,
}

impl Prep {
    /// The previous pass's type is known: a type other than it is traced as
    /// `model_switched` (#766, 1.10), and the calibration measured under it dropped
    /// (#766, Q37); then the prompt file is brought current (steps,
    /// [`crate::prompt_file::refresh`]).
    async fn typed(self, from: Option<String>) {
        if !crate::life::is_current(&self.run.kernel, &self.run.self_id, self.run.epoch) {
            return;
        }
        crate::model_format::trace::note_switch(&self.pass, from);
        clear_calib_on_type_change(&self.run.state, self.pass.kind);
        let (k, me) = (Arc::clone(&self.run.kernel), self.run.self_id.clone());
        crate::prompt_file::refresh(&me, &k, self, Self::filed).await;
    }

    /// The prompt file is current: A RECALL OWED FROM THE LAST FOLD BATCH (or from a
    /// boot) runs first, so this pass is assembled over the head the recall chose; the
    /// history is then read again (a step).
    async fn filed(self) {
        if !crate::life::is_current(&self.run.kernel, &self.run.self_id, self.run.epoch) {
            return;
        }
        let run = &self.run;
        // a setup reads its own rows as they are stored: the recall stays owed to the model (#1474),
        // and is owed no more when the chat held nothing before its setup (#1495)
        let in_setup = crate::setup::runs(&run.kernel, &run.self_id);
        let rows = run.history.as_deref().unwrap_or_default();
        let due = {
            let mut owed = run.state.recall_due.lock().expect("recall_due poisoned");
            *owed &= !(in_setup && crate::setup::first_in(&run.kernel, &run.self_id, rows));
            *owed && !in_setup
        };
        if !due {
            let store = run.history.clone();
            return self.assemble(store).await;
        }
        let (k, me) = (Arc::clone(&run.kernel), run.self_id.clone());
        let (decl, window, client) = (self.pass.decl, run.cfg.model_window, run.client_id.clone());
        let unread: Vec<i64> = run.tail.iter().map(|a| a.row_id).collect();
        let reflected = run.me.clone();
        let Self { run, caching, pass } = self;
        crate::retrieval::context_recall(
            &me,
            false,
            &k,
            Some(pass),
            decl,
            window,
            Some(client),
            unread,
            reflected,
            (run, caching),
            |(run, caching), pass, recalled| async move {
                let Some(pass) = pass else { return };
                // owed until it ran: a stop that ends it leaves it to the next pass
                *run.state.recall_due.lock().expect("recall_due poisoned") = false;
                if !crate::life::is_current(&run.kernel, &run.self_id, run.epoch) {
                    return;
                }
                if let Err(e) = recalled {
                    return failed(run, e.into()).await;
                }
                // a recall rewrote the view and the head: the history is read again
                let (k, me) = (Arc::clone(&run.kernel), run.self_id.clone());
                crate::steps::history(&me, &k, Self { run, caching, pass }, Self::assemble).await;
            },
        )
        .await;
    }

    /// THE ASSEMBLY over `store`, the history the pass read: the view over it (the tail
    /// is its newest rows), the projection that fits it to the window, and the cache
    /// marks; then the first request.
    async fn assemble(self, store: crate::memory::MemResult<Vec<Row>>) {
        if !crate::life::is_current(&self.run.kernel, &self.run.self_id, self.run.epoch) {
            return;
        }
        let Self {
            mut run,
            caching,
            pass,
        } = self;
        // the parent is the newest row the request holds: this read too (a recall inside the
        // pass reads the history again, and a row that landed meanwhile is in the request)
        if let Ok(h) = &store {
            if let Some(n) = h
                .iter()
                .filter_map(|r| r.get("id").and_then(Value::as_i64))
                .max()
            {
                run.parent = run.parent.max(n);
            }
        }
        // A LARGE REPLY IS FOLDED BEFORE ITS FIRST SEND (owner, 2026-12-03; #868): a large reply
        // not summarised yet is summarised now by a task pass of its own
        // (`strategies::summarize_reply`), kept as its `keep` row, and only then is the request
        // built: its fold never changes after it is sent.
        // ONE ATTEMPT (#960): the summary has room to think (no output cap; its ask bounds
        // it); an answer that says nothing (empty, dots, a failed request) is a failed attempt:
        // no keep row, the fold goes without a summary and stays so, and no later pass of this
        // run asks for that reply again. The request is built from the history read before
        // the summary request: what arrives meanwhile joins the next pass.
        // ONLY WHERE IT FOLDS: `caching: none` shows every reply whole, a summary would
        // stand nowhere.
        let tried = Arc::clone(&run.state);
        let need: Vec<(i64, String)> = match &store {
            Ok(rows) if caching.0.folds() => {
                let asked = tried
                    .summaries_asked
                    .lock()
                    .expect("summaries_asked poisoned");
                crate::history_view::unsummarised_large(rows, run.self_id.as_str())
                    .into_iter()
                    .filter(|(pid, _)| !asked.contains(pid))
                    .collect()
            }
            _ => Vec::new(),
        };
        if need.is_empty() {
            return Self::assemble_now(run, caching, pass, store).await;
        }
        let (k, me) = (Arc::clone(&run.kernel), run.self_id.clone());
        let pids: Vec<i64> = need.iter().map(|(pid, _)| *pid).collect();
        let ask = crate::model_format::texts::KEEP_SUMMARY_ASK
            .replace("{budget}", &crate::constants::KEEP_SUMMARY_MAX.to_string());
        let helper = move |pass: &Pass,
                           _: &mut (
            Run,
            (crate::caching::Caching, Option<i64>),
            crate::memory::MemResult<Vec<Row>>,
        )| {
            need.iter()
                .map(|(pid, block)| {
                    let block = crate::model_format::map::told(pass.decl, block);
                    let body = crate::history_view::body_of(&block);
                    crate::strategies::summarize_reply(pass, &format!("{ask}{body}")).map(|text| {
                        (
                            *pid,
                            crate::think::without_thinking(
                                crate::grammar::Grammar::shipped(),
                                &text,
                            )
                            .trim()
                            .to_string(),
                        )
                    })
                })
                .collect::<Result<Vec<(i64, String)>, crate::model_format::pass::Pending>>()
        };
        crate::model_format::pass::drive(
            k,
            me,
            pass,
            (run, caching, store),
            helper,
            |(run, caching, store), pass, sums| async move {
                if !crate::life::is_current(&run.kernel, &run.self_id, run.epoch) {
                    return;
                }
                tried
                    .summaries_asked
                    .lock()
                    .expect("summaries_asked poisoned")
                    .extend(pids);
                let keeps: Vec<(i64, i64, Value)> = sums
                    .into_iter()
                    .filter(|(_, s)| crate::history_view::says_something(s))
                    .map(|(of, s)| (run.kernel.mint_id(), of, json!(s)))
                    .collect();
                if keeps.is_empty() {
                    return Self::assemble_now(run, caching, pass, store).await;
                }
                let rows: Vec<Value> = keeps
                    .iter()
                    .map(|(id, of, s)| json!({"id": id, "kind": "keep", "of": of, "summary": s}))
                    .collect();
                let (k, me) = (Arc::clone(&run.kernel), run.self_id.clone());
                crate::steps::append_kept(
                    &me,
                    &k,
                    rows,
                    (run, caching, pass, store, keeps),
                    |(run, caching, pass, store, keeps), r| async move {
                        if let Err(e) = r {
                            return failed(run, GenFailure::Store(e)).await;
                        }
                        let store = store.map(|mut rows| {
                            crate::history_view::attach_kept(
                                &mut rows,
                                &keeps,
                                run.self_id.as_str(),
                            );
                            rows
                        });
                        Self::assemble_now(run, caching, pass, store).await;
                    },
                )
                .await;
            },
        )
        .await;
    }

    /// The assembly proper, over a history whose large replies all carry their summary.
    async fn assemble_now(
        run: Run,
        caching: (crate::caching::Caching, Option<i64>),
        pass: Pass,
        store: crate::memory::MemResult<Vec<Row>>,
    ) {
        let (messages, store_len, newest) = match assembled(&run, caching.0, store) {
            Ok(a) => a,
            Err(f) => return failed(run, f).await,
        };
        // Context-overflow projection: shape what the MODEL sees this pass to fit the
        // window (steps: its summaries are task requests, its view row a store write).
        let (k, me, st, client) = (
            Arc::clone(&run.kernel),
            run.self_id.clone(),
            Arc::clone(&run.state),
            run.client_id.clone(),
        );
        let (name, window) = (run.cfg.name, run.cfg.model_window);
        crate::projection::project_context(
            pass,
            &me,
            &st,
            &k,
            &client,
            name,
            window,
            messages,
            store_len,
            (run, caching, newest),
            |(run, caching, newest), pass, projected| async move {
                if !crate::life::is_current(&run.kernel, &run.self_id, run.epoch) {
                    return;
                }
                match projected
                    .map_err(projection_failure)
                    .map(|m| prepared(&run, pass, caching, m, newest))
                {
                    Ok(prep) => ask(Box::new(PassRec::new(run, prep))).await,
                    // THE KERNEL IS STOPPING and cut a summary: no row, the next start asks
                    // again (as [`settled`])
                    Err(GenFailure::Provider(_)) if run.kernel.draining() => {
                        crate::life::end(&run.kernel, &run.self_id, run.epoch);
                    }
                    Err(f) => failed(run, f).await,
                }
            },
        )
        .await;
    }
}

/// What a pass holds from its assembly to its answer.
pub(crate) struct PassRec {
    run: Run,
    /// The pass path of the pass's type; after a type restart, `restarted` is the one
    /// asked.
    pass: Pass,
    restarted: Option<Pass>,
    may_restart: bool,
    model_messages: Vec<Value>,
    meta: Map<String, Value>,
    /// The typed view of the sequence asked now: it holds the pass's pins.
    view: Option<View<'static>>,
    sent: Vec<Value>,
    errors: Vec<String>,
    window: Option<Window>,
    cut_before: bool,
    /// Looping answers in a row (#1192): asked again apart from the wrong-call retries.
    loops: usize,
    /// Empty answers asked again so far (`empty_retries`).
    empties: u64,
    /// The answer with text and no call that is asked about now (#1527).
    callless: Option<Callless>,
    /// The pass has asked about such an answer: it does so once.
    asked_about: bool,
    /// The other wrong answers of the sequence, the ones the retries count.
    malformed: usize,
    reason: Option<String>,
    attempt: usize,
    parts: Arc<tokio::sync::Mutex<PassParts>>,
    gen_started: std::time::Instant,
    /// The ceiling every attempt of the pass runs inside, from its first own request on: the
    /// summaries asked before it have their own.
    deadline: std::time::Instant,
    prev_request: Option<crate::row_attrs::PrevRequest>,
    seed: Option<Value>,
}

/// An answer with text and no call, kept while the model is asked about it (#1527): it is
/// the pass's answer unless the next one makes a call.
struct Callless {
    /// Its text, as an accepted answer's.
    text: String,
    /// Its text as the model wrote it, its thinking dropped: what the request about it holds.
    said: String,
    /// What the model is told of it.
    note: String,
    /// Its counts.
    report: crate::provider::ProviderReport,
    /// How long it took to write.
    took: std::time::Duration,
}

impl Callless {
    /// The answer and the note on it, as the model reads them.
    fn pair(&self) -> [Value; 2] {
        [
            json!({"role": "assistant", "content": self.said}),
            json!({"role": "user", "content": self.note}),
        ]
    }

    /// Its text and the answer after it as one answer, what both say once; `None` when the
    /// text would hide or change the calls of that answer (an open code block).
    fn with(&self, next: &str) -> Option<String> {
        let g = crate::grammar::Grammar::shipped();
        let calls = |t: &str| -> Vec<(String, Map<String, Value>)> {
            let of = crate::tool_parse::calls_of(g, t).into_iter();
            of.map(|c| (c.name, c.arguments)).collect()
        };
        // the model said it again with its call: that answer is the whole one
        if next.contains(self.text.trim()) {
            return Some(next.to_string());
        }
        let whole = format!("{}\n\n{next}", self.text);
        let both = [calls(&self.text), calls(next)].concat();
        (calls(&whole) == both).then_some(whole)
    }
}

/// What the assembly gives a pass.
struct Prepared {
    pass: Pass,
    model_messages: Vec<Value>,
    meta: Map<String, Value>,
    parts: Arc<tokio::sync::Mutex<PassParts>>,
    prev_request: Option<crate::row_attrs::PrevRequest>,
    seed: Option<Value>,
}

impl PassRec {
    fn new(run: Run, p: Prepared) -> Self {
        let view = p.pass.view(&p.model_messages, &p.meta);
        let sent = view.messages.clone();
        let deadline = ceiling_from_now(&run.kernel);
        Self {
            run,
            pass: p.pass,
            restarted: None,
            may_restart: true,
            model_messages: p.model_messages,
            meta: p.meta,
            view: Some(view),
            sent,
            errors: Vec::new(),
            window: None,
            cut_before: false,
            loops: 0,
            empties: 0,
            callless: None,
            asked_about: false,
            malformed: 0,
            reason: None,
            attempt: 1,
            parts: p.parts,
            gen_started: std::time::Instant::now(),
            deadline,
            prev_request: p.prev_request,
            seed: p.seed,
        }
    }

    /// The pass path asked now.
    fn cur(&self) -> &Pass {
        self.restarted.as_ref().unwrap_or(&self.pass)
    }
}

/// The pass's messages assembled over `store`, the history it read: the messages, the
/// store's length behind them, and the counts of the newest row it read.
fn assembled(
    run: &Run,
    caching: crate::caching::Caching,
    store: crate::memory::MemResult<Vec<Row>>,
) -> Result<(Vec<Value>, usize, Option<Value>), GenFailure> {
    let (kernel, self_id, state) = (&run.kernel, &run.self_id, &run.state);
    let store = store?;
    // a restart keeps counting from the newest row the pass read (#766, 1.7)
    let newest_totals = crate::row_attrs::seed_totals(&store);
    crate::used::seed(state, self_id.as_str(), &store);
    let (messages, store_len, read) =
        crate::assembly::assemble_read(self_id, state, kernel, caching, store, &run.me)?;
    // WHAT THIS PASS READS IS READ (#795): a message stored after the tail was taken and
    // before the history read is in this request; it wakes no pass after
    crate::life::read_by_pass(kernel, self_id, &read);
    Ok((messages, store_len, newest_totals))
}

/// A projection that produced no view, as the pass's failure.
fn projection_failure(f: crate::projection::ProjectFail) -> GenFailure {
    use crate::projection::ProjectFail;
    match f {
        ProjectFail::Refusal(e) => GenFailure::Projection(e),
        ProjectFail::Store(e) => GenFailure::Store(e),
        ProjectFail::FoldSummary(e) => GenFailure::FoldSummary(e),
        ProjectFail::FoldAnchor(e) => GenFailure::FoldAnchor(e),
        ProjectFail::Provider(e) => GenFailure::Provider(e),
        // the projection's steps answer every summary before they end
        ProjectFail::Pending => GenFailure::Store(MemoryStoreError(
            crate::REFUSALS.text("helper_unanswered").to_string(),
        )),
    }
}

/// The pass assembled: its projected view, its counts seeded from the newest row it
/// read, its cache marks and its live parts.
fn prepared(
    run: &Run,
    pass: Pass,
    (caching, primer): (crate::caching::Caching, Option<i64>),
    mut model_messages: Vec<Value>,
    newest_totals: Option<Value>,
) -> Prepared {
    let (kernel, self_id, state) = (&run.kernel, &run.self_id, &run.state);
    // read after the projection: a compaction makes the next request a checkpoint
    let prev_request = state
        .prev_request
        .lock()
        .expect("prev_request poisoned")
        .clone();
    let seed = if prev_request.is_none() {
        newest_totals
    } else {
        None
    };
    // THE AGENT'S CACHE MARKS (`cache_mark`): only `provider_cache` places them.
    if caching.marks() {
        crate::caching::mark(&mut model_messages, primer);
    }
    let meta = crate::helpers::agent_meta(self_id, kernel);
    // STREAMING PARTS: the live view's chunks, split into parts as they are written —
    // animation for the addressee, never action ([`crate::stream_parts`]). `part_start`
    // carries `re`: the row this pass answers.
    let parts = Arc::new(tokio::sync::Mutex::new(PassParts {
        splitter: PartSplitter::new(self_id.as_str()),
        publisher: PartPublisher::new(
            Arc::clone(kernel),
            self_id.clone(),
            run.client_id.clone(),
            Some(run.parent),
        ),
    }));
    crate::life::with_entry(kernel, self_id, run.epoch, |c| {
        c.parts = Some(Arc::clone(&parts));
    });
    Prepared {
        pass,
        model_messages,
        meta,
        parts,
        prev_request,
        seed,
    }
}

/// The failure a pass fault is: nothing was sent, and no retry can mend it.
pub(crate) fn fault_error(fault: crate::model_format::map::PassFault) -> ProviderError {
    let text = match fault {
        crate::model_format::map::PassFault::Mixed(d) => {
            crate::model_format::texts::FAULT_MIXED_FORMS.replace("{detail}", &d)
        }
        crate::model_format::map::PassFault::Render(d) => {
            crate::model_format::texts::FAULT_RENDER_REFUSED.replace("{detail}", &d)
        }
        crate::model_format::map::PassFault::NoModel(p) => {
            crate::model_format::texts::FAULT_NO_MODEL.replace("{provider}", &p)
        }
    };
    ProviderError::permanent(text, "call_forms")
}

/// SEND THE REQUEST of the attempt `rec.attempt`: its step ends here. The settle comes
/// to [`settled`] as a message.
fn ask(rec: Box<PassRec>) -> futures_util::future::BoxFuture<'static, ()> {
    Box::pin(async move {
        // a history the model's call form could not be written for, or one that would mix
        // forms: the pass fails, nothing is sent
        let mut rec = rec;
        if let Some(fault) = rec.view.as_ref().and_then(|v| v.fault.clone()) {
            let e = fault_error(fault);
            let f = abort_parts(&rec.parts, e).await;
            drop(rec.view.take());
            let PassRec { run, .. } = *rec;
            return failed(run, f).await;
        }
        let mut request = rec
            .view
            .as_ref()
            .map(|v| v.messages.clone())
            .unwrap_or_default();
        let (kernel, self_id, state, epoch) = (
            Arc::clone(&rec.run.kernel),
            rec.run.self_id.clone(),
            Arc::clone(&rec.run.state),
            rec.run.epoch,
        );
        crate::audit::last_system_block(&kernel, &self_id, &request).await;
        // THE KERNEL IS STOPPING: nothing more is asked. The pass ends with no row, so its
        // messages are unread at the next start
        if kernel.draining() {
            crate::life::end(&kernel, &self_id, epoch);
            return;
        }
        let asked = crate::life::with_entry(&kernel, &self_id, epoch, |c| {
            c.request += 1;
            c.task_id = None;
            request.extend(c.reask.iter().cloned());
            request.extend(rec.callless.iter().flat_map(Callless::pair));
            (c.request, Arc::clone(&c.abort))
        });
        let Some((serial, abort)) = asked else {
            crate::life::end(&kernel, &self_id, epoch);
            return;
        };
        let provider = Arc::clone(&rec.cur().provider);
        // A FRESH reading per request: the provider's counts cleared first
        provider.clear_prompt_tokens();
        provider.clear_stop_reason();
        let live = Arc::new(LiveView::new(&rec));
        let within = rec
            .deadline
            .saturating_duration_since(std::time::Instant::now())
            .max(std::time::Duration::from_millis(1));
        let deadline = (within, crate::constants::send_timeout_secs(&kernel));
        let done: crate::provider::Done =
            Box::new(move |r| Box::pin(async move { settled(rec, r).await }));
        // ITS EXECUTION, once it exists (after the request's images, steps): kept for
        // `stop` and `cancel`; a pass that ended meanwhile cancels it at once
        let k = Arc::clone(&kernel);
        let me = self_id.clone();
        let launched: crate::provider::Launched = Box::new(move |pid| {
            if !crate::life::is_current(&k, &me, epoch) {
                fantastic_kernel::spawn_inherit(async move {
                    k.cancel_task(&pid).await;
                });
                return;
            }
            if let Some(c) = state
                .current_meta
                .lock()
                .expect("current poisoned")
                .as_mut()
                .filter(|c| c.request == serial)
            {
                c.task_id = Some(pid.0.to_string());
            }
        });
        crate::provider::begin(
            provider,
            &kernel,
            &self_id,
            request,
            None,
            deadline,
            abort,
            live as Arc<dyn crate::provider::Live>,
            done,
            launched,
        )
        .await;
    })
}

/// THE REQUEST SETTLED: the answer is read whole, then re-asked, accepted or stopped.
async fn settled(mut rec: Box<PassRec>, r: Result<String, ProviderError>) {
    if !crate::life::is_current(&rec.run.kernel, &rec.run.self_id, rec.run.epoch) {
        // a `stop` or a cancel ended this pass already: nothing of it is acted on
        return never_settled(&mut rec);
    }
    let (raw, cut) = match r {
        Ok(raw) => (raw, false),
        // THE KERNEL IS STOPPING and cut the request: no row says the messages were read,
        // the next start asks again
        Err(_) if rec.run.kernel.draining() => {
            never_settled(&mut rec);
            drop(rec.view.take());
            crate::life::end(&rec.run.kernel, &rec.run.self_id, rec.run.epoch);
            return;
        }
        // A CANCEL OF THE REQUEST ends the pass as stopped, never re-asked
        Err(e) if e.is_cancelled() => {
            never_settled(&mut rec);
            // its pins go first: nothing of the pass outlives its end
            drop(rec.view.take());
            let PassRec { run, .. } = *rec;
            let entry = crate::life::take_entry(&run.kernel, &run.self_id, run.epoch);
            let Some(entry) = entry else {
                crate::life::end(&run.kernel, &run.self_id, run.epoch);
                return;
            };
            // the stopped pass's rows are a step; the pass ends once they are written
            let (k, me) = (Arc::clone(&run.kernel), run.self_id.clone());
            crate::verbs::close_stopped(&me, entry, &k, run, |run, r| async move {
                if let Err(e) = r {
                    fantastic_kernel::elog!("  [ai] {}: the stopped pass's rows: {e}", run.self_id);
                }
                crate::life::end(&run.kernel, &run.self_id, run.epoch);
            })
            .await;
            return;
        }
        // AN ANSWER CUT AT THE OUTPUT BOUND (#1320): the provider failed the pass and handed
        // over what the model had written. With a finished call in it the answer stands:
        // its text stays, that call runs and the agent goes on. With nothing to dispatch
        // the pass fails with the provider's error, its text kept above the error row.
        Err(mut e) if e.text.is_some() => {
            let raw = e.text.take().unwrap_or_default();
            if !dispatches(&raw, rec.cur().decl) {
                if let Some(first) = rec.callless.take() {
                    let report = rec.cur().provider.report();
                    return stands(rec, first, &report).await;
                }
                return cut_failed(rec, &raw, e).await;
            }
            (raw, true)
        }
        Err(e) => {
            // the question about an answer that stands failed: the answer is the pass's
            if let Some(first) = rec.callless.take() {
                fantastic_kernel::elog!("  [ai] {}: {e}", rec.run.self_id);
                let report = rec.cur().provider.report();
                return stands(rec, first, &report).await;
            }
            // what the provider reported of it was billed: a thrown-away attempt's counts
            rec.cur().rejected(&rec.cur().provider.report());
            let f = abort_parts(&rec.parts, e).await;
            drop(rec.view.take());
            let PassRec { run, .. } = *rec;
            return failed(run, f).await;
        }
    };
    // THE ANSWER IS READ WHOLE, once, from the settle: the stream fed only the live view
    let report = rec.cur().report(Mode::Pass);
    // read in a clean fault scope: a report written for the model (its form, its hint) that
    // its call form refused fails the pass, nothing more is sent (no fallback, owner 2026-12-03)
    let bound = cut || crate::model_format::read::at_bound(report.stop_reason.as_deref());
    // THE END OF THE ANSWER (#947): it ends at its first `stop`, or on a repeat
    let decl = rec.cur().decl;
    let ((mut read, repeated, kept_len), refused) = crate::model_format::map::capture(|| {
        let (kept, repeated) = crate::model_format::end::settle(&raw, decl);
        (
            crate::model_format::read::read_at(kept, decl, bound),
            repeated,
            kept.len(),
        )
    });
    if let Some(fault) = refused {
        if let Some(first) = rec.callless.take() {
            return stands(rec, first, &report).await;
        }
        rec.cur().rejected(&report);
        let e = ProviderError::permanent(
            crate::model_format::texts::FAULT_RENDER_REFUSED.replace("{detail}", &fault),
            "call_forms",
        );
        let f = abort_parts(&rec.parts, e).await;
        drop(rec.view.take());
        let PassRec { run, .. } = *rec;
        return failed(run, f).await;
    }
    let attempt = rec.attempt;
    if attempt == 1 {
        rec.window = Window::of(&report);
    }
    // THE THINKING CUT (#782): the model is re-asked ONCE for its answer, a second cut
    // stops the pass
    let thought_cut = read.bad.is_none() && report.stop_reason.as_deref() == Some(THINKING_CUT);
    if thought_cut {
        if let Some(first) = rec.callless.take() {
            return stands(rec, first, &report).await;
        }
        reask_whole(
            &mut read,
            thinking_note(
                crate::model_format::hint::Fault::ThinkingCut.text(),
                &rec.meta,
                &rec.run.kernel,
            ),
        );
    }
    // A REPEAT (#947): nothing of the answer runs, it is re-asked with a note naming the call
    if let (None, Some(name)) = (&read.bad, &repeated) {
        let n = crate::model_format::end::REPEATS.to_string();
        reask_whole(
            &mut read,
            crate::model_format::fill(
                crate::model_format::hint::Fault::Repeat.text(),
                &[("name", name), ("count", &n)],
            ),
        );
    }
    // A LOOPING ANSWER (#1192), when the chat's record checks its model: a malformed
    // answer like a wrong call, asked again with what is wrong; `max_loops` of them in a
    // row fail the pass
    let looped = if read.bad.is_none() {
        let model = rec.cur().provider.model();
        crate::repeat_check::config_for(&rec.meta, &model).and_then(|c| {
            crate::repeat_check::settle(&raw[..kept_len], &c).map(|hit| (hit, c.max_loops))
        })
    } else {
        None
    };
    if let Some((hit, max_loops)) = &looped {
        if let Some(first) = rec.callless.take() {
            return stands(rec, first, &report).await;
        }
        let said = hit.chunk.split_whitespace().collect::<Vec<_>>().join(" ");
        let seen = hit.seen.to_string();
        rec.loops += 1;
        if rec.loops >= *max_loops {
            rec.cur().rejected(&report);
            let text = crate::model_format::fill(
                crate::model_format::texts::REPEAT_FAILED,
                &[
                    ("text", &said),
                    ("seen", &seen),
                    ("loops", &rec.loops.to_string()),
                ],
            );
            let f = abort_parts(&rec.parts, ProviderError::permanent(text, "repeat_check")).await;
            drop(rec.view.take());
            let PassRec { run, .. } = *rec;
            return failed(run, f).await;
        }
        reask_whole(
            &mut read,
            crate::model_format::fill(
                crate::model_format::texts::REPEAT_NOTICE,
                &[("text", &said), ("seen", &seen)],
            ),
        );
    } else if read.bad.is_some() {
        rec.loops = 0;
    }
    // AN ANSWER WITH TEXT AND NO CALL (#1359) is the pass's answer. It may be a call the model
    // only thought it made, so the model is told once that nothing ran (#1527, `callless`): it
    // writes the call, says `done`, or answers without one again. Nobody is asked while a reply
    // is out: it wakes the agent. Two answers are no such end:
    // - one the provider stopped at its output bound without failing the pass: it takes the cut
    //   path, its row the cut marker, never a finished answer (#1320);
    // - one that holds no text either (nothing, only thinking, a call only in the thinking):
    //   it says nothing to anybody; it is asked again (`empty_retries`), and after the last one
    //   the pass fails. Notes alone (`keep`,
    //   `line_summary`) are taken: the answer held a call, so the error would not be true.
    if read.bad.is_none() && !read.open && !read.cut && !crate::route::acts(&read.text) {
        if let Some(first) = rec.callless.take() {
            return stands(rec, first, &report).await;
        }
        if bound {
            read.open = true;
        } else if !says(&raw[..kept_len], decl) {
            rec.cur().rejected(&report);
            let retries = crate::record::ai::RECORD
                .get(&rec.meta, "empty_retries")
                .and_then(|v| v.as_u64())
                .expect("empty_retries declares its default");
            if rec.empties < retries {
                return ask_again(rec, retries, &report).await;
            }
            let e = ProviderError::raised(crate::model_format::texts::EMPTY_ANSWER);
            let f = abort_parts(&rec.parts, e).await;
            drop(rec.view.take());
            let PassRec { run, .. } = *rec;
            return failed(run, f).await;
        } else if asks_about(&rec) {
            let said = crate::model_format::read::answer_of(decl.dialect, &raw[..kept_len]);
            return ask_about(rec, read.text, said, report).await;
        }
    }
    // the answer after one with no call: both are one answer, or the first stands above it
    if let Some(first) = rec.callless.take() {
        if read.open {
            return stands(rec, first, &report).await;
        }
        rec.cur().rejected(&first.report);
        let whole = read.bad.is_none().then(|| first.with(&read.text)).flatten();
        match whole {
            Some(whole) => read.text = whole,
            None => {
                crate::life::with_entry(&rec.run.kernel, &rec.run.self_id, rec.run.epoch, |c| {
                    c.reask.extend(first.pair());
                });
            }
        }
        // the time of the answer whose counts are told, as its speed is of both
        rec.gen_started += first.took;
        // what was added is shown now, whole: it was not shown over the answer before it
        if read.bad.is_none() {
            let more = match read.text.strip_prefix(first.text.as_str()) {
                Some(more) => more.to_string(),
                None => {
                    discard(&rec.run, &rec.parts, None).await;
                    read.text.clone()
                }
            };
            LiveView::new(&rec).send(&more, &mut false).await;
        }
    }
    // A BAD BLOCK BESIDE CALLS THAT RAN (#1252) counts toward `CALL_RETRIES` like a whole bad
    // answer: the passes in a row of the same client that slipped; the last one allowed
    // stops the pass, and nothing of its answer runs, so its blocks are told as unran. A mark
    // left behind a call that ran is told and counts toward nothing: no call was lost
    if read.bad.is_none() && !read.open && !read.cut {
        let mut slipped = rec.run.state.slipped.lock().expect("slipped poisoned");
        let client = rec.run.client_id.clone();
        let n = if read.slips.is_some() && read.lost {
            let n = slipped.entry(client.clone()).or_insert(0);
            *n += 1;
            *n
        } else {
            slipped.remove(&client);
            0
        };
        if n > CALL_RETRIES {
            slipped.remove(&client);
            rec.reason = Some(crate::model_format::fill(
                crate::model_format::texts::texts(crate::model_format::Section::StopReason),
                &[("n", &n.to_string())],
            ));
            read.slips = None;
            read.bad = read.unran.take();
        }
    }
    // THE SAME ANSWER AGAIN AND AGAIN (#1363), when the chat's record checks its model: its
    // calls go out, and the note is read with their reply; it counts toward nothing
    let mut again = None;
    if read.bad.is_none() && !read.open && !read.cut {
        let model = rec.cur().provider.model();
        again = crate::repeat_check::config_for(&rec.meta, &model)
            .and_then(|_| {
                let rows = rec.run.history.as_deref().ok()?;
                crate::same_answers::said_again(rows, &read.text)
            })
            .map(|said| {
                crate::model_format::fill(
                    crate::model_format::texts::REPEAT_ANSWERS,
                    &[
                        ("n", &crate::same_answers::ANSWERS.to_string()),
                        ("text", &said),
                    ],
                )
            });
    }
    let Some(why) = read.bad.take() else {
        // THE ACCEPTED ATTEMPT: its view's chain is kept, its pins go
        if let Some(view) = rec.view.take() {
            let mut events = rec.cur().events();
            view.finish(&mut events, Mode::Pass.name());
        }
        let accepted = rec.cur().accepted(&report);
        return answered(
            rec,
            read.text,
            report,
            accepted,
            (read.open, read.cut),
            Told {
                slips: read.slips,
                again,
            },
        )
        .await;
    };
    // a thrown-away attempt: its counts go to the next row's `pass.rejected`
    rec.cur().rejected(&report);
    let error = first_line(&why).to_string();
    let mut fields = Map::new();
    fields.insert("attempt".into(), json!(attempt));
    fields.insert("error".into(), json!(error));
    fields.extend(retry_counts(&report));
    let kind = rec.cur().kind;
    rec.cur()
        .events()
        .push(Mode::Pass.name(), kind, "retry", fields);
    rec.errors.push(error.clone());
    // A REPLY NAMING A MODEL OF ANOTHER TYPE (Q26): the sequence restarts once under
    // the new type, with the same view mapped for it — unless the harness stop is already
    // decided (the slip limit): that stop stands. An answer asked about stays in the sequence
    if rec.may_restart && rec.reason.is_none() && !rec.asked_about {
        let model = rec.cur().provider.model();
        if let Some(next) = rec.cur().retyped(&model) {
            discard(&rec.run, &rec.parts, Some(wrong_call(attempt, &error))).await;
            drop(rec.view.take());
            let mut fields = Map::new();
            fields.insert("from".into(), json!(rec.pass.kind));
            fields.insert("to".into(), json!(next.kind));
            fields.insert(
                "model".into(),
                json!(next.model.clone().unwrap_or_default()),
            );
            next.events()
                .push(Mode::Pass.name(), next.kind, "model_switched", fields);
            let view = next.view(&rec.model_messages, &rec.meta);
            rec.sent = view.messages.clone();
            rec.view = Some(view);
            rec.restarted = Some(next);
            rec.may_restart = false;
            crate::life::with_entry(&rec.run.kernel, &rec.run.self_id, rec.run.epoch, |c| {
                c.reask.clear();
            });
            rec.errors.clear();
            rec.window = None;
            rec.cut_before = false;
            rec.reason = None;
            rec.attempt = 1;
            rec.loops = 0;
            rec.malformed = 0;
            return ask(rec).await;
        }
    }
    if thought_cut && rec.cut_before {
        rec.reason = Some(thinking_note(
            crate::model_format::STOP_REASON_THINKING,
            &rec.meta,
            &rec.run.kernel,
        ));
    }
    rec.cut_before |= thought_cut;
    // a loop is asked again apart: its own count fails it
    rec.malformed += usize::from(looped.is_none());
    if rec.malformed > CALL_RETRIES || rec.reason.is_some() {
        discard(&rec.run, &rec.parts, None).await;
        drop(rec.view.take());
        return stopped(rec).await;
    }
    discard(&rec.run, &rec.parts, Some(wrong_call(attempt, &error))).await;
    // the re-ask pair holds the answer the model wrote, its thinking dropped, cut where its
    // stream would have been
    let answer = crate::model_format::read::answer_of(rec.cur().decl.dialect, &raw[..kept_len]);
    // a cut pass or a thinking-only answer is mostly thinking: an empty answer is no
    // message
    crate::life::with_entry(&rec.run.kernel, &rec.run.self_id, rec.run.epoch, |c| {
        if !answer.trim().is_empty() {
            c.reask
                .push(json!({"role": "assistant", "content": answer}));
        }
        c.reask.push(json!({"role": "user", "content": why}));
    });
    rec.attempt += 1;
    ask(rec).await;
}

/// AN EMPTY ANSWER IS ASKED AGAIN, up to the record's `empty_retries`: the same request, with
/// nothing added for the model to read and no wait. Nothing of the answer is stored; its counts
/// go to the next row's `pass.rejected`.
async fn ask_again(mut rec: Box<PassRec>, retries: u64, report: &crate::provider::ProviderReport) {
    rec.empties += 1;
    let error = crate::model_format::texts::EMPTY_ANSWER;
    let mut fields = Map::new();
    fields.insert("attempt".into(), json!(rec.attempt));
    fields.insert("error".into(), json!(error));
    fields.extend(retry_counts(report));
    let kind = rec.cur().kind;
    rec.cur()
        .events()
        .push(Mode::Pass.name(), kind, "retry", fields);
    let mut detail = Map::new();
    detail.insert("attempt".to_string(), json!(rec.empties));
    detail.insert("of".to_string(), json!(retries));
    detail.insert("error".to_string(), json!(error));
    discard(&rec.run, &rec.parts, Some(detail)).await;
    rec.attempt += 1;
    ask(rec).await;
}

/// Whether an answer with text and no call is asked about (#1527): once in a pass, of a
/// model (a setup's answers are written by the program), unless the record says never
/// (`empty_retries` 0), a reply to one of the chat's calls is still out, or something came
/// while the model wrote: the next pass reads it at once, and the model goes on there.
fn asks_about(rec: &PassRec) -> bool {
    let (kernel, me) = (&rec.run.kernel, &rec.run.self_id);
    !rec.asked_about
        && crate::record::ai::RECORD
            .get(&rec.meta, "empty_retries")
            .and_then(|v| v.as_u64())
            .is_some_and(|n| n > 0)
        && !crate::life::waits(kernel, me)
        && !crate::life::has_unread(kernel, me)
        && !crate::setup::runs(kernel, me)
}

/// THE MODEL IS TOLD ONCE THAT ITS ANSWER HELD NO CALL (#1527). The answer stays as it is
/// shown; what comes back is shown only when it is an answer of its own.
async fn ask_about(
    mut rec: Box<PassRec>,
    text: String,
    said: String,
    report: crate::provider::ProviderReport,
) {
    let d = rec.cur().decl.dialect;
    let (note, refused) =
        crate::model_format::map::capture(|| crate::model_format::hint::no_call(d));
    rec.asked_about = true;
    let first = Callless {
        text,
        said,
        note,
        took: rec.gen_started.elapsed(),
        report,
    };
    // a note the model's form cannot write is not sent: the answer stands
    if refused.is_some() {
        return accept(rec, first).await;
    }
    let mut fields = Map::new();
    fields.insert("attempt".into(), json!(rec.attempt));
    fields.insert("error".into(), json!("no_call"));
    fields.extend(retry_counts(&first.report));
    let kind = rec.cur().kind;
    rec.cur()
        .events()
        .push(Mode::Pass.name(), kind, "retry", fields);
    // whole, whatever ends the pass now
    crate::life::with_entry(&rec.run.kernel, &rec.run.self_id, rec.run.epoch, |c| {
        c.whole = true;
    });
    rec.callless = Some(first);
    rec.attempt += 1;
    ask(rec).await;
}

/// The pass ended while an answer of it was asked about: that answer was billed, its counts go
/// to the next row's `pass.rejected`.
fn never_settled(rec: &mut PassRec) {
    if let Some(first) = rec.callless.take() {
        rec.cur().rejected(&first.report);
    }
}

/// The model had no call to add to `first` (its answer about it is `report`'s): `first` is
/// the pass's answer, as if nobody had asked.
async fn stands(rec: Box<PassRec>, first: Callless, report: &crate::provider::ProviderReport) {
    rec.cur().rejected(report);
    accept(rec, first).await;
}

/// `first` is the pass's answer.
async fn accept(mut rec: Box<PassRec>, first: Callless) {
    if let Some(view) = rec.view.take() {
        let mut events = rec.cur().events();
        view.finish(&mut events, Mode::Pass.name());
    }
    // its speed is its own, without the time the question took
    if let Some(at) = std::time::Instant::now().checked_sub(first.took) {
        rec.gen_started = at;
    }
    let accepted = rec.cur().accepted(&first.report);
    let told = Told {
        slips: None,
        again: None,
    };
    answered(
        rec,
        first.text,
        first.report,
        accepted,
        (false, false),
        told,
    )
    .await;
}

/// What the `retrying` status says of a wrong answer asked again ([`CALL_RETRIES`]).
fn wrong_call(attempt: usize, error: &str) -> Map<String, Value> {
    let mut detail = Map::new();
    detail.insert("attempt".to_string(), json!(attempt));
    detail.insert("of".to_string(), json!(CALL_RETRIES));
    detail.insert("error".to_string(), json!(error));
    detail.insert("kind".to_string(), json!("call"));
    detail
}

/// Whether the answer `raw` holds anything outside its thinking: text, or a call (one that
/// reaches here is a note, `keep` or `line_summary`, and is taken).
fn says(raw: &str, decl: &crate::model_format::Decl) -> bool {
    use crate::dialect::What;
    decl.dialect.read(raw).iter().any(|p| match p.what {
        What::Thought => false,
        What::Calls(_) => true,
        _ => !raw[p.start..p.end].trim().is_empty(),
    })
}

/// Whether the answer `raw`, cut at its output bound, dispatches anything: a finished call
/// that acts, in an answer nothing else stops from running (a wrong block, our form's rule
/// that nothing runs beside a half-written call, a report its call form refused).
fn dispatches(raw: &str, decl: &crate::model_format::Decl) -> bool {
    let (read, refused) = crate::model_format::map::capture(|| {
        let (kept, _) = crate::model_format::end::settle(raw, decl);
        crate::model_format::read::read_at(kept, decl, true)
    });
    refused.is_none() && read.bad.is_none() && !read.open && crate::route::acts(&read.text)
}

/// AN ANSWER CUT AT THE OUTPUT BOUND THAT DISPATCHED NOTHING (#1320): the pass fails with
/// the provider's cut error, never asked again. What the model wrote outside its thinking
/// is kept as an attempt, stored above the error row; a cut inside the thinking leaves
/// nothing to keep, and the pass fails as any failed pass.
async fn cut_failed(mut rec: Box<PassRec>, raw: &str, mut e: ProviderError) {
    // what the provider reported of it was billed: a thrown-away attempt's counts
    rec.cur().rejected(&rec.cur().provider.report());
    let decl = rec.cur().decl;
    let (kept, _) = crate::model_format::end::settle(raw, decl);
    let answer = crate::model_format::read::answer_of(decl.dialect, kept);
    let stored = !answer.trim().is_empty();
    if stored {
        crate::life::with_entry(&rec.run.kernel, &rec.run.self_id, rec.run.epoch, |c| {
            c.reask
                .push(json!({"role": "assistant", "content": answer}));
        });
    }
    // marks the failure for its error row: the text is stored above it
    e.text = stored.then(String::new);
    let f = abort_parts(&rec.parts, e).await;
    drop(rec.view.take());
    let PassRec { run, .. } = *rec;
    failed(run, f).await;
}

/// A check that re-asks the whole answer after all (`note`): nothing of it runs, so the
/// bad blocks a slip report would have told beside its calls are told with the note, as
/// unran (the model is always told about a wrong block).
fn reask_whole(read: &mut crate::model_format::read::Read, note: String) {
    read.slips = None;
    read.bad = Some(match read.unran.take() {
        Some(blocks) => format!("{note}\n\n{blocks}"),
        None => note,
    });
}

/// The sequence ended: the provider's cache is warm, and the calibration and the type
/// are the ones of the sequence the row comes from. The window, what was sent and the
/// request's parts.
fn closing(rec: &PassRec) -> (Option<Window>, Vec<Value>, Vec<Value>) {
    let state = &rec.run.state;
    *state.last_send_secs.lock().expect("last_send poisoned") = Some(crate::helpers::now_secs());
    let request_parts =
        crate::assembly::request_parts(rec.cur().decl, &rec.model_messages, &rec.sent);
    if rec.cur().kind != rec.pass.kind {
        *state.calib.lock().expect("calib poisoned") = None;
    }
    *state.last_type.lock().expect("last_type poisoned") = Some(rec.cur().kind);
    calibrate(state, rec.window, &rec.sent);
    (rec.window, rec.sent.clone(), request_parts)
}

/// THE HARNESS STOP (1.8): every attempt was malformed, or a second thinking cut. The
/// model is not asked again; the pass's row is the `stop` call, its reason worded by the
/// harness, and the give-up says so.
async fn stopped(rec: Box<PassRec>) {
    let (window, _sent, request_parts) = closing(&rec);
    let reason = rec.reason.clone().unwrap_or_else(|| {
        crate::model_format::fill(
            crate::model_format::texts::texts(crate::model_format::Section::StopReason),
            &[("n", &rec.malformed.to_string())],
        )
    });
    let g = crate::grammar::Grammar::shipped();
    let content = crate::tool_parse::render_call(
        g,
        &crate::dialect::Call {
            name: g.tool("stop").to_string(),
            arguments: json!({"reason": reason}),
        },
    );
    let mut fields = Map::new();
    fields.insert("reason".into(), json!(reason));
    fields.insert("errors".into(), json!(rec.errors));
    let kind = rec.cur().kind;
    rec.cur()
        .events()
        .push(Mode::Pass.name(), kind, "stop", fields);
    let run = &rec.run;
    let mut rows = attempts(run);
    let message_id = run.kernel.mint_id();
    let mut row = json!({
        "role": "assistant",
        "content": content,
        "id": message_id,
        "parent": run.parent,
    });
    let mut landing = crate::used::land(&run.state, None);
    let next = assistant_attributes(
        &mut row,
        &run.self_id,
        &run.kernel,
        &run.provider,
        &mut landing,
        window,
        rec.prev_request.as_ref(),
        rec.seed.clone(),
        message_id,
        request_parts,
    );
    // THE ROW IS WRITTEN AS A STEP (#795): the pass ends once the store took it
    let (k, me) = (Arc::clone(&run.kernel), run.self_id.clone());
    crate::steps::append(
        &me,
        &k,
        &{
            rows.push(row);
            rows
        },
        (rec, landing, next),
        move |(rec, landing, next), r| async move {
            if let Err(e) = r {
                let PassRec { run, .. } = *rec;
                return failed(run, GenFailure::Store(e)).await;
            }
            landing.stored();
            *rec.run
                .state
                .prev_request
                .lock()
                .expect("prev_request poisoned") = Some(next);
            // THE PASS'S TRACE ROWS (#766, 1.10), as steps; the give-up once they are written
            let events = crate::model_format::trace::of_pass(&rec.pass, rec.restarted.as_ref());
            let (me, k, state, cid) = (
                rec.run.self_id.clone(),
                Arc::clone(&rec.run.kernel),
                Arc::clone(&rec.run.state),
                rec.run.client_id.clone(),
            );
            crate::model_format::trace::write(
                &me,
                &k,
                &state,
                &cid,
                Some(message_id),
                events,
                rec,
                move |rec| async move {
                    #[cfg(test)]
                    {
                        let mut rec = rec;
                        let how = Generation::Stopped {
                            reason: reason.clone(),
                            message_id,
                        };
                        if rec.run.observe.is_some() {
                            crate::life::end(&rec.run.kernel, &rec.run.self_id, rec.run.epoch);
                            observed(&mut rec.run, Ok(how));
                            return;
                        }
                        give_up_and_end(&rec.run, &reason).await;
                    }
                    #[cfg(not(test))]
                    give_up_and_end(&rec.run, &reason).await;
                },
            )
            .await;
        },
    )
    .await;
}

/// THE PASS GIVES UP (a harness stop, a failure no retry mends): its entry goes first,
/// so the `failed/gave_up` status is the pass's last word, then the inquiry it read is
/// told, then the pass ends.
async fn give_up_and_end(run: &Run, reason: &str) {
    if crate::life::take_entry(&run.kernel, &run.self_id, run.epoch).is_none() {
        // a `stop` closed this pass while its rows were written
        crate::life::end(&run.kernel, &run.self_id, run.epoch);
        return;
    }
    crate::route::give_up(&run.kernel, &run.self_id, &run.client_id, reason).await;
    crate::life::end(&run.kernel, &run.self_id, run.epoch);
}

/// THE ACCEPTED ANSWER: stored as the pass's assistant row, the pass ends, and its calls
/// go out.
async fn answered(
    rec: Box<PassRec>,
    last_text: String,
    report: crate::provider::ProviderReport,
    accepted: crate::used::Accepted,
    (open, native_cut): (bool, bool),
    told: Told,
) {
    let (window, sent, request_parts) = closing(&rec);
    let run = &rec.run;
    // A block still open when the model stopped generating is CUT: nothing of the pass
    // dispatches, its closed calls included, and the marker lists every call as not sent.
    let cut = open;
    // A NATIVE answer cut at the output bound: its whole calls go out, the cut one is
    // named as not sent in the row
    let short = open || native_cut;
    // a `stop` from here on reads the whole answer, streamed or not
    let current = crate::life::with_entry(&run.kernel, &run.self_id, run.epoch, |c| {
        c.text_so_far.clone_from(&last_text);
    });
    if current.is_none() {
        return;
    }
    {
        let mut p = rec.parts.lock().await;
        let evs = p.splitter.finish();
        p.publisher.push(evs, true).await;
    }
    let said = {
        let mut m = Map::new();
        m.insert("reason".to_string(), json!("ok"));
        let context_window =
            crate::context::resolve_context_window(&rec.meta, run.cfg.model_window);
        m.extend(usage_detail(
            window.map(Window::sum),
            Counts::of(&report).map(|c| c.completion),
            &sent,
            &last_text,
            rec.gen_started.elapsed().as_secs_f64(),
            context_window,
        ));
        m
    };
    // THE ATTEMPTS ARE STORED (owner, 2026-12-03): each failed answer and its re-ask were sent
    // to the model, so they are kept as rows, in the order sent and before the accepted
    // answer: the next request extends exactly what the model's cache holds (a local
    // server keeps ONE running prefix per slot; dropping them re-reads all after). Their
    // ids are minted first, so ids keep the store's order. Once an answer is right, the
    // requests after it leave them out, their words kept on the accepted answer
    // (`machine::without_corrected`): that answer is new to the server either way.
    // WHY KEEPING IS AFFORDABLE: with the per-model-family mapper (each model writes and
    // reads its own trained call form) re-asks are expected to be rare, so the few failed
    // attempts a pass is sent cost little next to a cache that never breaks.
    let mut rows = attempts(run);
    // THE ROW ID IS MINTED AT THE APPEND: ids agree with the store's order only while
    // they are minted as rows are appended.
    let message_id = run.kernel.mint_id();
    let current = crate::life::with_entry(&run.kernel, &run.self_id, run.epoch, |c| {
        // a `stop` from here on keeps this row and says which of its calls did not go out
        c.answer = Some(message_id);
    });
    if current.is_none() {
        // stopped before the row was written: the stop kept what the pass had said
        return;
    }
    // STRIPPED: the deliberation is not part of the conversation (its spans ride the
    // row's thinking fields). A pass cut with a block open leaves the CUT MARKER.
    let mut row = json!({
        "role": "assistant",
        "content": if cut {
            cut_marker(&last_text, crate::model_format::texts::CUT_WHY)
        } else if native_cut {
            format!("{}\n{}", crate::stream_parts::cut_head(crate::model_format::texts::CUT_WHY), crate::model_format::read::answer_of(crate::dialect::by_id(crate::dialect::DEFAULT_ID), &last_text))
        } else {
            crate::model_format::read::answer_of(crate::dialect::by_id(crate::dialect::DEFAULT_ID), &last_text)
        },
        "id": message_id,
        "parent": run.parent,
    });
    // A `stop` THE MODEL WROTE (1.8) is traced with its reason and no `errors`
    if !cut {
        crate::model_format::trace::note_model_stop(
            rec.cur(),
            row["content"].as_str().unwrap_or_default(),
        );
    }
    if let Some(m) = row.as_object_mut() {
        m.extend(crate::think::thinking_fields(
            crate::grammar::Grammar::shipped(),
            &last_text,
        ));
    }
    let mut landing = crate::used::land(&run.state, Some(accepted));
    let next = assistant_attributes(
        &mut row,
        &run.self_id,
        &run.kernel,
        &run.provider,
        &mut landing,
        window,
        rec.prev_request.as_ref(),
        rec.seed.clone(),
        message_id,
        request_parts,
    );
    // THE ROW IS WRITTEN AS A STEP (#795): the pass ends, and its calls go out, once the
    // store took it
    let (k, me) = (Arc::clone(&run.kernel), run.self_id.clone());
    let done = Answered {
        said,
        last_text,
        message_id,
        cut,
        short,
        told,
    };
    rows.push(row);
    crate::steps::append_kept(
        &me,
        &k,
        rows,
        (rec, landing, next, done),
        move |(rec, landing, next, done), r| async move {
            if let Err(e) = r {
                let PassRec { run, .. } = *rec;
                return failed(run, GenFailure::Store(e)).await;
            }
            landing.stored();
            *rec.run
                .state
                .prev_request
                .lock()
                .expect("prev_request poisoned") = Some(next);
            stored(rec, done).await;
        },
    )
    .await;
}

/// The accepted answer, as its row write hands it on.
struct Answered {
    /// What its `done` status says.
    said: Map<String, Value>,
    last_text: String,
    message_id: i64,
    /// Nothing of the pass is dispatched (our form, a call left open).
    cut: bool,
    /// The pass ended at its output bound inside a call (`cut`, or a native cut whose
    /// whole calls go out).
    short: bool,
    told: Told,
}

/// What the model is told of an accepted answer.
struct Told {
    /// The report of the answer's bad blocks, its other calls having gone out: told to
    /// the model beside their replies.
    slips: Option<String>,
    /// The note that the answer is the same as the ones before it (#1363).
    again: Option<String>,
}

/// THE ANSWER ROW IS STORED: the pass is `done`, so who hears it reads the row; then its trace
/// rows (steps), then the route.
async fn stored(rec: Box<PassRec>, done: Answered) {
    let (k, me) = (Arc::clone(&rec.run.kernel), rec.run.self_id.clone());
    if !crate::life::is_current(&k, &me, rec.run.epoch) {
        return said(rec, done).await;
    }
    // the last answer of a setup ends it, before anyone hears that the pass is done (#1474)
    let text = done.last_text.clone();
    crate::setup::after_answer(&me, &k, &text, (rec, done), |(rec, done)| said(rec, done)).await;
}

/// The pass is `done`: said, traced, then its calls go out.
async fn said(rec: Box<PassRec>, mut done: Answered) {
    let run = &rec.run;
    // stopped while its rows were written: the stop says how it ended
    if crate::life::is_current(&run.kernel, &run.self_id, run.epoch) {
        let mut said = std::mem::take(&mut done.said);
        // the agent is not done before the replies to its calls came, an older answer's included
        let sends = !done.cut && crate::route::awaited(run.self_id.as_str(), &done.last_text) > 0;
        let waits = {
            let mut life = run.state.life.lock().expect("life poisoned");
            life.told_waits = sends || life.waits > 0;
            life.told_waits
        };
        if waits {
            said.insert("waits".to_string(), json!(true));
        }
        emit_status(
            &run.kernel,
            &run.state,
            &run.self_id,
            &run.client_id,
            "done",
            said,
        )
        .await;
    }
    // THE PASS'S TRACE ROWS (#766, 1.10), its helpers' included, once its rows are stored
    let events = crate::model_format::trace::of_pass(&rec.pass, rec.restarted.as_ref());
    let (me, k, state, cid) = (
        rec.run.self_id.clone(),
        Arc::clone(&rec.run.kernel),
        Arc::clone(&rec.run.state),
        rec.run.client_id.clone(),
    );
    let row = done.message_id;
    crate::model_format::trace::write(
        &me,
        &k,
        &state,
        &cid,
        Some(row),
        events,
        (rec, done),
        |(rec, done)| traced(rec, done),
    )
    .await;
}

/// The trace rows are written: the pass ends, and its calls go out.
async fn traced(rec: Box<PassRec>, done: Answered) {
    let Answered {
        said: _,
        last_text,
        message_id,
        cut,
        short,
        told,
    } = done;
    #[cfg(not(test))]
    let _ = short;
    // a driven pass (tests) is told, and its answer is not routed
    #[cfg(test)]
    let rec = {
        let mut rec = rec;
        let how = Generation::Answered {
            text: last_text.clone(),
            message_id,
            cut: short,
        };
        if rec.run.observe.is_some() {
            crate::life::end(&rec.run.kernel, &rec.run.self_id, rec.run.epoch);
            observed(&mut rec.run, Ok(how));
            return;
        }
        rec
    };
    route(rec, last_text, message_id, cut, told)
}

/// The client ids of every message the pass read: those it began with, and those that came while
/// it read its history and are in its request with it ([`crate::life::read_by_pass`]).
fn clients_read(run: &Run) -> Vec<String> {
    let of =
        |tail: &[Arrival]| -> Vec<String> { tail.iter().map(|a| a.client_id.clone()).collect() };
    let mut clients = of(&run.tail);
    let all = crate::life::with_entry(&run.kernel, &run.self_id, run.epoch, |c| of(&c.tail));
    clients.extend(all.unwrap_or_default());
    let mut seen = std::collections::HashSet::new();
    clients.retain(|c| seen.insert(c.clone()));
    clients
}

/// THE PASS ENDS with its row written, and its calls go out: the route is owed work
/// until they are.
fn route(rec: Box<PassRec>, last_text: String, message_id: i64, cut: bool, told: Told) {
    let dialect = rec.cur().decl.dialect;
    let run = &rec.run;
    let clients = clients_read(run);
    crate::life::owe(&run.kernel, &run.self_id, 1);
    // read while the pass still runs: a stop or a clear that lands before its calls go out
    // ends the work they are part of
    let own = crate::route::Born::of(&run.kernel, run.self_id.as_str());
    // counted before the pass ends: its end says whether the agent waits
    let waits = !cut && crate::route::awaited(run.self_id.as_str(), &last_text) > 0;
    let asked = waits.then(|| crate::life::Asked::new(&run.kernel, &run.self_id));
    let read = crate::route::questions_read(&run.kernel, &run.self_id);
    if !crate::life::end(&run.kernel, &run.self_id, run.epoch) {
        // stopped while its rows were written: the row says so, and no call goes out
        crate::life::owe(&run.kernel, &run.self_id, -1);
        return;
    }
    // an older answer's last reply may have come between the word and the end of the pass
    crate::life::at_rest(&run.kernel, &run.self_id);
    let route = crate::route::Routed {
        own,
        asked,
        text: last_text,
        client_id: run.client_id.clone(),
        clients,
        read,
        send_timeout: crate::route::route_deadline(&run.kernel),
        model_window: run.cfg.model_window,
        dialect,
        message_id: Some(message_id),
        cut,
        slips: told.slips,
        again: told.again,
    };
    let (k, me) = (Arc::clone(&run.kernel), run.self_id.clone());
    // its row is stored, so nobody asks for this answer again: a stop lets its calls go out
    run.kernel
        .spawn_finishing_task(&run.self_id, "route_reply", async move {
            crate::route::route_reply(me.clone(), Arc::clone(&k), route).await;
            crate::life::owe(&k, &me, -1);
        });
}

/// THE PASS FAILED: said in the status, its error row stored (#177), an inquiry it
/// read told; a link failure is retried first, visibly, up to the record's
/// `transport_retries` (#198, Q4). The pass ends.
fn failed(run: Run, f: GenFailure) -> futures_util::future::BoxFuture<'static, ()> {
    Box::pin(async move {
        // stopped while a row of it was written: the stop has said how it ended
        if !crate::life::is_current(&run.kernel, &run.self_id, run.epoch) {
            return;
        }
        #[cfg(test)]
        let mut run = run;
        #[cfg(test)]
        {
            let retries = crate::record::ai::RECORD
                .get(
                    &crate::helpers::agent_meta(&run.self_id, &run.kernel),
                    "transport_retries",
                )
                .and_then(|v| v.as_i64())
                .unwrap_or(0) as u32;
            let retried = matches!(&f, GenFailure::Provider(pe) if pe.is_transient() && run.retried < retries
                && retry_wait(backoff(run.retried + 1), pe.retry_after).is_some());
            if !retried && run.observe.is_some() {
                crate::life::end(&run.kernel, &run.self_id, run.epoch);
                observed(&mut run, Err(f.clone()));
                return;
            }
        }
        let (kernel, self_id, state) = (
            Arc::clone(&run.kernel),
            run.self_id.clone(),
            Arc::clone(&run.state),
        );
        let detail = |reason: &str, error: &str| {
            let mut m = Map::new();
            m.insert("reason".to_string(), json!(reason));
            m.insert("error".to_string(), json!(error));
            m
        };
        let why = match f {
            GenFailure::Provider(pe) => {
                let retries = crate::record::ai::RECORD
                    .get(
                        &crate::helpers::agent_meta(&self_id, &kernel),
                        "transport_retries",
                    )
                    .and_then(|v| v.as_i64())
                    .expect("transport_retries declares its default")
                    as u32;
                // a link failure with a retry left is retried after its wait; a stated wait
                // too long to hold off for fails the pass as with no retry left
                let wait = (pe.is_transient() && run.retried < retries)
                    .then(|| retry_wait(backoff(run.retried + 1), pe.retry_after))
                    .flatten();
                if let Some(wait) = wait {
                    return retry(run, pe.message, wait).await;
                }
                // a timeout's detail is its `reason` and the auto-fills, nothing else
                let d = if pe.is_timed_out() {
                    let mut m = Map::new();
                    m.insert("reason".to_string(), json!("timeout"));
                    m
                } else {
                    detail("error", &pe.message)
                };
                // A PROVIDER FAILURE NO RETRY MENDS gives up at once, its error the reason
                let permanent = pe.permanent_code().is_some();
                // A FAILED PASS stores its own error row (#177), as a step; a REFUSED
                // RECORD (`ValueError`: the record cannot run) never opened a pass and
                // stores nothing. The status is told once the row is stored: who hears it
                // reads the row.
                if pe.kind != "ValueError" {
                    let mut rows = attempts(&run);
                    // a cut answer's text is stored above: its row is the cut error alone
                    rows.push(if pe.text.is_some() {
                        cut_row(&run, &pe.message)
                    } else {
                        failed_row(&run, &pe.message)
                    });
                    crate::steps::append(&self_id, &kernel, &rows, run, move |run, r| async move {
                        if let Err(e) = r {
                            fantastic_kernel::elog!(
                                "  [ai] {}: the pass's error row could not be stored: {e}",
                                run.self_id
                            );
                        }
                        // stopped meanwhile: the stop says how it ended
                        if crate::life::is_current(&run.kernel, &run.self_id, run.epoch) {
                            let (k, st, me) = (&run.kernel, &run.state, &run.self_id);
                            emit_status(k, st, me, &run.client_id, "failed", d).await;
                        }
                        told(run, pe.message, permanent).await;
                    })
                    .await;
                    return;
                }
                emit_status(&kernel, &state, &self_id, &run.client_id, "failed", d).await;
                return told(run, pe.message, permanent).await;
            }
            // THE SEAM'S OWN WORDS: the projection refused (an unknown strategy, a request
            // `none` does not shrink)
            GenFailure::Projection(refusal) => {
                let e = fantastic_kernel::refusal::error_text(&refusal)
                    .unwrap_or_else(|| refusal.to_string());
                emit_status(
                    &kernel,
                    &state,
                    &self_id,
                    &run.client_id,
                    "failed",
                    detail("error", &e),
                )
                .await;
                e
            }
            GenFailure::Store(e) => {
                emit_status(
                    &kernel,
                    &state,
                    &self_id,
                    &run.client_id,
                    "failed",
                    detail("error", &e.0),
                )
                .await;
                e.0
            }
            GenFailure::PromptFile(e) => {
                emit_status(
                    &kernel,
                    &state,
                    &self_id,
                    &run.client_id,
                    "failed",
                    detail("error", &e.0),
                )
                .await;
                e.0
            }
            GenFailure::FoldSummary(e) => {
                emit_status(
                    &kernel,
                    &state,
                    &self_id,
                    &run.client_id,
                    "failed",
                    detail("error", &e.0),
                )
                .await;
                e.0
            }
            GenFailure::FoldAnchor(e) => {
                emit_status(
                    &kernel,
                    &state,
                    &self_id,
                    &run.client_id,
                    "failed",
                    detail("error", &e.0),
                )
                .await;
                e.0
            }
        };
        told(run, why, false).await;
    })
}

/// THE FAILURE IS SAID (its status, its error row): a failure no retry mends gives up;
/// else an inquiry this pass read tells its asker (#722) — no answer comes from it —
/// and the pass ends.
async fn told(run: Run, why: String, permanent: bool) {
    if permanent {
        return give_up_and_end(&run, &why).await;
    }
    let (kernel, self_id) = (&run.kernel, &run.self_id);
    let mut body = Map::new();
    body.insert(
        "error".to_string(),
        json!(crate::route::pass_failed(self_id, &why)),
    );
    let clients = clients_read(&run);
    for c in clients {
        crate::route::close_inquiry(kernel, self_id.as_str(), &c, body.clone()).await;
    }
    crate::life::end(kernel, self_id, run.epoch);
}

/// The backoff before retry `attempt` (1-based): 2 s, 4 s, 8 s …; tests use a few
/// milliseconds.
fn backoff(attempt: u32) -> std::time::Duration {
    if cfg!(test) {
        std::time::Duration::from_millis(5)
    } else {
        std::time::Duration::from_secs(1u64 << attempt)
    }
}

/// THE WAIT BEFORE A RETRY of the link (#1320): the longer of its `backoff` and the wait
/// the server `stated` (seconds, its `Retry-After`). `None`: the server stated more than
/// [`crate::constants::RETRY_AFTER_MAX_SECS`], which is not waited out.
fn retry_wait(backoff: std::time::Duration, stated: Option<u64>) -> Option<std::time::Duration> {
    match stated {
        Some(secs) if secs > crate::constants::RETRY_AFTER_MAX_SECS => None,
        Some(secs) => Some(backoff.max(std::time::Duration::from_secs(secs))),
        None => Some(backoff),
    }
}

/// A LINK FAILURE, RETRIED (#198 part 2): a visible notice row, the `retrying` status,
/// its wait ([`retry_wait`]), then the pass assembled and asked again.
async fn retry(mut run: Run, message: String, wait: std::time::Duration) {
    let retries = crate::record::ai::RECORD
        .get(
            &crate::helpers::agent_meta(&run.self_id, &run.kernel),
            "transport_retries",
        )
        .and_then(|v| v.as_i64())
        .expect("transport_retries declares its default") as u32;
    run.retried += 1;
    let attempt = run.retried;
    let row = json!({
        "role": "user",
        // the pass's own notice, not an arrival: a boot does not wake on it
        "parent": run.parent,
        "kind": "notice",
        "content": crate::REFUSALS.render(
            "loop.retry",
            &[
                ("attempt", &attempt.to_string()),
                ("retries", &retries.to_string()),
                ("message", &message.to_string()),
            ],
        ),
    });
    // the visible notice row is a step; the retry goes on once the store took it
    let (k, me) = (Arc::clone(&run.kernel), run.self_id.clone());
    crate::steps::append(&me, &k, &[row], run, move |run, _| async move {
        retry_after(run, retries, message, wait).await;
    })
    .await;
}

/// The retry's notice is stored: `retrying` said, the `wait`, then the pass
/// gathered and asked again.
async fn retry_after(run: Run, retries: u32, message: String, wait: std::time::Duration) {
    let attempt = run.retried;
    let mut detail = Map::new();
    detail.insert("attempt".to_string(), json!(attempt));
    detail.insert("of".to_string(), json!(retries));
    detail.insert("error".to_string(), json!(message));
    emit_status(
        &run.kernel,
        &run.state,
        &run.self_id,
        &run.client_id,
        "retrying",
        detail,
    )
    .await;
    // A timer, not a wait on anyone: a `stop` meanwhile ends the pass, and nothing is
    // asked again.
    tokio::time::sleep(wait).await;
    if !crate::life::is_current(&run.kernel, &run.self_id, run.epoch) {
        return;
    }
    // the dropped attempt's text ends here: the next one's is not written on to it
    crate::life::with_entry(&run.kernel, &run.self_id, run.epoch, |c| {
        c.text_so_far.clear();
        // the pass is asked again from its first attempt
        c.reask.clear();
    });
    gather(run).await;
}

/// The rows of the wrong answers of `run` and their notes, taken for the append that ends the
/// pass: a stop that lands during that append does not store them again.
fn attempts(run: &Run) -> Vec<Value> {
    let reask = crate::life::with_entry(&run.kernel, &run.self_id, run.epoch, |c| {
        std::mem::take(&mut c.reask)
    });
    crate::state::attempt_rows(&run.kernel, &reask.unwrap_or_default(), run.parent)
}

/// The error row of a pass that ends in a failure (#177), after the rows it read, so
/// the model reads the failure on its next pass and the operator sees it.
fn failed_row(run: &Run, reason: &str) -> Value {
    json!({
        "role": "user",
        "kind": "error",
        // the frame ends the reason's sentence itself
        "content": crate::REFUSALS.render(
            "loop.pass_failed",
            &[("reason", reason.trim_end_matches('.'))],
        ),
        "id": run.kernel.mint_id(),
        "parent": run.parent,
    })
}

/// The error row of a pass whose answer was cut at the output bound with nothing dispatched
/// (#1320): the provider's cut error as it wrote it. The answer's text is the attempt row
/// above it, so the row does not say that no answer was stored.
fn cut_row(run: &Run, error: &str) -> Value {
    json!({
        "role": "user",
        "kind": "error",
        "content": error,
        "id": run.kernel.mint_id(),
        "parent": run.parent,
    })
}

/// A FAILED ATTEMPT IS MARKED, THEN ITS PARTS GO (Q40): the `retrying` status with the
/// `retry` detail (`{attempt, of, error}`, a wrong call's `kind` too) first, when another
/// attempt follows; then every open part aborts with the reason `malformed`, the attempt's
/// text leaves the in-flight entry and a new splitter starts. Nothing streamed is taken back.
async fn discard(
    run: &Run,
    parts: &tokio::sync::Mutex<PassParts>,
    retry: Option<Map<String, Value>>,
) {
    if let Some(detail) = retry {
        emit_status(
            &run.kernel,
            &run.state,
            &run.self_id,
            &run.client_id,
            "retrying",
            detail,
        )
        .await;
    }
    {
        let mut p = parts.lock().await;
        // the deltas still batched reach their watchers first: an abort drops them
        p.publisher.push(Vec::new(), true).await;
        let evs = p.splitter.stop("malformed");
        p.publisher.push(evs, true).await;
        p.splitter = PartSplitter::new(run.self_id.as_str());
    }
    if let Some(c) = run
        .state
        .current_meta
        .lock()
        .expect("current poisoned")
        .as_mut()
    {
        c.text_so_far.clear();
        c.whole = false;
    }
}

/// THE LIVE VIEW of one attempt (#795): its tokens as the text they are, out as the
/// caller's `token` events, the in-flight entry's `text_so_far` and the pass's parts.
/// Display only: what runs is read from the settle.
struct LiveView {
    kernel: Arc<Kernel>,
    state: Arc<BackendState>,
    self_id: AgentId,
    client_id: String,
    parts: Arc<tokio::sync::Mutex<PassParts>>,
    /// The first token is still to come.
    first: tokio::sync::Mutex<bool>,
    /// The request asks about an answer that is shown already ([`ask_about`]): its tokens
    /// are not shown over it.
    about: bool,
}

impl LiveView {
    fn new(rec: &PassRec) -> Self {
        Self {
            kernel: Arc::clone(&rec.run.kernel),
            state: Arc::clone(&rec.run.state),
            self_id: rec.run.self_id.clone(),
            client_id: rec.run.client_id.clone(),
            parts: Arc::clone(&rec.parts),
            first: tokio::sync::Mutex::new(true),
            about: rec.callless.is_some(),
        }
    }

    /// One piece of the attempt's text: the first one opens its `streaming` status.
    async fn send(&self, t: &str, first: &mut bool) {
        if *first {
            *first = false;
            emit_status(
                &self.kernel,
                &self.state,
                &self.self_id,
                &self.client_id,
                "streaming",
                Map::new(),
            )
            .await;
        }
        if t.is_empty() {
            return;
        }
        if let Some(c) = self
            .state
            .current_meta
            .lock()
            .expect("current poisoned")
            .as_mut()
        {
            c.text_so_far.push_str(t);
        }
        to_caller(
            &self.kernel,
            &self.self_id,
            &self.client_id,
            json!({"type": "token", "text": t, "source": self.self_id.as_str()}),
        )
        .await;
        PassParts::show(&self.parts, t).await;
    }
}

#[async_trait]
impl crate::provider::Live for LiveView {
    async fn token(&self, t: &str) {
        if self.about {
            return;
        }
        let mut first = self.first.lock().await;
        self.send(t, &mut first).await;
    }
}

/// The assistant row's `attributes`, stored and returned by the retrieval verbs, never
/// shown to the model (a request carries a row's content only, [`crate::model_format::map`]): what served it (the provider agent, the chat itself
/// when it names none, and the model it ran), its token counts (`used`, #766 1.7), the
/// `window` of the request its view was built for when the endpoint reported one, the
/// price of `used.pass.total` with the chat's running cost (#970; added to `landing`), and
/// the request's `parts` and `totals`. What the chat
/// remembers of the request is handed back.
#[allow(clippy::too_many_arguments)]
fn assistant_attributes(
    row: &mut Value,
    self_id: &AgentId,
    kernel: &Arc<Kernel>,
    provider: &Arc<dyn Provider>,
    landing: &mut crate::used::Landing,
    window: Option<Window>,
    prev_request: Option<&crate::row_attrs::PrevRequest>,
    seed: Option<Value>,
    message_id: i64,
    request_parts: Vec<Value>,
) -> crate::row_attrs::PrevRequest {
    let mut attrs = Map::new();
    let provider_id = crate::helpers::agent_meta(self_id, kernel)
        .get(crate::remote_provider::PROVIDER_FIELD)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map_or_else(|| self_id.as_str().to_string(), String::from);
    let model = provider.model();
    let used = landing.landed;
    // the serving provider's bundle names its default cache rates (#970)
    let defaults = kernel
        .resolve_target(&provider_id)
        .and_then(|a| a.handler_module.clone())
        .and_then(|hm| crate::prices::cache_defaults_of(&hm));
    if let Some(c) = crate::row_attrs::cost(
        Some(&used.pass.total),
        &crate::helpers::agent_meta(&AgentId::from(provider_id.as_str()), kernel),
        &model,
        defaults,
    ) {
        landing.cost_running = landing.cost_running.plus(&c);
        attrs.insert(
            "cost".to_string(),
            crate::row_attrs::cost_value(&c, landing.cost_running),
        );
    }
    attrs.insert("used".to_string(), used.to_value());
    if let Some(w) = window {
        attrs.insert("window".to_string(), w.to_value());
    }
    // the setup backend is no model: a row's `model` is one the chat can be answered by
    if !model.is_empty() && !crate::setup::runs(kernel, self_id) {
        attrs.insert("model".to_string(), json!(model));
    }
    attrs.insert("provider".to_string(), json!(provider_id));
    let (parts, totals, next) =
        crate::row_attrs::build(prev_request, seed, message_id, request_parts);
    attrs.insert("parts".to_string(), parts);
    attrs.insert("totals".to_string(), totals);
    if let Some(m) = row.as_object_mut() {
        m.insert("attributes".to_string(), Value::Object(attrs));
    }
    next
}

/// A report's first line: the `error` of a `retrying` status and of the trace.
fn first_line(report: &str) -> &str {
    report.lines().next().unwrap_or_default()
}

/// `template` (the re-ask after a thinking cut, [`crate::think::THINKING_CUT`], or the
/// stop after a second one) naming the cap of the chat's pass
/// ([`crate::record::thinking_cap`]): its provider's `max_tokens` (#632), read from the
/// provider's record (`meta` is the chat's).
fn thinking_note(template: &str, meta: &Map<String, Value>, kernel: &Kernel) -> String {
    let provider = meta
        .get(crate::remote_provider::PROVIDER_FIELD)
        .and_then(Value::as_str)
        .map(|p| crate::helpers::agent_meta(&AgentId::from(p), kernel))
        .unwrap_or_default();
    let budget = crate::record::thinking_cap(&provider).unwrap_or_default();
    crate::model_format::fill(template, &[("budget", &budget.to_string())])
}

/// The calibration (`calib`, `reported`) from a sequence's window: the prompt the
/// endpoint counted over our estimate of the view it was sent (`sent`, mapped). No window
/// (no report) leaves both as they were.
fn calibrate(state: &BackendState, window: Option<Window>, sent: &[Value]) {
    let Some(reported) = window.map(Window::sum).filter(|n| *n > 0) else {
        return;
    };
    let est = estimate_tokens(sent).max(1);
    *state.calib.lock().expect("calib poisoned") = Some(reported as f64 / est as f64);
    *state.reported.lock().expect("reported poisoned") = Some(reported);
}

/// `calib` cleared when `kind` is not the type of the chat's last finished pass
/// (Q37): the projection then runs at 1.0. A model switch inside one type keeps it.
fn clear_calib_on_type_change(state: &BackendState, kind: &str) {
    let last = *state.last_type.lock().expect("last_type poisoned");
    if last.is_some_and(|k| k != kind) {
        *state.calib.lock().expect("calib poisoned") = None;
    }
}

/// A failed attempt's counts as the endpoint reported them, for its `retry` trace row:
/// `prompt` (what the cache did not serve or write), `completion`, and `cache_read` and
/// `cache_write` when it named them. None when it reported nothing.
fn retry_counts(report: &crate::provider::ProviderReport) -> Map<String, Value> {
    match serde_json::to_value(Counts::of(report)) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    }
}

/// The token figures a finished generation's `status` `done` carries (a chat
/// shows `42 tok/s · 3.1k / 64k ctx`): `prompt_tokens` and
/// `completion_tokens` as the endpoint REPORTED them (#766, 1.7: `prompt` is the
/// window's sum, the prompt of attempt 1 of the sequence the answer came from;
/// `completion` is the accepted attempt's) — estimated (this layer's own count)
/// when it reported none, and then `prompt_tokens_estimated` /
/// `completion_tokens_estimated` says so — `gen_seconds` (the wall time from the
/// request to the stream's end, thinking included) and `context_window` (the
/// window in force).
#[must_use]
pub fn usage_detail(
    prompt: Option<i64>,
    completion: Option<i64>,
    sent: &[Value],
    text: &str,
    gen_seconds: f64,
    window: i64,
) -> Map<String, Value> {
    let mut m = Map::new();
    match prompt.filter(|n| *n > 0) {
        Some(n) => {
            m.insert("prompt_tokens".into(), json!(n));
        }
        None => {
            m.insert("prompt_tokens".into(), json!(estimate_tokens(sent)));
            m.insert("prompt_tokens_estimated".into(), json!(true));
        }
    }
    match completion.filter(|n| *n > 0) {
        Some(n) => {
            m.insert("completion_tokens".into(), json!(n));
        }
        None => {
            // `max(1, len(text) // 4) if text else 0` — chars, not bytes
            let chars = i64::try_from(text.chars().count()).unwrap_or(i64::MAX);
            let est = if chars == 0 { 0 } else { (chars / 4).max(1) };
            m.insert("completion_tokens".into(), json!(est));
            m.insert("completion_tokens_estimated".into(), json!(true));
        }
    }
    m.insert(
        "gen_seconds".into(),
        json!((gen_seconds * 1000.0).round() / 1000.0),
    );
    m.insert("context_window".into(), json!(window));
    m
}

/// Every open part ABORTS for its watchers (`"error"`), and the provider failure
/// is handed back.
async fn abort_parts(parts: &tokio::sync::Mutex<PassParts>, e: ProviderError) -> GenFailure {
    let mut p = parts.lock().await;
    let evs = p.splitter.stop("error");
    p.publisher.push(evs, true).await;
    GenFailure::Provider(e)
}

/// The pass a delivered reply answers: `↑N` on the FIRST tag of the incoming
/// text, read only when the chat wrote it (`origin` is the chat itself). A person's text,
/// and any other sender's, is plain text: its `[reply to …]` is no header. Anything else
/// is a ROOT.
pub(crate) fn incoming_parent(text: &str, origin: &str, own: &str) -> Option<i64> {
    if origin != own {
        return None;
    }
    crate::route::header::reply(crate::grammar::Grammar::shipped(), text)?.up
}

#[cfg(test)]
mod retry_wait_tests {
    use super::retry_wait;
    use std::time::Duration;

    /// The wait before a retry is the longer of the backoff and what the server stated;
    /// a stated wait over the limit is not waited out (#1320).
    #[test]
    fn the_wait_is_the_longer_of_the_backoff_and_the_stated_one_up_to_the_limit() {
        let secs = Duration::from_secs;
        let max = crate::constants::RETRY_AFTER_MAX_SECS;
        assert_eq!(max, 120);
        for (backoff, stated, want) in [
            (2, None, Some(2)),
            (2, Some(40), Some(40)),
            (8, Some(1), Some(8)),
            (4, Some(0), Some(4)),
            (2, Some(max), Some(max)),
            (2, Some(max + 1), None),
            (32, Some(3600), None),
        ] {
            assert_eq!(
                retry_wait(secs(backoff), stated),
                want.map(secs),
                "{backoff} {stated:?}"
            );
        }
    }
}

#[cfg(test)]
mod usage_tests {
    use super::{incoming_parent, usage_detail};

    /// A person's typed `[reply to …]` is no reply: only the chat's own text is read for
    /// a header (#1243).
    #[test]
    fn a_persons_reply_header_is_plain_text() {
        let typed = "[reply to 1 · x y · \u{2191}7]\nhi";
        assert_eq!(
            incoming_parent(typed, "ai", "ai"),
            Some(7),
            "the chat's own reply"
        );
        assert_eq!(
            incoming_parent(typed, "client-1", "ai"),
            None,
            "a person's text"
        );
        assert_eq!(
            incoming_parent(typed, "other-agent", "ai"),
            None,
            "another sender's text"
        );
    }
    use serde_json::json;

    /// The done detail carries the token usage: reported figures as
    /// reported; none reported → estimated and marked so.
    #[test]
    fn the_done_detail_carries_the_token_usage() {
        let view = vec![json!({"role": "user", "content": "go"})];
        let d = usage_detail(Some(1234), Some(56), &view, "answer", 1.23456, 32768);
        assert_eq!(
            serde_json::Value::Object(d),
            json!({"prompt_tokens": 1234, "completion_tokens": 56,
                   "gen_seconds": 1.235, "context_window": 32768})
        );
        let d = usage_detail(None, None, &view, "abcdefgh", 0.5, 8192);
        assert_eq!(d["prompt_tokens_estimated"], json!(true));
        assert_eq!(d["completion_tokens"], json!(2));
        assert_eq!(d["completion_tokens_estimated"], json!(true));
        assert!(d["prompt_tokens"].as_i64().is_some_and(|n| n > 0));
    }
}
