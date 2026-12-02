//! The model id of a pass (#766, M14, M21, M22): the first source that names one. The
//! dialect of its calls is chosen from it ([`crate::dialect::for_model`]).

use super::model_id::{default_in, first_set, model_of_with, note_seen};
use super::DEFAULT;
use fantastic_kernel::AgentId;
use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

/// The dialect id the model id `m` (none: the default) is read with.
fn dialect_of(m: Option<&str>) -> &'static str {
    crate::dialect::for_model(m.unwrap_or("")).id
}

fn meta(pairs: &[(&str, &str)]) -> Map<String, Value> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_string(), json!(v)))
        .collect()
}

/// A fresh chat state of its own for one test.
fn state(tag: &str) -> Arc<crate::state::BackendState> {
    let id = AgentId::from(format!("mf_rules_{tag}").as_str());
    crate::state::drop_state(&id);
    crate::state::state_for(&id)
}

/// An `ask` that counts its calls and answers `answer`.
fn asker(
    count: &Arc<AtomicUsize>,
    answer: Option<&str>,
) -> impl FnOnce(String) -> Option<Option<String>> {
    let count = Arc::clone(count);
    let answer = answer.map(str::to_string);
    move |_provider| {
        count.fetch_add(1, Ordering::SeqCst);
        Some(answer)
    }
}

/// An `ask` that counts its calls and gets no answer (the provider is not up, the call
/// failed).
fn unanswered(
    count: &Arc<AtomicUsize>,
) -> impl FnOnce(String) -> Option<Option<String>> {
    let count = Arc::clone(count);
    move |_provider| {
        count.fetch_add(1, Ordering::SeqCst);
        None
    }
}

/// A `newest` that counts its calls and answers `answer`.
fn newest(
    count: &Arc<AtomicUsize>,
    answer: Option<&str>,
) -> impl FnOnce() -> Option<String> {
    let count = Arc::clone(count);
    let answer = answer.map(str::to_string);
    move || {
        count.fetch_add(1, Ordering::SeqCst);
        answer
    }
}

// M1
// M14
#[tokio::test]
async fn model_of_order() {
    assert_eq!(
        first_set([Some("r"), Some("s"), Some("d"), Some("n")]),
        Some("r")
    );
    assert_eq!(
        first_set([None, Some("s"), Some("d"), Some("n")]),
        Some("s")
    );
    assert_eq!(first_set([Some(""), None, Some("d"), Some("n")]), Some("d"));
    assert_eq!(first_set([None, None, None, Some("n")]), Some("n"));
    assert_eq!(first_set([None, Some(""), None, None]), None);

    let (asks, rows) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    // the record's model beats everything; nothing else is asked or read
    let st = state("order");
    note_seen(&st, "seen-model");
    let m = meta(&[("model", "record-model"), ("provider_id", "p")]);
    let got = model_of_with(
        &m,
        &st,
        asker(&asks, Some("default-model")),
        newest(&rows, Some("row-model")),
    );
    assert_eq!(got.as_deref(), Some("record-model"));
    assert_eq!(
        (asks.load(Ordering::SeqCst), rows.load(Ordering::SeqCst)),
        (0, 0)
    );

    // no record model: what the provider named beats the `models` default
    let st = state("order_seen");
    let m = meta(&[("provider_id", "p")]);
    let _ = model_of_with(&m, &st, asker(&asks, None), newest(&rows, None));
    note_seen(&st, "seen-model");
    let got = model_of_with(
        &m,
        &st,
        asker(&asks, Some("default-model")),
        newest(&rows, Some("row-model")),
    );
    assert_eq!(got.as_deref(), Some("seen-model"));

    // nothing seen: the `models` default beats the newest row
    let st = state("order_default");
    let (asks, rows) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let got = model_of_with(
        &m,
        &st,
        asker(&asks, Some("default-model")),
        newest(&rows, Some("row-model")),
    );
    assert_eq!(got.as_deref(), Some("default-model"));
    assert_eq!(
        (asks.load(Ordering::SeqCst), rows.load(Ordering::SeqCst)),
        (1, 0)
    );

    // no default: the newest row's model
    let st = state("order_row");
    let got = model_of_with(
        &m,
        &st,
        asker(&asks, None),
        newest(&rows, Some("row-model")),
    );
    assert_eq!(got.as_deref(), Some("row-model"));
    assert_eq!(rows.load(Ordering::SeqCst), 1);

    // nothing anywhere: none, so the type is the default one
    let st = state("order_none");
    let got = model_of_with(
        &Map::new(),
        &st,
        asker(&asks, Some("x")),
        newest(&rows, None),
    );
    assert_eq!(got, None);
    assert_eq!(dialect_of(got.as_deref()), DEFAULT);

    // a changed pair forgets what the provider named before
    let st = state("order_pair");
    let a = meta(&[("provider_id", "p1")]);
    let _ = model_of_with(&a, &st, asker(&asks, None), newest(&rows, None));
    note_seen(&st, "qwen3-8b");
    let got = model_of_with(&a, &st, asker(&asks, None), newest(&rows, None));
    assert_eq!(got.as_deref(), Some("qwen3-8b"));
    let b = meta(&[("provider_id", "p2")]);
    let got = model_of_with(&b, &st, asker(&asks, None), newest(&rows, None));
    assert_eq!(got, None, "model_seen was for the other provider");
    assert!(st.model_seen.lock().unwrap().is_none());
}

// M20
// M21
#[tokio::test]
async fn models_default_before_first_pass() {
    let st = state("models_default");
    let (asks, rows) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let m = meta(&[("provider_id", "p")]);
    let got = model_of_with(
        &m,
        &st,
        asker(&asks, Some("Qwen/Qwen3-8B")),
        newest(&rows, None),
    );
    assert_eq!(got.as_deref(), Some("Qwen/Qwen3-8B"));
    assert_eq!(dialect_of(got.as_deref()), "qwen3");
    // asked once per pair: the next pass keeps the answer
    let got = model_of_with(&m, &st, asker(&asks, Some("other")), newest(&rows, None));
    assert_eq!(got.as_deref(), Some("Qwen/Qwen3-8B"));
    assert_eq!(asks.load(Ordering::SeqCst), 1);
    // another pair is asked again
    let m2 = meta(&[("provider_id", "p2")]);
    let got = model_of_with(
        &m2,
        &st,
        asker(&asks, Some("llama-3.1-8b")),
        newest(&rows, None),
    );
    assert_eq!(got.as_deref(), Some("llama-3.1-8b"));
    assert_eq!(asks.load(Ordering::SeqCst), 2);
    assert_eq!(rows.load(Ordering::SeqCst), 0);
    // a record with no provider asks nobody
    let st = state("models_no_provider");
    let got = model_of_with(
        &Map::new(),
        &st,
        asker(&asks, Some("x")),
        newest(&rows, None),
    );
    assert_eq!(got, None);
    assert_eq!(asks.load(Ordering::SeqCst), 2);
}

// M22
#[tokio::test]
async fn models_unanswered_is_default() {
    // what counts as no default in an answer
    assert_eq!(
        default_in(&json!({"models": ["a"], "default": "a"})).as_deref(),
        Some("a")
    );
    assert_eq!(
        default_in(&json!({"error": "refused", "default": "a"})),
        None
    );
    assert_eq!(default_in(&json!({"models": [], "default": null})), None);
    assert_eq!(default_in(&json!({"models": []})), None);
    assert_eq!(default_in(&json!({"models": [], "default": ""})), None);
    assert_eq!(default_in(&json!({"models": [], "default": 7})), None);
    // answered with no default (a refusal, none named): the pass runs as default, and
    // the answer is kept for the pair, so the ask is not repeated
    let st = state("models_unanswered");
    let (asks, rows) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let m = meta(&[("provider_id", "p")]);
    for _ in 0..3 {
        let got = model_of_with(&m, &st, asker(&asks, None), newest(&rows, None));
        assert_eq!(got, None);
        assert_eq!(dialect_of(got.as_deref()), DEFAULT);
    }
    assert_eq!(asks.load(Ordering::SeqCst), 1);
    // no answer at all (the provider not up yet, the call failed): that pass runs as
    // default with one ask; nothing is kept, so the next pass asks again and its type
    // follows the answer
    let st = state("models_no_answer_then_answer");
    let asks = Arc::new(AtomicUsize::new(0));
    let got = model_of_with(&m, &st, unanswered(&asks), newest(&rows, None));
    assert_eq!(got, None);
    assert_eq!(dialect_of(got.as_deref()), DEFAULT);
    assert_eq!(asks.load(Ordering::SeqCst), 1);
    let got = model_of_with(&m, &st, unanswered(&asks), newest(&rows, None));
    assert_eq!(got, None);
    assert_eq!(asks.load(Ordering::SeqCst), 2);
    let got = model_of_with(
        &m,
        &st,
        asker(&asks, Some("Qwen/Qwen3-8B")),
        newest(&rows, None),
    );
    assert_eq!(got.as_deref(), Some("Qwen/Qwen3-8B"));
    assert_eq!(dialect_of(got.as_deref()), "qwen3");
    assert_eq!(asks.load(Ordering::SeqCst), 3);
    // the answer is now kept
    let got = model_of_with(&m, &st, unanswered(&asks), newest(&rows, None));
    assert_eq!(got.as_deref(), Some("Qwen/Qwen3-8B"));
    assert_eq!(asks.load(Ordering::SeqCst), 3);
}
