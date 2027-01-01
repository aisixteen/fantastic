//! SETUP INSIDE A CHAT (#1474): a while in which the chat is answered by the setup backend its
//! record names (`setup_aibackend_id`), in place of its provider. The conversation, the view and
//! the way messages come are the chat's own; `provider_id` is not touched by it.
//!
//! It begins BY ITSELF in a chat that has no `provider_id` (at its boot, else at the message it
//! gets), and BY THE CALL `setup` in any other. It ends when the backend's answer leaves nothing
//! to answer: no call, no question. A chat whose provider was set from outside meanwhile leaves
//! it at the next message that answers no question.
//!
//! Rows (in the chat's own store), read back at its boot:
//!   `{kind:"setup", provider_id, since}`  — it runs from here on; what the provider was then
//!   `{kind:"setup_end", closes:[re]}`     — it is over, and the questions it leaves with it
//!                                           (its backend hears this row, however it ended)
//!
//! While it runs, [`laid_over`] is the config every pass of the chat reads: the backend, no
//! model, the shipped call form, every row as it is stored. The record stays as it is.

use std::future::Future;
use std::sync::Arc;

use fantastic_kernel::bundle::BundleError;
use fantastic_kernel::refusal::{refusal, MISSING_ARG, UNKNOWN_AGENT};
use fantastic_kernel::{AgentId, Kernel};
use serde_json::{json, Map, Value};

use crate::helpers::{now_secs, record_meta};
use crate::memory::MemResult;
use crate::remote_provider::PROVIDER_FIELD;
use crate::state::{existing, state_for};

/// The field of a chat's record that names its setup backend.
pub const FIELD: &str = "setup_aibackend_id";
/// What answers as the model while setup runs: none does.
pub const MODEL: &str = "script";

const BEGIN: &str = "setup";
/// The kind of the row that ends it.
pub const END: &str = "setup_end";
/// The window of a chat in setup: nothing is folded away from a script.
const WINDOW: i64 = 100_000_000;

/// The message that opens a setup: the chat's own notice, which its backend reads as the start.
#[must_use]
pub fn opening() -> &'static str {
    crate::REFUSALS.text("setup.opening")
}

/// A setup that runs, as the chat's state holds it.
#[derive(Clone, Debug, Default)]
pub(crate) struct Running {
    /// When it began: a question asked since is the setup's.
    since: f64,
    /// Whether the chat had no provider then.
    bare: bool,
}

fn field<'a>(meta: &'a Map<String, Value>, k: &str) -> Option<&'a str> {
    meta.get(k)?.as_str().filter(|s| !s.is_empty())
}

fn running(kernel: &Kernel, agent_id: &AgentId) -> Option<Running> {
    let state = existing(kernel, agent_id)?;
    let r = state.setup.lock().expect("setup poisoned").clone();
    r
}

/// Whether the chat is answered by its setup backend now.
#[must_use]
pub fn runs(kernel: &Kernel, agent_id: &AgentId) -> bool {
    running(kernel, agent_id).is_some()
}

/// Whether the running setup is the first thing in the chat: none of its stored `rows` is older.
pub(crate) fn first_in(kernel: &Kernel, agent_id: &AgentId, rows: &[crate::row::Row]) -> bool {
    use crate::row::AsRow;
    let at = |r: &crate::row::Row| r.stored()["attributes"]["ts"].as_f64();
    running(kernel, agent_id).is_some_and(|s| rows.iter().all(|r| at(r) >= Some(s.since)))
}

/// Whether the chat is in setup, or boots and has not read yet whether it is.
#[must_use]
pub fn may_run(kernel: &Kernel, agent_id: &AgentId) -> bool {
    existing(kernel, agent_id).is_none_or(|s| !crate::asked::has_read(&s)) || runs(kernel, agent_id)
}

/// The chats whose records name `backend`, in id order. One whose bundle this program lacks
/// runs no setup and is left out.
#[must_use]
pub fn chats_of(kernel: &Kernel, backend: &AgentId) -> Vec<AgentId> {
    let mut out: Vec<AgentId> = kernel
        .agent_ids()
        .into_iter()
        .filter(|id| {
            let loaded = |a: Arc<fantastic_kernel::Agent>| {
                kernel.bundles.get(a.handler_module.as_deref()?).map(|_| ())
            };
            field(&record_meta(id, kernel), FIELD) == Some(backend.as_str())
                && kernel
                    .resolve_target(id.as_str())
                    .and_then(loaded)
                    .is_some()
        })
        .collect();
    out.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    out
}

/// `next` runs once the chat knows whether its setup runs: now, or as the last step of its boot.
pub async fn known<F, Fut>(agent_id: &AgentId, kernel: &Arc<Kernel>, next: F)
where
    F: FnOnce() -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    crate::asked::known(agent_id, kernel, next).await;
}

fn set(kernel: &Kernel, agent_id: &AgentId, to: Option<Running>) {
    let state = state_for(kernel, agent_id);
    *state.setup.lock().expect("setup poisoned") = to;
    // the provider is asked what it can do again: the passes between were not its own
    *state.caps_checked.lock().expect("caps_checked poisoned") = None;
}

/// The chat's config as its passes read it: `meta`, with the setup backend's laid over it while
/// setup runs.
pub(crate) fn laid_over(
    agent_id: &AgentId,
    kernel: &Kernel,
    mut meta: Map<String, Value>,
) -> Map<String, Value> {
    let Some(backend) = field(&meta, FIELD).map(String::from) else {
        return meta;
    };
    if runs(kernel, agent_id) {
        meta.insert(PROVIDER_FIELD.into(), json!(backend));
        meta.insert("model".into(), json!(MODEL));
        meta.insert("caching".into(), json!("none"));
        meta.insert("context_window".into(), json!(WINDOW));
        meta.remove(crate::dialect::CALL_FORM);
        meta.remove(crate::repeat_check::FIELD);
    }
    meta
}

/// The questions the running setup asked and holds open.
fn open(kernel: &Kernel, agent_id: &AgentId, r: &Running) -> Vec<i64> {
    crate::asked::held(kernel, agent_id)
        .iter()
        .filter(|q| q["ts"].as_f64().unwrap_or_default() >= r.since)
        .filter_map(|q| q["re"].as_i64())
        .collect()
}

/// SETUP BEGINS: its row, then the message its backend answers. `next` gets the store's word.
async fn begin<R, F, Fut>(agent_id: &AgentId, kernel: &Arc<Kernel>, rec: R, next: F)
where
    R: Send + 'static,
    F: FnOnce(R, MemResult<()>) -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let meta = record_meta(agent_id, kernel);
    let provider = field(&meta, PROVIDER_FIELD);
    let r = Running {
        since: now_secs(),
        bare: provider.is_none(),
    };
    let row = json!({"kind": BEGIN, PROVIDER_FIELD: provider, "since": r.since});
    set(kernel, agent_id, Some(r));
    let (me, k) = (agent_id.clone(), Arc::clone(kernel));
    crate::steps::append(agent_id, kernel, &[row], rec, move |rec, r| async move {
        if let Err(e) = r {
            set(&k, &me, None);
            return next(rec, Err(e)).await;
        }
        let m = crate::life::Incoming {
            text: opening().to_string(),
            client_id: me.as_str().to_string(),
            origin: me.as_str().to_string(),
            notice: true,
            attached: None,
        };
        crate::life::arrive(&k, &me, m, true, rec, move |rec, r| {
            next(rec, r.map(|_| ()))
        })
        .await;
    })
    .await;
}

/// SETUP IS OVER: the chat's own provider answers from here on, and a question it left open
/// closes. A store that refuses the row is said: the chat is in setup again at its next boot.
async fn end<R, F, Fut>(agent_id: &AgentId, kernel: &Arc<Kernel>, r: &Running, rec: R, next: F)
where
    R: Send + 'static,
    F: FnOnce(R) -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let closes = open(kernel, agent_id, r);
    set(kernel, agent_id, None);
    let row = json!({"kind": END, "closes": closes});
    let (me, k) = (agent_id.clone(), Arc::clone(kernel));
    crate::steps::append(agent_id, kernel, &[row], rec, move |rec, r| async move {
        if let Err(e) = r {
            fantastic_kernel::elog!("  [ai] {me}: the end of its setup is not stored: {}", e.0);
        }
        for re in closes {
            crate::asked::withdrawn(&me, re, &k).await;
        }
        next(rec).await;
    })
    .await;
}

/// THE IMPLICIT START: `next` runs once a chat that has a setup backend and no provider is in
/// setup; at once for every other chat.
pub(crate) async fn if_bare<R, F, Fut>(agent_id: &AgentId, kernel: &Arc<Kernel>, rec: R, next: F)
where
    R: Send + 'static,
    F: FnOnce(R) -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let meta = record_meta(agent_id, kernel);
    let there = field(&meta, FIELD).is_some_and(|b| kernel.exists(b));
    if !there || field(&meta, PROVIDER_FIELD).is_some() || runs(kernel, agent_id) {
        return next(rec).await;
    }
    let me = agent_id.clone();
    begin(agent_id, kernel, rec, move |rec, r| async move {
        if let Err(e) = r {
            fantastic_kernel::elog!("  [ai] {me}: its setup could not begin: {}", e.0);
        }
        next(rec).await;
    })
    .await;
}

/// BEFORE A MESSAGE of another sender is taken: a chat with no provider begins its setup; one
/// that got its provider from outside since then leaves it, unless the message `answers` a
/// question.
pub(crate) async fn before_message<R, F, Fut>(
    agent_id: &AgentId,
    kernel: &Arc<Kernel>,
    answers: bool,
    rec: R,
    next: F,
) where
    R: Send + 'static,
    F: FnOnce(R) -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    if field(&record_meta(agent_id, kernel), FIELD).is_none() {
        return next(rec).await;
    }
    let (me, k) = (agent_id.clone(), Arc::clone(kernel));
    // its boot reads whether setup runs: known once its questions are
    crate::asked::known(agent_id, kernel, move || async move {
        let set_outside = field(&record_meta(&me, &k), PROVIDER_FIELD).is_some();
        match running(&k, &me) {
            Some(r) if r.bare && set_outside && !answers => end(&me, &k, &r, rec, next).await,
            _ => if_bare(&me, &k, rec, next).await,
        }
    })
    .await;
}

/// Whether an answer of a person waits for the chat's next pass: its question is closed, and
/// what it asks for is still to be done.
fn answer_waits(kernel: &Kernel, agent_id: &AgentId) -> bool {
    let g = crate::grammar::Grammar::shipped();
    let state = state_for(kernel, agent_id);
    let life = state.life.lock().expect("life poisoned");
    life.unread
        .iter()
        .any(|a| crate::route::header::vouched(g, &a.text).is_some_and(|v| v.re.is_some()))
}

/// AFTER AN ANSWER is stored: a setup whose backend wrote `text` with no call in it, with no
/// question open and no answer waiting, is over.
pub(crate) async fn after_answer<R, F, Fut>(
    agent_id: &AgentId,
    kernel: &Arc<Kernel>,
    text: &str,
    rec: R,
    next: F,
) where
    R: Send + 'static,
    F: FnOnce(R) -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let over = running(kernel, agent_id).filter(|r| {
        crate::tool_parse::calls_of(crate::grammar::Grammar::shipped(), text).is_empty()
            && open(kernel, agent_id, r).is_empty()
            && !answer_waits(kernel, agent_id)
    });
    match over {
        Some(r) => end(agent_id, kernel, &r, rec, next).await,
        None => next(rec).await,
    }
}

/// `setup`: THE EXPLICIT START. What the chat is writing is stopped, as a pause stops it, and
/// its setup backend asks what to change. In setup already: the same reply, and nothing begins.
pub(crate) async fn setup(agent_id: &AgentId, kernel: &Arc<Kernel>, settle: crate::steps::Settle) {
    let meta = record_meta(agent_id, kernel);
    let Some(backend) = field(&meta, FIELD).map(String::from) else {
        let why = crate::REFUSALS.render("setup.none", &[("field", FIELD)]);
        return settle.reply(refusal(MISSING_ARG, why));
    };
    if !kernel.exists(&backend) {
        let why = crate::REFUSALS.render("setup.gone", &[("backend", &backend)]);
        return settle.reply(refusal(UNKNOWN_AGENT, why));
    }
    let reply = json!({"setup": true, "backend": backend});
    if runs(kernel, agent_id) {
        return settle.reply(reply);
    }
    let (me, k) = (agent_id.clone(), Arc::clone(kernel));
    crate::verbs::stop_by(
        agent_id,
        None,
        crate::verbs::stopper(),
        crate::life::supersede,
        kernel,
        (settle, reply),
        move |rec, _| async move {
            begin(&me, &k, rec, |(settle, reply), r| async move {
                settle.with(r.map(|()| reply).map_err(BundleError::from));
            })
            .await;
        },
    )
    .await;
}

/// AT BOOT, as a step: whether the chat was in setup when its process ended, from its last
/// setup row of this thread.
pub(crate) async fn restore<R, F, Fut>(agent_id: &AgentId, kernel: &Arc<Kernel>, rec: R, next: F)
where
    R: Send + 'static,
    F: FnOnce(R, MemResult<()>) -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    if field(&record_meta(agent_id, kernel), FIELD).is_none() {
        return next(rec, Ok(())).await;
    }
    let ask = json!({"type": "read", "from_last_kind": "clear", "kinds": [BEGIN, END],
                     "order": "desc", "limit": 1});
    let (me, k) = (agent_id.clone(), Arc::clone(kernel));
    crate::steps::rows(agent_id, kernel, ask, rec, move |rec, rows| async move {
        let r = rows.map(|rows| {
            let on = rows.first().filter(|r| r["kind"] == BEGIN);
            set(&k, &me, on.map(of_row));
        });
        next(rec, r).await;
    })
    .await;
}

fn of_row(row: &Value) -> Running {
    Running {
        since: row["since"].as_f64().unwrap_or_default(),
        bare: row[PROVIDER_FIELD].is_null(),
    }
}

/// A NEW THREAD (`context_clear`) ends the running setup with the old one: its [`END`] row, to
/// be written behind the clear.
pub(crate) fn cleared(agent_id: &AgentId, kernel: &Kernel) -> Option<Value> {
    let r = running(kernel, agent_id)?;
    Some(json!({"kind": END, "closes": open(kernel, agent_id, &r)}))
}

/// The clear is stored, with `ended` ([`cleared`]): the questions close, and a chat with no
/// provider begins again.
pub(crate) async fn again(agent_id: &AgentId, kernel: &Arc<Kernel>, ended: Option<Value>) {
    let Some(row) = ended else { return };
    set(kernel, agent_id, None);
    for re in closed_in(&row) {
        crate::asked::withdrawn(agent_id, re, kernel).await;
    }
    if_bare(agent_id, kernel, (), |()| async {}).await;
}

/// The questions the end of a setup closed: `row` is its [`END`] row.
pub(crate) fn closed_in(row: &Value) -> Vec<i64> {
    let ended = row.get("kind").and_then(Value::as_str) == Some(END);
    let closes = row
        .get("closes")
        .filter(|_| ended)
        .and_then(Value::as_array);
    closes
        .into_iter()
        .flatten()
        .filter_map(Value::as_i64)
        .collect()
}
