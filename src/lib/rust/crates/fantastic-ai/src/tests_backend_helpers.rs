//! The small public helpers every provider backend builds on, called here as the
//! backends call them: a required record field, the reason of a failed endpoint read,
//! the effort levels, the two channels of an OpenAI-style stream, a priced usage, the
//! counts of a deleted provider, and the split of a metered backend's verbs.

use fantastic_kernel::Kernel;
use serde_json::{json, Map, Value};

use crate::provider::ErrorClass;
use crate::record::Effort;

fn record(v: Value) -> Map<String, Value> {
    v.as_object().cloned().expect("a record")
}

/// A connector field the record must name is never guessed: absent, blank or not a
/// text, the pass fails naming the backend and the field, as this pass's own failure.
#[test]
fn a_required_record_field_is_never_guessed() {
    let meta = record(json!({"endpoint": "http://host/v1", "model": "  ", "window": 5}));
    assert_eq!(
        crate::helpers::required_meta(&meta, "endpoint", "vllm_backend")
            .ok()
            .as_deref(),
        Some("http://host/v1")
    );
    for key in ["model", "window", "absent"] {
        let Err(e) = crate::helpers::required_meta(&meta, key, "vllm_backend") else {
            panic!("`{key}` was guessed");
        };
        assert_eq!(
            e.message,
            format!(
                "vllm_backend: `{key}` is required on the agent record — nothing is guessed \
                 (update_agent <id> {key}=…)"
            )
        );
        assert_eq!(e.kind, "ValueError");
        assert_eq!(e.class, ErrorClass::Pass);
    }
}

/// A provider's failed read of its endpoint is named by what the status means for the
/// chain: the key or the path is permanent, the link or the load is a transport error
/// (retried), any other answer is a bad field.
#[test]
fn a_failed_endpoint_read_is_named_by_what_its_status_means() {
    for (status, want) in [
        (401, "unauthorized"),
        (403, "unauthorized"),
        (404, "not_found"),
        (408, "transport_error"),
        (429, "transport_error"),
        (500, "transport_error"),
        (503, "transport_error"),
        (400, "bad_arg"),
        (422, "bad_arg"),
    ] {
        assert_eq!(crate::provider::read_reason(status), want, "{status}");
    }
}

/// An effort above a backend's top level is sent as its top; a record with no effort,
/// or one that is none of the four levels, sends no control at all.
#[test]
fn an_effort_above_a_backends_top_level_is_its_top() {
    assert_eq!(Effort::Max.at_most(Effort::High), Effort::High);
    assert_eq!(Effort::High.at_most(Effort::High), Effort::High);
    assert_eq!(Effort::Low.at_most(Effort::High), Effort::Low);
    assert_eq!(Effort::Max.at_most(Effort::Max), Effort::Max);
    assert_eq!(
        crate::record::effort_of(&record(json!({"effort": "medium"}))),
        Some(Effort::Medium)
    );
    for meta in [
        json!({}),
        json!({"effort": null}),
        json!({"effort": "extreme"}),
        json!({"effort": 3}),
    ] {
        assert_eq!(
            crate::record::effort_of(&record(meta.clone())),
            None,
            "{meta}"
        );
    }
}

/// A stream's reasoning channel is wrapped in ONE thinking span a pass: opened at the
/// first reasoning text, closed before the first content, never per chunk; a delta with
/// no text gives nothing and opens no span.
#[test]
fn a_reasoning_channel_is_one_thinking_span_a_pass() {
    use crate::think::{decode_openai_delta, ThinkWrap};
    let g = crate::grammar::Grammar::shipped();
    let (open, close) = (g.think_open(), g.think_close());
    let mut wrap = ThinkWrap::new(g);
    assert_eq!(
        decode_openai_delta(&json!({"reasoning_content": "let me"}), &mut wrap),
        [open, "let me"]
    );
    assert_eq!(
        decode_openai_delta(&json!({"reasoning_content": " think"}), &mut wrap),
        [" think"]
    );
    assert!(wrap.is_open());
    assert_eq!(
        decode_openai_delta(&json!({"content": "42"}), &mut wrap),
        [close, "42"]
    );
    assert_eq!(
        decode_openai_delta(&json!({"content": "."}), &mut wrap),
        ["."]
    );
    assert!(!wrap.is_open());
    // both channels in one delta: the reasoning first, closed before the content
    let mut wrap = ThinkWrap::new(g);
    assert_eq!(
        decode_openai_delta(
            &json!({"reasoning_content": "r", "content": "c"}),
            &mut wrap
        ),
        [open, "r", close, "c"]
    );
    let mut wrap = ThinkWrap::new(g);
    for delta in [
        json!({}),
        json!({"role": "assistant"}),
        json!({"content": null, "reasoning_content": null}),
        json!({"content": "", "reasoning_content": ""}),
    ] {
        assert!(decode_openai_delta(&delta, &mut wrap).is_empty(), "{delta}");
        assert!(!wrap.is_open(), "{delta}");
    }
}

/// A priced usage names its total and its parts beside the counts it already holds;
/// the saving is told apart and is no part of the total.
#[test]
fn a_priced_usage_names_its_total_and_its_parts() {
    let cost = crate::prices::Cost {
        uncached: 0.5,
        cache_write: 0.25,
        cache_read: 0.125,
        output: 1.0,
        saved: 2.0,
    };
    let mut usage = record(json!({"prompt_tokens": 9}));
    cost.priced_into(&mut usage);
    assert_eq!(
        Value::Object(usage.clone()),
        json!({
            "prompt_tokens": 9, "cost_usd": 1.875, "uncached_usd": 0.5,
            "cache_write_usd": 0.25, "cache_read_usd": 0.125, "output_usd": 1.0,
            "saved_usd": 2.0,
        })
    );
    assert_eq!(
        crate::prices::Cost::from_breakdown(&Value::Object(usage)),
        Some(cost)
    );
}

/// A deleted provider's counts go with it: an agent made again under its id starts
/// from nothing, and another provider's counts stay.
#[test]
fn a_deleted_providers_counts_do_not_come_back_under_its_id() {
    let kernel = Kernel::new();
    for id in ["p", "q"] {
        let pass = crate::usage::counter(&kernel, id).for_pass(Some("m"), Some("chat".into()));
        pass.request();
        pass.add(10, 2);
    }
    assert_eq!(crate::usage::now(&kernel, "p", "x")["requests"], json!(1));
    crate::usage::forget(&kernel, "p");
    let again = crate::usage::now(&kernel, "p", "x");
    assert_eq!(again["requests"], json!(0), "{again}");
    assert_eq!(again["prompt_tokens"], json!(0), "{again}");
    assert!(
        again["by_model"].as_object().is_some_and(Map::is_empty)
            && again["by_agent"].as_object().is_some_and(Map::is_empty),
        "{again}"
    );
    assert_eq!(crate::usage::now(&kernel, "q", "x")["requests"], json!(1));
}

/// A metered backend's `usage` call is its own, with its arguments; every other verb is
/// the provider's, the same call.
#[test]
fn a_metered_backends_usage_call_is_its_own() {
    use crate::declared::metered::Call;
    use crate::declared::provider::Call as P;
    use fantastic_kernel::Parse;
    let parse = |payload: Value| match Call::parse("p", &payload, &[]) {
        Ok(call) => call,
        Err(refused) => panic!("{payload}: {refused}"),
    };
    let Err(usage) = parse(json!({"type": "usage", "reset": true})).provider() else {
        panic!("`usage` went to the provider");
    };
    assert_eq!(usage.reset, Some(true));
    for (payload, want) in [
        (json!({"type": "reflect"}), "reflect"),
        (json!({"type": "boot"}), "boot"),
        (json!({"type": "capabilities"}), "capabilities"),
        (json!({"type": "models"}), "models"),
        (
            json!({"type": "set_default_model", "model": "m2"}),
            "set_default_model m2",
        ),
        (
            json!({
                "type": "complete", "rid": "chat~1", "model": "m1",
                "messages": [{"role": "user", "content": "hi"}],
            }),
            "complete m1 1",
        ),
    ] {
        let got = match parse(payload.clone()).provider() {
            Ok(P::Reflect(_)) => "reflect".to_string(),
            Ok(P::Boot(_)) => "boot".to_string(),
            Ok(P::Capabilities(_)) => "capabilities".to_string(),
            Ok(P::Models(_)) => "models".to_string(),
            Ok(P::SetDefaultModel(a)) => format!("set_default_model {}", a.model),
            Ok(P::Complete(a)) => format!(
                "complete {} {}",
                a.model.unwrap_or_default(),
                a.messages.map_or(0, |m| m.len())
            ),
            Err(_) => "usage".to_string(),
        };
        assert_eq!(got, want, "{payload}");
    }
}
