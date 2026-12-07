//! The model id of a pass (#766): the first source that names one. The dialect of its
//! calls is chosen from it ([`crate::dialect::for_model`]); no source: a NoModel fault.

use super::model_id::{first_set, model_of, note_seen};
use super::DEFAULT;
use fantastic_kernel::AgentId;
use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

/// The dialect id the model id `m` is read with.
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
    assert_eq!(first_set([Some("r"), Some("s"), Some("n")]), Some("r"));
    assert_eq!(first_set([None, Some("s"), Some("n")]), Some("s"));
    assert_eq!(first_set([Some(""), None, Some("n")]), Some("n"));
    assert_eq!(first_set([None, Some(""), None]), None);

    let rows = Arc::new(AtomicUsize::new(0));
    // the record's model beats everything; the rows are not read
    let st = state("order");
    note_seen(&st, "seen-model");
    let m = meta(&[("model", "record-model"), ("provider_id", "p")]);
    let got = model_of(&m, &st, newest(&rows, Some("row-model")));
    assert_eq!(got.as_deref(), Some("record-model"));
    assert_eq!(rows.load(Ordering::SeqCst), 0);

    // no record model: what the provider named beats the newest row
    let st = state("order_seen");
    let m = meta(&[("provider_id", "p")]);
    let _ = model_of(&m, &st, newest(&rows, None));
    note_seen(&st, "seen-model");
    let got = model_of(&m, &st, newest(&rows, Some("row-model")));
    assert_eq!(got.as_deref(), Some("seen-model"));
    assert_eq!(rows.load(Ordering::SeqCst), 1);

    // no other source: the newest row's model
    let st = state("order_row");
    let got = model_of(&m, &st, newest(&rows, Some("row-model")));
    assert_eq!(got.as_deref(), Some("row-model"));
    assert_eq!(rows.load(Ordering::SeqCst), 2);

    // nothing anywhere: none (the pass then fails with NoModel)
    let st = state("order_none");
    let got = model_of(&Map::new(), &st, newest(&rows, None));
    assert_eq!(got, None);

    // a changed pair forgets what the provider named before
    let st = state("order_pair");
    let a = meta(&[("provider_id", "p1")]);
    let _ = model_of(&a, &st, newest(&rows, None));
    note_seen(&st, "qwen3-8b");
    let got = model_of(&a, &st, newest(&rows, None));
    assert_eq!(got.as_deref(), Some("qwen3-8b"));
    let b = meta(&[("provider_id", "p2")]);
    let got = model_of(&b, &st, newest(&rows, None));
    assert_eq!(got, None, "model_seen was for the other provider");
    assert!(st.model_seen.lock().unwrap().is_none());
}

// NO MODEL ID, NO DIALECT
/// The view fault of a pass of provider "p" with `model`, on `st`, over a one-row
/// conversation, and the provider it would send to.
fn fault_of(
    st: &Arc<crate::state::BackendState>,
    model: Option<&str>,
) -> (Option<super::map::PassFault>, Arc<super::tests_trace::Scripted>) {
    let provider = super::tests_trace::Scripted::new("", vec![]);
    let pass = super::pass::Pass::typed_for_test(provider.clone(), Arc::clone(st), DEFAULT, model);
    let view = pass.view(&super::tests_cache::conv(&[(1, "hello")], "go"), &Map::new());
    (view.fault.clone(), provider)
}

/// A pass with no model id and a provider: the permanent fault naming the provider, and
/// nothing is sent.
#[tokio::test]
async fn a_pass_with_no_model_is_a_no_model_fault() {
    let st = state("no_model_fault");
    let m = meta(&[("provider_id", "p")]);
    let got = model_of(&m, &st, || None);
    assert_eq!(got, None);
    let (fault, provider) = fault_of(&st, got.as_deref());
    assert_eq!(fault, Some(super::map::PassFault::NoModel("p".to_string())));
    assert!(provider.asked().is_empty(), "nothing was sent");
    // the text names the provider and the action a user can take
    let text = super::texts::FAULT_NO_MODEL.replace("{provider}", "p");
    assert!(text.contains("`p`") && text.contains("Set `model`"), "{text}");
    assert!(!text.ends_with('.'), "the wrapper adds the stop: {text}");
}

/// A mapped model gets its own form, an unmapped one gets JSON: neither is a fault.
#[tokio::test]
async fn a_known_model_is_no_fault() {
    let st = state("known_model_no_fault");
    for (model, dialect) in [("Qwen/Qwen3-8B", "qwen3"), ("some-unmapped-model", DEFAULT)] {
        assert_eq!(dialect_of(Some(model)), dialect, "{model}");
        let (fault, _) = fault_of(&st, Some(model));
        assert_eq!(fault, None, "{model}");
    }
}

/// A chat with no provider at all is left to the provider's own refusal, which names the
/// missing `provider_id`: no NoModel fault.
#[tokio::test]
async fn no_provider_is_left_to_its_refusal() {
    let pass = super::pass::Pass::for_test(super::tests_trace::Scripted::new("", vec![]));
    let view = pass.view(&super::tests_cache::conv(&[(1, "hello")], "go"), &Map::new());
    assert_eq!(view.fault, None);
}
