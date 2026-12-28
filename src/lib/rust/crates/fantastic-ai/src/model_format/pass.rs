//! THE PASS PATH (#766, spec 1.5): the one place the chat asks its model.
//!
//! A [`Pass`] is built once per pass (in `agent_loop::prepare`) and once per verb that
//! runs a helper outside a pass (`context_recall`, `context_fold`), and is handed down
//! where the provider went before. It holds the chat's provider and state and the model
//! TYPE of the pass, fixed for its life: the type's declaration ([`Decl`]), which the
//! map writes every model-visible text from ([`super::map`]).
//!
//! Two modes:
//! - [`Mode::Pass`], the agent's pass: its view mapped for the type through the
//!   chat's render cache ([`Pass::view`]), one request ([`Pass::request`]), the
//!   endpoint's report read after the stream ended ([`Pass::report`]).
//! - [`Mode::Task`], the harness's helpers (the fold summarizer and `compose`): the
//!   same map, uncached, on each message, because their prompts hold history rows with
//!   calls; one request; no parse, no check, no retry; the result is plain text with the
//!   reasoning stripped ([`Pass::task`]).
//!
//! A HELPER'S REQUEST IS A STEP (#795): a helper is plain code that READS its task
//! answers from the pass's book ([`Pass::task`]); one it has not got yet makes it stop
//! with [`Pending`], and the step that ran it sends that request ([`answer`], a
//! `complete` through [`crate::provider::begin`]). The settle writes the answer in the
//! book and runs the helper again from its start ([`drive`]): every answer it read
//! before is read again, in the same order, so the helper is a pure function of its
//! input and its answers, and nothing waits for a model.
//!
//! The window estimate of a message is counted on the bytes the pass sends of it
//! ([`Pass::tokens`]), so a projection fits what this type is sent.
//!
//! Every request clears the provider's counts first and reads its report after, so a
//! count is never read from a report an earlier request left.
//!
//! Both modes hand their counts to the chat's token accounting ([`crate::used`]): a
//! task pass's go to `task` as it ends; a pass attempt's go to `pass.rejected`
//! ([`Pass::rejected`]) or are held as the accepted one ([`Pass::accepted`]) until the
//! pass's row is stored.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

use crate::dialect::{Foreign, Part, What};
use fantastic_kernel::{AgentId, Kernel};
use serde_json::{json, Map, Value};

use sha2::{Digest as _, Sha256};

use super::cache::{bound_of, epoch, Ctx, View};
use super::map::Shown;
use super::{trace, Decl};
use crate::provider::{Provider, ProviderError, ProviderReport};
use crate::state::BackendState;
use crate::used::Counts;

/// Which of the two kinds of model request a pass makes: the `mode` of its trace rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// The agent's own pass: rendered through the cache, its answer read as calls.
    Pass,
    /// A harness helper: rendered uncached, its answer plain text.
    Task,
}

impl Mode {
    /// The trace value.
    #[must_use]
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Task => "task",
        }
    }
}

/// What a task pass gives back.
#[derive(Clone, Debug)]
pub(crate) struct Task {
    /// The answer, reasoning stripped; never parsed.
    pub(crate) text: String,
    /// The endpoint's report of the request.
    pub(crate) report: ProviderReport,
}

/// One chat's model requests of one pass, or of one verb.
pub(crate) struct Pass {
    /// The chat's provider: the raw-text streamer.
    pub(crate) provider: Arc<dyn Provider>,
    /// The chat's state: its render cache and the model its provider last named.
    pub(crate) state: Arc<BackendState>,
    /// The model type of the pass.
    pub(crate) kind: &'static str,
    /// The type's declaration: its call renderer and reader, markers and sections.
    pub(crate) decl: &'static Decl,
    /// The chat's own id: the `{self}` of a marker's unfold call.
    pub(crate) own: String,
    /// The model id the type was chosen by ([`super::model_id::model_of`]).
    pub(crate) model: Option<String>,
    /// The chat record's `provider_id`.
    pub(crate) provider_id: Option<String>,
    /// The chat record's `call_form` (#944, #1149): which of our own forms a model with no
    /// native dialect is written in.
    pub(crate) call_form: Option<String>,
    /// The serving provider's `long_context_tokens`: a request over it is billed at the
    /// provider's long-context prices.
    long_over: Option<i64>,
    /// The serving provider's window (its `context_window` or `num_ctx`, else the chat's).
    window: Option<i64>,
    /// The serving provider's `max_tokens`: the most its model writes in one answer.
    most: Option<i64>,
    /// The agent's pass in flight its helpers work for ([`crate::life`]): they end with it.
    /// `None`: a verb's pass.
    pub(crate) epoch: Option<u64>,
    /// The trace events of the pass's requests, both modes, in order: a pass takes
    /// them at its end; a verb's pass drops them (a task pass outside a pass writes no
    /// trace row).
    events: Mutex<trace::Events>,
    /// The window estimate of each message mapped so far, by the digest of what it maps
    /// from: a projection sizes one message many times.
    sizes: Mutex<BTreeMap<[u8; 32], i64>>,
    /// The task answers its helpers read, in the order they asked ([`Pass::task`]).
    book: Mutex<Book>,
}

/// A HELPER STOPPED for a task answer it has not got yet ([`Pass::task`]): the step that
/// ran it sends the request ([`answer`]) and runs it again once it settled ([`drive`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Pending;

/// One task request: the messages in the type's form and the output bound.
#[derive(Debug, Clone, PartialEq)]
struct Asked {
    sent: Vec<Value>,
    max_tokens: Option<i64>,
}

/// The task answers of a pass, in ask order: each request with its answer or why it
/// failed, the next to read, and the request the helper stopped at.
#[derive(Debug, Default)]
struct Book {
    answered: Vec<(Asked, Result<Task, ProviderError>)>,
    cursor: usize,
    need: Option<Asked>,
}

impl Pass {
    /// THE PASS OF `self_id`'S NEXT REQUEST, as a STEP (#795): its type from the model id
    /// ([`super::model_id::model_of`], [`super::model_id::type_of`]), `rows` the history the pass read; `next` gets it.
    pub(crate) async fn begin<R, F, Fut>(
        provider: Arc<dyn Provider>,
        self_id: &AgentId,
        state: &Arc<BackendState>,
        kernel: &Arc<Kernel>,
        rows: Vec<crate::row::Row>,
        rec: R,
        next: F,
    ) where
        R: Send + 'static,
        F: FnOnce(R, Self) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let meta = crate::helpers::agent_meta(self_id, kernel);
        let model =
            super::model_id::model_of(&meta, state, || super::model_id::newest_model_in(&rows));
        // the chat's own `call_form` (#1149), whatever its provider
        let call_form = crate::remote_provider::call_form_of(&meta);
        let mut pass = Self::with_model(provider, self_id, state, &meta, model, call_form);
        let serving = pass.provider_id.as_deref().unwrap_or(self_id.as_str());
        let served = crate::helpers::agent_meta(&AgentId::from(serving), kernel);
        let named = |m: &Map<String, Value>, k: &str| m.get(k).and_then(Value::as_i64);
        pass.long_over = named(&served, "long_context_tokens");
        pass.window = [&served, &meta]
            .into_iter()
            .find_map(|m| named(m, "context_window").or_else(|| named(m, "num_ctx")));
        pass.most = named(&served, "max_tokens");
        next(rec, pass).await;
    }

    /// TESTS: [`Self::begin`] driven to its end over the chat's history.
    #[cfg(test)]
    pub(crate) async fn new(
        provider: Arc<dyn Provider>,
        self_id: &AgentId,
        state: &Arc<BackendState>,
        kernel: &Arc<Kernel>,
    ) -> Self {
        let rows = crate::memory::load_history(self_id, kernel, false)
            .await
            .unwrap_or_default()
            .into_iter()
            .map(crate::row::Row::from)
            .collect();
        let (tx, rx) = tokio::sync::oneshot::channel();
        Self::begin(
            provider,
            self_id,
            state,
            kernel,
            rows,
            tx,
            |tx, p| async move {
                let _ = tx.send(p);
            },
        )
        .await;
        rx.await.expect("the pass step ran")
    }

    /// The pass of `self_id`'s next request for the model id `model`.
    pub(crate) fn with_model(
        provider: Arc<dyn Provider>,
        self_id: &AgentId,
        state: &Arc<BackendState>,
        meta: &Map<String, Value>,
        model: Option<String>,
        call_form: Option<String>,
    ) -> Self {
        let kind =
            crate::dialect::for_model(model.as_deref().unwrap_or_default(), call_form.as_deref())
                .id;
        // the answers are read in the grammar the record offers (#709)
        let decl = super::offering(kind, crate::line_summary::offered(meta));
        let provider_id = meta
            .get(crate::remote_provider::PROVIDER_FIELD)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        Self::of(
            provider,
            Arc::clone(state),
            decl,
            model,
            provider_id,
            call_form,
            self_id.as_str(),
        )
    }

    /// A pass of the registered type `decl` for the chat `own`.
    fn of(
        provider: Arc<dyn Provider>,
        state: Arc<BackendState>,
        decl: &'static Decl,
        model: Option<String>,
        provider_id: Option<String>,
        call_form: Option<String>,
        own: &str,
    ) -> Self {
        Self {
            provider,
            state,
            kind: decl.name(),
            decl,
            own: own.to_string(),
            model,
            provider_id,
            call_form,
            long_over: None,
            window: None,
            most: None,
            epoch: None,
            events: Mutex::new(trace::Events::default()),
            sizes: Mutex::new(BTreeMap::new()),
            book: Mutex::new(Book::default()),
        }
    }

    /// A `default` pass over `provider` on a state of its own (tests).
    #[cfg(test)]
    pub(crate) fn for_test(provider: Arc<dyn Provider>) -> Self {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let own = format!("pass_test_{n}");
        let state = crate::state::BackendState::new();
        Self::of(
            provider,
            state,
            super::of(super::DEFAULT),
            None,
            None,
            None,
            &own,
        )
    }

    /// A pass of type `kind` over `provider` on `state`, for model `model` (tests).
    #[cfg(test)]
    pub(crate) fn typed_for_test(
        provider: Arc<dyn Provider>,
        state: Arc<BackendState>,
        kind: &str,
        model: Option<&str>,
    ) -> Self {
        Self::of(
            provider,
            state,
            super::of(kind),
            model.map(str::to_string),
            Some("p".to_string()),
            None,
            "ai",
        )
    }

    /// The trace events so far, to add to ([`View::finish`]) or read.
    pub(crate) fn events(&self) -> MutexGuard<'_, trace::Events> {
        self.events
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The trace events so far, taken.
    pub(crate) fn take_events(&self) -> trace::Events {
        std::mem::take(&mut *self.events())
    }

    /// THE TYPE RESTART (Q26, step 4): the same chat's pass for `model`, the model a
    /// failed attempt's reply named, when its type is not this pass's. The events so far
    /// move to it, so the pass takes them all at its end. `None`: no model named, or one
    /// of this pass's own type.
    pub(crate) fn retyped(&self, model: &str) -> Option<Self> {
        if model.is_empty() {
            return None;
        }
        let kind = crate::dialect::for_model(model, self.call_form.as_deref()).id;
        if kind == self.kind {
            return None;
        }
        let mut next = Self::of(
            Arc::clone(&self.provider),
            Arc::clone(&self.state),
            super::offering(
                kind,
                self.decl.dialect.grammar.offers(crate::line_summary::CALL),
            ),
            Some(model.to_string()),
            self.provider_id.clone(),
            self.call_form.clone(),
            &self.own,
        );
        next.epoch = self.epoch;
        next.long_over = self.long_over;
        (next.window, next.most) = (self.window, self.most);
        let moved = self.take_events();
        *next.events() = moved;
        Some(next)
    }

    /// THE PASS'S VIEW (step 3): `messages` in flight (their pieces, their row `id`, the
    /// form each took) mapped for the type through the chat's render cache; the bound is
    /// read from `meta`, the chat's record, at every pass. The [`View`] holds the pass's
    /// pins until it is finished or dropped.
    pub(crate) fn view(&self, messages: &[Value], meta: &Map<String, Value>) -> View<'static> {
        let shown: Vec<Shown> = messages.iter().map(Shown::of).collect();
        let last_send = *self
            .state
            .last_send_secs
            .lock()
            .expect("last_send poisoned");
        let ctx = Ctx {
            epoch: epoch(),
            bound: bound_of(meta),
            model: self.model.as_deref(),
            provider_id: self.provider_id.as_deref(),
            last_send,
        };
        let (mut view, refused) = super::map::capture(|| {
            self.state
                .render_cache
                .view_shared(self.decl, &self.own, &shown, &ctx)
        });
        // rows no one reads for a call form: a kept failed attempt, and any other sender's text
        let unread: Vec<bool> = shown
            .iter()
            .map(|s| s.attempt || s.is_other_senders(&self.own))
            .collect();
        // NO MODEL ID, NO DIALECT: the call form the model is taught follows its id, so a pass
        // that cannot name its model sends nothing (a quiet JSON form would change the system
        // block once the model is known, and with it the whole cached prefix). A chat with no
        // provider is left to the provider's own refusal, which names the missing field.
        view.fault = self.no_model().or_else(|| {
            refused.map(super::map::PassFault::Render).or_else(|| {
                mixed_forms(self.decl, &view.messages, &unread).map(super::map::PassFault::Mixed)
            })
        });
        view
    }

    /// A chat that completes through a provider and names no model: the pass does no work
    /// at all (no request of its own, no helper's). A chat with no provider is left to the
    /// provider's own refusal, which names the missing field.
    pub(crate) fn no_model(&self) -> Option<super::map::PassFault> {
        let known = self.model.as_deref().is_some_and(|m| !m.is_empty());
        match (known, self.provider_id.as_ref()) {
            (false, Some(p)) => Some(super::map::PassFault::NoModel(p.clone())),
            _ => None,
        }
    }

    /// THE WINDOW ESTIMATE of `message` in flight: [`crate::context::estimate_one`] of
    /// the bytes this pass sends of it: its text the render cache keeps, else mapped here
    /// ([`super::map::content`]).
    #[must_use]
    pub(crate) fn tokens(&self, message: &Value) -> i64 {
        let shown = Shown::of(message);
        let source = super::map::canonical(&shown);
        let mut h = Sha256::new();
        h.update(&source);
        h.update(
            serde_json::to_vec(&(&shown.role, &shown.images, &shown.cache_mark))
                .unwrap_or_default(),
        );
        let key: [u8; 32] = h.finalize().into();
        let mut sizes = self
            .sizes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(n) = sizes.get(&key) {
            return *n;
        }
        let content = self.content(&shown, &source);
        let n = crate::context::estimate_one(&super::map::message_with(&shown, content));
        sizes.insert(key, n);
        n
    }

    /// The content this pass sends for `shown`, whose canonical bytes are `source`: its
    /// text the render cache keeps, else mapped here ([`super::map::content`]). The bytes
    /// [`Pass::view`] sends for it.
    fn content(&self, shown: &Shown, source: &[u8]) -> Value {
        match self.state.render_cache.kept(self.kind, shown, source) {
            Some(text) => Value::String(text),
            None => super::map::content(self.decl, &self.own, shown),
        }
    }

    /// The text this pass sends for `message` in flight ([`Pass::content`]).
    #[must_use]
    pub(crate) fn text(&self, message: &Value) -> String {
        let shown = Shown::of(message);
        let source = super::map::canonical(&shown);
        let (content, _) = super::map::capture(|| self.content(&shown, &source));
        match content {
            Value::String(s) => s,
            other => other.to_string(),
        }
    }

    /// [`Pass::tokens`] summed over `messages`.
    #[must_use]
    pub(crate) fn tokens_all(&self, messages: &[Value]) -> i64 {
        messages.iter().map(|m| self.tokens(m)).sum()
    }

    /// The `max_tokens` of a side call that asks `messages` for a text of `budget` tokens:
    /// the budget and [`crate::constants::THINK_ALLOWANCE`] for the thinking before it, cut
    /// to what the provider's window and its own `max_tokens` leave (an endpoint refuses a
    /// bound over either), never under [`crate::constants::THINK_ALLOWANCE_MIN`].
    #[must_use]
    pub(crate) fn side_bound(&self, messages: &[Value], budget: i64) -> i64 {
        use crate::constants::{THINK_ALLOWANCE, THINK_ALLOWANCE_MIN};
        // the prompt is an estimate, and dense text holds more tokens than it says
        let prompt = self.tokens_all(messages) * 5 / 4;
        let room = self.window.map(|w| w - prompt);
        [room, self.most]
            .into_iter()
            .flatten()
            .fold(budget + THINK_ALLOWANCE, i64::min)
            .max(budget + THINK_ALLOWANCE_MIN)
    }

    /// The prompt tokens (in the estimate's units) a side call for a text of `budget`
    /// tokens may hold inside the provider's window beside the least room its answer has
    /// ([`Pass::side_bound`]); the estimate is read as the chat's own requests read it, by
    /// what the endpoint last counted (`calib`). `None`: the window is not known.
    #[must_use]
    pub(crate) fn side_room(&self, budget: i64) -> Option<i64> {
        let calib = self
            .state
            .calib
            .lock()
            .expect("calib poisoned")
            .filter(|c| *c > 0.0)
            .unwrap_or(1.0);
        self.window
            .map(|w| ((w - budget - crate::constants::THINK_ALLOWANCE_MIN) as f64 / calib) as i64)
    }

    /// A pass whose provider has the window `window` and writes `most` at a time (tests).
    #[cfg(test)]
    pub(crate) fn bounded_for_test(mut self, window: Option<i64>, most: Option<i64>) -> Self {
        (self.window, self.most) = (window, most);
        self
    }

    /// THE REPORT READ, after a request's stream ended: the endpoint's report. When it
    /// holds cache counts, a `prefix_cache` event carries them as reported, the one
    /// measured value about the endpoint's cache; nothing else reads them as a
    /// prediction. In a pass, the model the provider names is kept as the chat's
    /// `model_seen` (spec 1.3).
    pub(crate) fn report(&self, mode: Mode) -> ProviderReport {
        let report = self.provider.report();
        if report.cache_read.is_some() || report.cache_write.is_some() {
            let mut fields = Map::new();
            if let Some(n) = report.cache_read {
                fields.insert("cache_read".into(), json!(n));
            }
            if let Some(n) = report.cache_write {
                fields.insert("cache_write".into(), json!(n));
            }
            self.events()
                .push(mode.name(), self.kind, "prefix_cache", fields);
        }
        if mode == Mode::Pass {
            super::model_id::note_seen(&self.state, &self.provider.model());
        }
        report
    }

    /// The counts of a request of this pass, by the provider's prices ([`Counts::billed`]).
    fn counts(&self, report: &ProviderReport) -> Option<Counts> {
        Counts::billed(report, self.long_over)
    }

    /// A pass attempt the chat threw away: its counts wait for the next row's
    /// `pass.rejected` ([`crate::used::reject`]).
    pub(crate) fn rejected(&self, report: &ProviderReport) {
        crate::used::reject(&self.state, self.counts(report));
    }

    /// The pass attempt the chat took: its counts held until its row is stored
    /// ([`crate::used::Accepted`]).
    #[must_use]
    pub(crate) fn accepted(&self, report: &ProviderReport) -> crate::used::Accepted {
        crate::used::Accepted::hold(&self.state, self.counts(report))
    }

    /// A TASK PASS (step 7), READ FROM THE BOOK (#795): each message mapped for the type
    /// with no cache (one stored text each), the answer whole, reasoning stripped; never
    /// parsed, so a call form in it is text. An inner `Err`: the request failed or its stream
    /// did. [`Pending`]: this request has no answer yet — the helper stops, and the step
    /// that runs it sends the request ([`answer`]) and runs it again ([`drive`]).
    pub(crate) fn task(
        &self,
        messages: &[Value],
        max_tokens: Option<i64>,
    ) -> Result<Result<Task, ProviderError>, Pending> {
        // no model, no work: a helper of a pass with no model queues and sends nothing
        if let Some(fault) = self.no_model() {
            return Ok(Err(crate::agent_loop::fault_error(fault)));
        }
        // a task's prompt names calls without any form (strategies::neutral_calls); a fault
        // here (a corrupt stored row) is reported and the task sends nothing
        let (sent, refused) =
            super::map::capture(|| super::map::messages(self.decl, &self.own, messages));
        if let Some(f) = refused {
            fantastic_kernel::elog!(
                "  [ai] {}: a task prompt could not be written: {f}",
                self.own
            );
            return Ok(Err(crate::agent_loop::fault_error(
                super::map::PassFault::Render(f),
            )));
        }
        self.read(Asked { sent, max_tokens })
    }

    /// A TASK ASKED INSIDE THE CHAT'S OWN CONVERSATION (#1401): `request`, the chat's
    /// messages in flight, each sent as the pass's own request sends it (the text the
    /// render cache keeps, else mapped here; its role, images and cache mark carried), so
    /// every byte of them equals the chat's request; then `said`, the harness's ask and
    /// what followed it, sent as they are. Read as [`Pass::task`] reads: the answer whole,
    /// reasoning stripped, never parsed, so a call in it is text; no row is written and
    /// nobody is told. [`Pending`]: this request has no answer yet.
    pub(crate) fn aside(
        &self,
        request: &[Value],
        said: &[Value],
        max_tokens: Option<i64>,
    ) -> Result<Result<Task, ProviderError>, Pending> {
        if let Some(fault) = self.no_model() {
            return Ok(Err(crate::agent_loop::fault_error(fault)));
        }
        let (mut sent, refused) = super::map::capture(|| {
            request
                .iter()
                .map(|m| {
                    let shown = Shown::of(m);
                    let source = super::map::canonical(&shown);
                    let content = self.content(&shown, &source);
                    super::map::message_with(&shown, content)
                })
                .collect::<Vec<Value>>()
        });
        if let Some(f) = refused {
            fantastic_kernel::elog!(
                "  [ai] {}: a task prompt could not be written: {f}",
                self.own
            );
            return Ok(Err(crate::agent_loop::fault_error(
                super::map::PassFault::Render(f),
            )));
        }
        sent.extend(said.iter().cloned());
        self.read(Asked { sent, max_tokens })
    }

    /// The answer of the task request `asked`, read from the book in ask order.
    fn read(&self, asked: Asked) -> Result<Result<Task, ProviderError>, Pending> {
        let mut b = self
            .book
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let i = b.cursor;
        match b.answered.get(i) {
            Some((a, t)) if *a == asked => {
                let t = t.clone();
                b.cursor += 1;
                Ok(t)
            }
            _ => {
                // a helper that asks something else from here on: its later answers are not its
                b.answered.truncate(i);
                b.need = Some(asked);
                Err(Pending)
            }
        }
    }

    /// The helper runs again from its start: it reads its answers from the first.
    fn replay(&self) {
        let mut b = self
            .book
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        b.cursor = 0;
        b.need = None;
    }

    /// The request the helper stopped at, taken.
    fn take_need(&self) -> Option<Asked> {
        self.book
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .need
            .take()
    }

    /// A task request settled: its answer (or its failure) is written in the book, the counts
    /// reported of it go to the next stored row's `task` ([`crate::used::task`]).
    fn answered(&self, asked: Asked, read: Result<String, ProviderError>) {
        crate::used::task(&self.state, self.counts(&self.provider.report()));
        let task = read.map(|text| {
            let report = self.report(Mode::Task);
            Task {
                text: crate::think::without_thinking(crate::grammar::Grammar::shipped(), &text),
                report,
            }
        });
        self.book
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .answered
            .push((asked, task));
    }
}

/// Where a task request's tokens go: nowhere — its answer is read from the settle.
struct Unseen;

#[async_trait::async_trait]
impl crate::provider::Live for Unseen {
    async fn token(&self, _t: &str) {}
}

/// THE HELPER'S REQUEST, as a STEP (#795): the request `pass`'s helper stopped at goes
/// out as one `complete` ([`crate::provider::begin`], `owner`'s), and its settle writes
/// the answer in the book and runs `next` with `rec` and the pass. A pass whose helper
/// stopped at nothing runs `next` at once.
///
/// A request of the pass in flight is that pass's to stop: its abort and its execution are
/// in the pass's entry. A pass that ended meanwhile asks nothing, and `next` never runs.
pub(crate) async fn answer<R, F, Fut>(
    kernel: &Arc<Kernel>,
    owner: &AgentId,
    pass: Pass,
    rec: R,
    next: F,
) where
    R: Send + 'static,
    F: FnOnce(R, Pass) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let Some(asked) = pass.take_need() else {
        return next(rec, pass).await;
    };
    // its own signal: a stop of an earlier request never ends this one
    let abort = Arc::new(tokio::sync::Notify::new());
    let epoch = pass.epoch;
    // the pass's own requests so far: a link retry prepares it again after one
    let mut serial = 0;
    if let Some(epoch) = epoch {
        let entered = crate::life::with_entry(kernel, owner, epoch, |c| {
            c.abort = Arc::clone(&abort);
            c.task_id = None;
            c.request
        });
        let Some(n) = entered else { return };
        serial = n;
    }
    let (k, me, mine) = (Arc::clone(kernel), owner.clone(), Arc::clone(&abort));
    let launched: crate::provider::Launched = Box::new(move |pid| {
        let Some(epoch) = epoch else { return };
        let entered = crate::life::with_entry(&k, &me, epoch, |c| {
            // this request settled already: the entry is another one's
            if Arc::ptr_eq(&c.abort, &mine) && c.request == serial {
                c.task_id = Some(pid.0.to_string());
            }
        });
        if entered.is_none() {
            // the pass ended before its request had an execution
            fantastic_kernel::spawn_inherit(async move {
                k.cancel_task(&pid).await;
            });
        }
    });
    let provider = Arc::clone(&pass.provider);
    // A FRESH reading per request: the provider's counts cleared first
    provider.clear_prompt_tokens();
    provider.clear_stop_reason();
    let sent = asked.sent.clone();
    let max_tokens = asked.max_tokens;
    let done: crate::provider::Done = Box::new(move |read| {
        Box::pin(async move {
            pass.answered(asked, read);
            next(rec, pass).await;
        })
    });
    let secs = crate::constants::send_timeout_secs(kernel);
    crate::provider::begin(
        provider,
        kernel,
        owner,
        sent,
        max_tokens,
        (std::time::Duration::from_secs_f64(secs), secs),
        abort,
        Arc::new(Unseen),
        done,
        launched,
    )
    .await;
}

/// A HELPER RUN TO ITS END, as STEPS (#795): `helper` runs over the pass; each time it
/// stops for a task answer ([`Pending`]), that request is sent ([`answer`]) and the
/// helper runs again, from its start, when it settled. `next` gets the helper's result; it
/// never runs when the pass it works for ended meanwhile, so nothing of it is written.
pub(crate) fn drive<R, T, H, F, Fut>(
    kernel: Arc<Kernel>,
    owner: AgentId,
    pass: Pass,
    rec: R,
    helper: H,
    next: F,
) -> futures_util::future::BoxFuture<'static, ()>
where
    R: Send + 'static,
    T: Send + 'static,
    H: Fn(&Pass, &mut R) -> Result<T, Pending> + Send + Sync + 'static,
    F: FnOnce(R, Pass, T) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    Box::pin(async move {
        if pass
            .epoch
            .is_some_and(|epoch| !crate::life::is_current(&kernel, &owner, epoch))
        {
            return;
        }
        pass.replay();
        let mut rec = rec;
        match helper(&pass, &mut rec) {
            Ok(t) => next(rec, pass, t).await,
            Err(Pending) => {
                let (k, me) = (Arc::clone(&kernel), owner.clone());
                answer(&k, &me, pass, rec, move |rec, pass| {
                    drive(kernel, owner, pass, rec, helper, next)
                })
                .await;
            }
        }
    })
}

/// TESTS: `helper` run to its end over `pass`, its task requests read whole here (an
/// in-process provider's stream; a provider agent's request through
/// [`crate::provider::begin`], its settle awaited by the test).
#[cfg(test)]
pub(crate) async fn settled<T>(
    pass: &Pass,
    kernel: Option<&Arc<Kernel>>,
    helper: impl Fn(&Pass) -> Result<T, Pending>,
) -> T {
    pass.replay();
    loop {
        if let Ok(t) = helper(pass) {
            return t;
        }
        let asked = pass
            .take_need()
            .expect("a pending helper names its request");
        pass.provider.clear_prompt_tokens();
        pass.provider.clear_stop_reason();
        let read = if pass.provider.remote().is_some() {
            let kernel = kernel.expect("a provider agent is reached through a kernel");
            let (tx, rx) = tokio::sync::oneshot::channel();
            let done: crate::provider::Done = Box::new(move |r| {
                Box::pin(async move {
                    let _ = tx.send(r);
                })
            });
            let secs = crate::constants::send_timeout_secs(kernel);
            crate::provider::begin(
                Arc::clone(&pass.provider),
                kernel,
                &AgentId::from(pass.own.as_str()),
                asked.sent.clone(),
                asked.max_tokens,
                (std::time::Duration::from_secs_f64(secs), secs),
                Arc::new(tokio::sync::Notify::new()),
                Arc::new(Unseen),
                done,
                Box::new(|_| {}),
            )
            .await;
            rx.await
                .unwrap_or_else(|_| Err(ProviderError::cancelled("the request was dropped")))
        } else {
            async {
                let mut stream = pass.provider.chat(&asked.sent, asked.max_tokens).await?;
                let mut text = String::new();
                while let Some(ev) = futures_util::StreamExt::next(&mut stream).await {
                    let crate::provider::ProviderEvent::Token(t) = ev?;
                    text.push_str(&t);
                }
                Ok::<String, ProviderError>(text)
            }
            .await
        };
        pass.answered(asked, read);
        pass.replay();
    }
}

/// ONE CALL FORM PER CONTEXT (owner, 2026-12-03): a mapped model is sent only its own
/// dialect, an unmapped one only our JSON; anything else fails the pass. `Some(detail)` when
/// a message breaks it (`unread` rows are skipped): a mapped context holding a call of ours outside code, or an unmapped
/// one whose system block or assistant rows hold a native call block.
pub(crate) fn mixed_forms(
    decl: &super::Decl,
    messages: &[Value],
    unread: &[bool],
) -> Option<String> {
    let d = decl.dialect;
    for (i, m) in messages.iter().enumerate() {
        // a kept failed attempt is the model's own mistake, already answered by its re-ask;
        // another sender's text is plain text, never read as a call (#1243)
        if unread.get(i).copied().unwrap_or(false) {
            continue;
        }
        let Some(text) = m.get("content").and_then(Value::as_str) else {
            continue;
        };
        let role = m.get("role").and_then(Value::as_str).unwrap_or("?");
        let text = if role == "user" {
            super::stored::before_replies(text)
        } else {
            text
        };
        let parts = d.read(text);
        let shown = |p: &Part| -> String { text[p.start..p.end].chars().take(80).collect() };
        if d.rows_are_its_text {
            if !matches!(role, "system" | "assistant") {
                continue;
            }
            let foreign = parts.iter().find_map(|p| match p.what {
                What::Foreign(Foreign::Form | Foreign::Wrapper, _) => Some(shown(p)),
                _ => p.within.map(|(s, e)| text[s..e].to_string()),
            });
            if let Some(o) = foreign {
                return Some(
                    crate::REFUSALS
                        .render("pass.native_block", &[("o", &o), ("i", &i.to_string())]),
                );
            }
            continue;
        }
        let ours = parts
            .iter()
            .find(|p| matches!(&p.what, What::Foreign(Foreign::Ours, calls) if !calls.is_empty()));
        if let Some(p) = ours {
            return Some(crate::REFUSALS.render(
                "pass.our_form",
                &[
                    ("id", &d.id.to_string()),
                    ("i", &i.to_string()),
                    ("role", &role.to_string()),
                    ("shown", &shown(p)),
                ],
            ));
        }
    }
    None
}
