//! THE MODEL ID OF A PASS (#766): the first source that names one. The dialect of its
//! calls is then chosen from it ([`crate::dialect::for_model`]).

use std::future::Future;
use std::sync::Arc;

use fantastic_kernel::{AgentId, Item, Kernel};
use serde_json::{json, Map, Value};

use crate::state::BackendState;

// ── the model id of a pass ───────────────────────────────────────────────────

/// The record's `(provider_id, model)` pair the model id was last resolved for, and the
/// provider's `models` default for it: `None` until answered, then the answer
/// (`Some(None)`: answered, no default). An ask that got no answer is not kept, so the
/// next pass asks again. Kept in [`BackendState::model_key`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ModelKey {
    /// `(provider_id, model)` as the record has them, empty when absent.
    pub(crate) pair: (String, String),
    /// The `models` answer's `default`, once answered for this pair.
    pub(crate) models_default: Option<Option<String>>,
}

/// Keep the model a provider named (a pass's reply, a `capabilities` answer) as
/// [`BackendState::model_seen`]. An empty name is none.
pub(crate) fn note_seen(state: &BackendState, model: &str) {
    if !model.is_empty() {
        *state.model_seen.lock().expect("model_seen poisoned") = Some(model.to_string());
    }
}

/// The first non-empty source, in the order of 1.3: the record's `model`, the model the
/// provider last named, the provider's `models` default, the newest assistant row's
/// `attributes.model`.
pub(crate) fn first_set(sources: [Option<&str>; 4]) -> Option<&str> {
    sources.into_iter().flatten().find(|s| !s.is_empty())
}

/// THE MODEL ID OF THE CHAT'S NEXT PASS, as a STEP (#795; [`begin`] then [`answered`]):
/// the provider named by the record's `provider_id` is asked `models` (a call, whose
/// settle is the next step) only when nothing earlier names a model, and the newest
/// assistant row of `rows` — the history the pass read — only when nothing else does.
pub(crate) async fn model_of<R, F, Fut>(
    kernel: &Arc<Kernel>,
    meta: &Map<String, Value>,
    state: &Arc<BackendState>,
    rows: Vec<Value>,
    rec: R,
    next: F,
) where
    R: Send + 'static,
    F: FnOnce(R, Option<String>) -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let newest = move || newest_model_in(&rows);
    match begin(meta, state, newest) {
        Begun::Is(m) => next(rec, m).await,
        Begun::Ask { provider, newest } => {
            let item = Item::new(AgentId::from(provider.as_str()), json!({"type": "models"}));
            let st = Arc::clone(state);
            crate::steps::call(kernel, item, rec, move |rec, out| async move {
                next(rec, answered(&st, models_answer(&out), newest)).await;
            })
            .await;
        }
    }
}

/// Where [`begin`] got to: the model id (or none), or the provider to ask `models` first,
/// with the newest row's reader for after.
pub(crate) enum Begun<N> {
    /// Known now.
    Is(Option<String>),
    /// The provider's `models` default is asked first ([`answered`]).
    Ask { provider: String, newest: N },
}

/// The model id of the chat's next pass, first that is set: the record's `model`; the
/// model the provider last named (`model_seen`); the provider's `models` default, asked
/// once per `(provider_id, model)` pair, and only when the record names a provider (no
/// answer — not delivered, not completed, or a transport refusal — is not kept, and the
/// next pass asks again; an answer, a refusal or one with no default included, is kept
/// for the pair); the newest assistant row's model, read through `newest`. `None`: no
/// source names one, and the pass is of the [`super::DEFAULT`] type.
///
/// When the record's pair differs from the one last resolved, what the provider named
/// before was for another provider or model: `model_seen` is cleared.
pub(crate) fn begin<N: FnOnce() -> Option<String>>(
    meta: &Map<String, Value>,
    state: &BackendState,
    newest: N,
) -> Begun<N> {
    let field = |k: &str| {
        meta.get(k)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let record = field("model");
    let provider = field(crate::remote_provider::PROVIDER_FIELD);
    let pair = (
        provider.clone().unwrap_or_default(),
        record.clone().unwrap_or_default(),
    );
    {
        let mut key = state.model_key.lock().expect("model_key poisoned");
        if key.as_ref().map(|k| &k.pair) != Some(&pair) {
            if key.is_some() {
                *state.model_seen.lock().expect("model_seen poisoned") = None;
            }
            *key = Some(ModelKey {
                pair,
                models_default: None,
            });
        }
    }
    let seen = state
        .model_seen
        .lock()
        .expect("model_seen poisoned")
        .clone();
    if let Some(m) = first_set([record.as_deref(), seen.as_deref(), None, None]) {
        return Begun::Is(Some(m.to_string()));
    }
    let asked = state
        .model_key
        .lock()
        .expect("model_key poisoned")
        .as_ref()
        .and_then(|k| k.models_default.clone());
    match (asked, provider) {
        (Some(d), _) => Begun::Is(after_default(d.as_deref(), newest)),
        (None, Some(provider)) => Begun::Ask { provider, newest },
        (None, None) => Begun::Is(after_default(None, newest)),
    }
}

/// The provider's `models` answer came (`None`: no answer): an answer is kept for the
/// pair, and the model id is the default it names, else the newest row's.
pub(crate) fn answered<N: FnOnce() -> Option<String>>(
    state: &BackendState,
    answer: Option<Option<String>>,
    newest: N,
) -> Option<String> {
    let default = match answer {
        Some(d) => {
            if let Some(k) = state.model_key.lock().expect("model_key poisoned").as_mut() {
                k.models_default = Some(d.clone());
            }
            d
        }
        // no answer (the provider is not up yet, the call failed): kept as nothing, so
        // a later pass asks again
        None => None,
    };
    after_default(default.as_deref(), newest)
}

/// The `models` default when it names one, else the newest row's model.
fn after_default<N: FnOnce() -> Option<String>>(default: Option<&str>, newest: N) -> Option<String> {
    if let Some(m) = first_set([None, None, default, None]) {
        return Some(m.to_string());
    }
    let row = newest();
    first_set([None, None, None, row.as_deref()]).map(str::to_string)
}

/// TESTS: [`begin`] and [`answered`] in one, `ask` answering the `models` call.
#[cfg(test)]
pub(crate) fn model_of_with<A, N>(
    meta: &Map<String, Value>,
    state: &BackendState,
    ask: A,
    newest: N,
) -> Option<String>
where
    A: FnOnce(String) -> Option<Option<String>>,
    N: FnOnce() -> Option<String>,
{
    match begin(meta, state, newest) {
        Begun::Is(m) => m,
        Begun::Ask { provider, newest } => answered(state, ask(provider), newest),
    }
}

/// The `default` of a `models` answer: none when the answer is a refusal (it has an
/// `error`) or names no default.
pub(crate) fn default_in(answer: &Value) -> Option<String> {
    if answer.get("error").is_some() {
        return None;
    }
    answer
        .get("default")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// A `models` call's settle as the model's source reads it: `None` when no answer came
/// (not completed, or a `transport_error` refusal); else the answer's `default`, none
/// when it refuses another way or names none.
fn models_answer(out: &fantastic_kernel::Outcome) -> Option<Option<String>> {
    if out.status != fantastic_kernel::Status::Completed
        || out.result.get("reason").and_then(Value::as_str)
            == Some(fantastic_kernel::refusal::TRANSPORT_ERROR)
    {
        return None;
    }
    Some(default_in(&out.result))
}

/// The `attributes.model` of the newest assistant row among `rows`.
pub(crate) fn newest_model_in(rows: &[Value]) -> Option<String> {
    rows.iter()
        .rev()
        .find(|r| r.get("role").and_then(Value::as_str) == Some("assistant"))?
        .get("attributes")?
        .get("model")?
        .as_str()
        .map(str::to_string)
}
