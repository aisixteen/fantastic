//! THE MODEL ID OF A PASS (#766): the first source that names one. The dialect of its
//! calls is then chosen from it ([`crate::dialect::for_model`]).

use serde_json::{Map, Value};

use crate::state::BackendState;

// ── the model id of a pass ───────────────────────────────────────────────────

/// The record's `(provider_id, model)` pair the model id was last resolved for. Kept in
/// [`BackendState::model_key`]: when it changes, what the provider named before was for
/// another provider or model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ModelKey {
    /// `(provider_id, model)` as the record has them, empty when absent.
    pub(crate) pair: (String, String),
}

/// Keep the model a provider named (a pass's reply, a `capabilities` answer) as
/// [`BackendState::model_seen`]. An empty name is none.
pub(crate) fn note_seen(state: &BackendState, model: &str) {
    if !model.is_empty() {
        *state.model_seen.lock().expect("model_seen poisoned") = Some(model.to_string());
    }
}

/// The first non-empty source, in order: the record's `model`, the model the provider
/// last named, the newest assistant row's `attributes.model`.
pub(crate) fn first_set(sources: [Option<&str>; 3]) -> Option<&str> {
    sources.into_iter().flatten().find(|s| !s.is_empty())
}

/// The model id of the chat's next pass, first that is set: the record's `model`; the
/// model the provider last named (`model_seen`); the newest assistant row's model, read
/// through `newest`. `None`: no source names one, and the pass fails with
/// [`super::map::PassFault::NoModel`] (nothing is asked of the provider).
///
/// When the record's pair differs from the one last resolved, what the provider named
/// before was for another provider or model: `model_seen` is cleared.
pub(crate) fn model_of<N: FnOnce() -> Option<String>>(
    meta: &Map<String, Value>,
    state: &BackendState,
    newest: N,
) -> Option<String> {
    let field = |k: &str| {
        meta.get(k)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let record = field("model");
    let provider = field(crate::remote_provider::PROVIDER_FIELD);
    let pair = (
        provider.unwrap_or_default(),
        record.clone().unwrap_or_default(),
    );
    {
        let mut key = state.model_key.lock().expect("model_key poisoned");
        if key.as_ref().map(|k| &k.pair) != Some(&pair) {
            if key.is_some() {
                *state.model_seen.lock().expect("model_seen poisoned") = None;
            }
            *key = Some(ModelKey { pair });
        }
    }
    let seen = state
        .model_seen
        .lock()
        .expect("model_seen poisoned")
        .clone();
    if let Some(m) = first_set([record.as_deref(), seen.as_deref(), None]) {
        return Some(m.to_string());
    }
    let row = newest();
    first_set([None, None, row.as_deref()]).map(str::to_string)
}

/// The `attributes.model` of the newest assistant row among `rows`.
pub(crate) fn newest_model_in<R: crate::row::AsRow>(rows: &[R]) -> Option<String> {
    crate::row::values(rows)
        .rev()
        .find(|r| r.get("role").and_then(Value::as_str) == Some("assistant"))?
        .get("attributes")?
        .get("model")?
        .as_str()
        .map(str::to_string)
}
