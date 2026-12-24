//! TOKEN ACCOUNTING, chat-side (#766, spec 1.7): one counter for both pass modes.
//!
//! Every model request (a pass attempt, a task pass) clears the provider's counts before
//! it and reads the endpoint's report after its stream ended ([`crate::model_format::pass`]).
//! [`Counts::of`] takes four disjoint counts from that report: `prompt` (prompt tokens
//! the cache neither served nor wrote, saturating), `completion`, `cache_read`,
//! `cache_write`. A request with no report adds nothing: no estimate ever enters here. A
//! cache count no request of a sum named is absent (unknown, not 0, #1201).
//!
//! The assistant row keeps `attributes.used = {pass, running}`, each a [`Used`]:
//! - `pass.accepted`: the attempt whose answer the chat took (a model-written `stop`
//!   included); nothing in a pass the harness stopped;
//! - `pass.rejected`: every malformed attempt, the attempt a type restart discarded, all
//!   attempts of a pass the harness stopped, and the attempts of passes that stored no row;
//! - `task`: every task pass since the previous stored assistant row;
//! - `total`: the sum of the three, per count: the true spend.
//!
//! Counts with no row yet wait in RAM ([`Pending`], `BackendState.used_pending`) and land
//! on the next stored assistant row's `pass` ([`land`]); `running` is the chat's sum since
//! its first pass (`BackendState.used_running`), seeded after a restart from its newest
//! assistant row that carries it ([`seed`]). A process that dies loses what was pending.
//!
//! `attributes.window` is attempt 1's `{prompt, cache_read, cache_write}` of the sequence
//! the stored row came from: the request the view was built for ([`Window`]). The
//! calibration and the `done` status read it.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::prices::Tally;
use crate::provider::ProviderReport;
use crate::state::BackendState;

/// The sum of a cache count: unknown only when neither side names it.
fn sum(a: Option<i64>, b: Option<i64>) -> Option<i64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.saturating_add(b)),
        (a, b) => a.or(b),
    }
}

/// Four disjoint token counts of one request, or a sum of them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Counts {
    /// Prompt tokens neither served from nor written to the endpoint's cache.
    pub(crate) prompt: i64,
    /// Output tokens.
    pub(crate) completion: i64,
    /// Prompt tokens served from the endpoint's cache, when it reports them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) cache_read: Option<i64>,
    /// Prompt tokens written to the endpoint's cache, when it reports them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) cache_write: Option<i64>,
    /// The part of these counts the provider bills at its long-context prices
    /// ([`Counts::billed`]): the row's cost is made from it, no row keeps it.
    #[serde(skip)]
    pub(crate) long: Tally,
}

/// Two tallies joined, count by count.
fn joined(a: Tally, b: Tally, f: fn(i64, i64) -> i64) -> Tally {
    Tally {
        input: f(a.input, b.input),
        write_5m: f(a.write_5m, b.write_5m),
        write_1h: f(a.write_1h, b.write_1h),
        read: f(a.read, b.read),
        output: f(a.output, b.output),
    }
}

/// `a` less `b`, never below 0.
fn less(a: i64, b: i64) -> i64 {
    a.saturating_sub(b).max(0)
}

impl Counts {
    /// The counts of the request whose report this is, `None` when it holds none. A
    /// report holds counts when it names a prompt size or a cache count: those are the
    /// figures a request clears first (`clear_prompt_tokens`), so a report without them
    /// is not this request's, and its `completion_tokens` (which nothing clears) is
    /// never read for it.
    #[must_use]
    pub(crate) fn of(report: &ProviderReport) -> Option<Self> {
        let reported = report.prompt_tokens.is_some_and(|n| n > 0)
            || report.cache_read.is_some()
            || report.cache_write.is_some();
        if !reported {
            return None;
        }
        let cache_read = report.cache_read.map(|n| n.max(0));
        let cache_write = report.cache_write.map(|n| n.max(0));
        let cached = sum(cache_read, cache_write).unwrap_or(0);
        let prompt = report
            .prompt_tokens
            .unwrap_or(0)
            .saturating_sub(cached)
            .max(0);
        Some(Self {
            prompt,
            completion: report.completion_tokens.unwrap_or(0).max(0),
            cache_read,
            cache_write,
            long: Tally::default(),
        })
    }

    /// [`Self::of`] the request, all of it long when its prompt is over `long_over`, the
    /// serving provider's `long_context_tokens`.
    #[must_use]
    pub(crate) fn billed(report: &ProviderReport, long_over: Option<i64>) -> Option<Self> {
        let mut c = Self::of(report)?;
        if long_over.is_some_and(|t| report.prompt_tokens.unwrap_or(0) > t) {
            c.long = c.tally();
        }
        Some(c)
    }

    /// The counts as the prices take them.
    fn tally(&self) -> Tally {
        Tally {
            input: self.prompt,
            write_5m: self.cache_write.unwrap_or(0),
            write_1h: 0,
            read: self.cache_read.unwrap_or(0),
            output: self.completion,
        }
    }

    /// What is billed at the base prices, and what at the long-context ones.
    #[must_use]
    pub(crate) fn tallies(&self) -> (Tally, Tally) {
        (joined(self.tally(), self.long, less), self.long)
    }

    /// The sum, per count.
    #[must_use]
    pub(crate) fn plus(self, other: Self) -> Self {
        Self {
            prompt: self.prompt.saturating_add(other.prompt),
            completion: self.completion.saturating_add(other.completion),
            cache_read: sum(self.cache_read, other.cache_read),
            cache_write: sum(self.cache_write, other.cache_write),
            long: joined(self.long, other.long, i64::saturating_add),
        }
    }

    /// The difference, per count, never below 0; nothing left is no counts at all.
    #[must_use]
    pub(crate) fn minus(self, other: Self) -> Self {
        let left = Self {
            prompt: less(self.prompt, other.prompt),
            completion: less(self.completion, other.completion),
            cache_read: self
                .cache_read
                .map(|n| less(n, other.cache_read.unwrap_or(0))),
            cache_write: self
                .cache_write
                .map(|n| less(n, other.cache_write.unwrap_or(0))),
            long: joined(self.long, other.long, less),
        };
        if left.is_zero() {
            return Self::default();
        }
        left
    }

    /// Every count is 0, or unknown.
    #[must_use]
    pub(crate) fn is_zero(self) -> bool {
        let cached = sum(self.cache_read, self.cache_write).unwrap_or(0);
        self.prompt == 0 && self.completion == 0 && cached == 0
    }
}

/// The pass part of a [`Used`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct PassPart {
    /// The attempt whose answer the chat took.
    pub(crate) accepted: Counts,
    /// Every attempt thrown away.
    pub(crate) rejected: Counts,
}

/// One `pass` or `running` group: `{pass: {accepted, rejected}, task, total}`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Used {
    /// The agent's pass attempts.
    pub(crate) pass: PassPart,
    /// The harness's helper passes.
    pub(crate) task: Counts,
    /// `pass.accepted + pass.rejected + task`, per count.
    pub(crate) total: Counts,
}

impl Used {
    /// The group of these parts, its `total` their sum.
    #[must_use]
    pub(crate) fn new(accepted: Counts, rejected: Counts, task: Counts) -> Self {
        Self {
            pass: PassPart { accepted, rejected },
            task,
            total: accepted.plus(rejected).plus(task),
        }
    }

    /// The sum of two groups, part by part.
    #[must_use]
    pub(crate) fn plus(self, other: Self) -> Self {
        Self::new(
            self.pass.accepted.plus(other.pass.accepted),
            self.pass.rejected.plus(other.pass.rejected),
            self.task.plus(other.task),
        )
    }

    /// The group as a row keeps it.
    #[must_use]
    pub(crate) fn to_value(self) -> Value {
        serde_json::to_value(self).unwrap_or_else(|_| json!({}))
    }

    /// A stored group read back; its `total` is recomputed from its parts.
    #[must_use]
    pub(crate) fn from_value(v: &Value) -> Option<Self> {
        let u: Self = serde_json::from_value(v.clone()).ok()?;
        Some(Self::new(u.pass.accepted, u.pass.rejected, u.task))
    }
}

/// Attempt 1's prompt side of the sequence a stored row came from: the request the view
/// was built for. A cache count the endpoint has no such figure for is absent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Window {
    /// Prompt tokens neither served from nor written to the cache.
    pub(crate) prompt: i64,
    /// Prompt tokens served from the cache, when the endpoint reports it.
    pub(crate) cache_read: Option<i64>,
    /// Prompt tokens written to the cache, when the endpoint reports it.
    pub(crate) cache_write: Option<i64>,
}

impl Window {
    /// The window of a request's report, `None` when it holds no counts ([`Counts::of`]).
    #[must_use]
    pub(crate) fn of(report: &ProviderReport) -> Option<Self> {
        let c = Counts::of(report)?;
        Some(Self {
            prompt: c.prompt,
            cache_read: c.cache_read,
            cache_write: c.cache_write,
        })
    }

    /// The prompt the request held, all three parts: what the calibration divides and
    /// the `done` status's `prompt_tokens`.
    #[must_use]
    pub(crate) fn sum(self) -> i64 {
        self.prompt
            .saturating_add(self.cache_read.unwrap_or(0))
            .saturating_add(self.cache_write.unwrap_or(0))
    }

    /// The window as a row keeps it.
    #[must_use]
    pub(crate) fn to_value(self) -> Value {
        let mut m = Map::new();
        m.insert("prompt".into(), json!(self.prompt));
        if let Some(n) = self.cache_read {
            m.insert("cache_read".into(), json!(n));
        }
        if let Some(n) = self.cache_write {
            m.insert("cache_write".into(), json!(n));
        }
        Value::Object(m)
    }
}

/// Counts with no row yet: they land on the next stored assistant row's `pass`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Pending {
    /// Pass attempts thrown away, and the attempts of passes that stored no row.
    pub(crate) rejected: Counts,
    /// Task passes.
    pub(crate) task: Counts,
}

/// A thrown-away pass attempt's counts: they wait for the next row's `pass.rejected`.
pub(crate) fn reject(state: &BackendState, counts: Option<Counts>) {
    if let Some(c) = counts {
        let mut p = state.used_pending.lock().expect("used_pending poisoned");
        p.rejected = p.rejected.plus(c);
    }
}

/// A task pass's counts: they wait for the next row's `task`.
pub(crate) fn task(state: &BackendState, counts: Option<Counts>) {
    if let Some(c) = counts {
        let mut p = state.used_pending.lock().expect("used_pending poisoned");
        p.task = p.task.plus(c);
    }
}

/// THE ACCEPTED ATTEMPT'S COUNTS, held until its row is stored ([`land`] takes them).
/// Dropped untaken (a cancel or a store failure before the row), they go
/// to `pass.rejected` of the next row, as every attempt of a pass that stored no row.
pub(crate) struct Accepted {
    state: Arc<BackendState>,
    counts: Option<Counts>,
}

impl Accepted {
    /// The accepted attempt of `state`'s pass, with its counts.
    #[must_use]
    pub(crate) fn hold(state: &Arc<BackendState>, counts: Option<Counts>) -> Self {
        Self {
            state: Arc::clone(state),
            counts,
        }
    }

    /// The counts, taken: the row is being stored.
    fn take(mut self) -> Option<Counts> {
        self.counts.take()
    }
}

impl Drop for Accepted {
    fn drop(&mut self) {
        if let Some(c) = self.counts.take() {
            if let Ok(mut p) = self.state.used_pending.lock() {
                p.rejected = p.rejected.plus(c);
            }
        }
    }
}

/// The counts one stored assistant row carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Landed {
    /// This row's pass: the accepted attempt and everything pending.
    pub(crate) pass: Used,
    /// Since the chat's first pass, this row's pass included.
    pub(crate) running: Used,
}

impl Landed {
    /// `attributes.used`.
    #[must_use]
    pub(crate) fn to_value(self) -> Value {
        json!({"pass": self.pass.to_value(), "running": self.running.to_value()})
    }
}

/// `running` seeded once per state, before the chat's first row of this process: the
/// `used.running` of the newest assistant row the chat `own` wrote that carries it, else
/// nothing yet. The cost totals likewise, from `cost.running` (#970).
pub(crate) fn seed<R: crate::row::AsRow>(state: &BackendState, own: &str, rows: &[R]) {
    {
        let mut c = state.cost_running.lock().expect("cost_running poisoned");
        if c.is_none() {
            *c = Some(crate::row_attrs::seed_cost(rows, own).unwrap_or_default());
        }
    }
    if state
        .used_running
        .lock()
        .expect("used_running poisoned")
        .is_some()
    {
        return;
    }
    let seeded = crate::row_attrs::seed_used(rows, own).unwrap_or_default();
    let mut r = state.used_running.lock().expect("used_running poisoned");
    if r.is_none() {
        *r = Some(seeded);
    }
}

/// THE COUNTS OF THE ROW BEING STORED: the accepted attempt's (none for a pass the
/// harness stopped) and everything pending. They are taken only once the row is stored
/// ([`Landing::stored`]): a row the store refused takes nothing, and the accepted
/// attempt's counts then wait in `pass.rejected` like any pass that stored no row.
#[must_use]
pub(crate) fn land(state: &Arc<BackendState>, accepted: Option<Accepted>) -> Landing {
    let accepted = accepted.and_then(Accepted::take).unwrap_or_default();
    let pending = *state.used_pending.lock().expect("used_pending poisoned");
    let pass = Used::new(accepted, pending.rejected, pending.task);
    let running = state
        .used_running
        .lock()
        .expect("used_running poisoned")
        .unwrap_or_default()
        .plus(pass);
    let cost_running = state
        .cost_running
        .lock()
        .expect("cost_running poisoned")
        .unwrap_or_default();
    Landing {
        state: Arc::clone(state),
        accepted,
        pending,
        landed: Landed { pass, running },
        cost_running,
        done: false,
    }
}

/// The counts of a row on its way to the store ([`land`]).
pub(crate) struct Landing {
    state: Arc<BackendState>,
    accepted: Counts,
    pending: Pending,
    /// What the row carries.
    pub(crate) landed: Landed,
    /// The chat's cost totals with this row's pass, once its cost is added (#970).
    pub(crate) cost_running: crate::row_attrs::Running,
    done: bool,
}

impl Landing {
    /// The row is stored: what it carries leaves `used_pending` (a task pass that ended
    /// meanwhile stays) and `running` is the row's.
    pub(crate) fn stored(mut self) {
        self.done = true;
        let mut p = self
            .state
            .used_pending
            .lock()
            .expect("used_pending poisoned");
        p.rejected = p.rejected.minus(self.pending.rejected);
        p.task = p.task.minus(self.pending.task);
        drop(p);
        *self
            .state
            .used_running
            .lock()
            .expect("used_running poisoned") = Some(self.landed.running);
        *self
            .state
            .cost_running
            .lock()
            .expect("cost_running poisoned") = Some(self.cost_running);
    }
}

impl Drop for Landing {
    fn drop(&mut self) {
        if self.done || self.accepted.is_zero() {
            return;
        }
        if let Ok(mut p) = self.state.used_pending.lock() {
            p.rejected = p.rejected.plus(self.accepted);
        }
    }
}
