//! Unit tests for this bundle crate.

use super::*;
use fantastic_kernel::Agent;

/// A kernel holding one `web_rest` leg "rest".
fn kernel_with_leg() -> Arc<Kernel> {
    let kernel = Arc::new(Kernel::new());
    fantastic_kernel::test_support::register(
        &kernel,
        Agent::new(
            AgentId::from("rest"),
            Some("web_rest.tools".into()),
            None,
            Map::new(),
            std::path::PathBuf::new(),
            false,
        ),
    );
    kernel
}

/// One payload to the leg `rest`, through the bundle's entry (the call is checked
/// before the handler runs).
async fn send(kernel: &Arc<Kernel>, payload: &Value) -> Value {
    <WebRestBundle as fantastic_kernel::Bundle>::handle_binary(
        &WebRestBundle,
        &AgentId::from("rest"),
        Arc::new(payload.clone()),
        None,
        kernel,
    )
    .await
    .expect("handled")
    .0
    .expect("reply")
}

/// `get_routes` declares three specs: `{kind:"http", method,
/// path}`.
#[test]
fn get_routes_declare_the_http_specs() {
    let got = get_routes(&AgentId::from("rest"));
    assert_eq!(
        got,
        json!({"routes": [
            {"kind": "http", "method": "POST", "path": "/rest/{target_id}"},
            {"kind": "http", "method": "GET", "path": "/rest/_reflect"},
            {"kind": "http", "method": "GET", "path": "/rest/_reflect/{target_id}"},
        ]})
    );
}

/// An unknown verb is refused by the leg's own entry, naming what the leg answers; the
/// raw `type` is echoed back (`null` when absent, `5`, `""`). A REST leg carries calls
/// only: the other inbound verbs are not its verbs.
#[tokio::test]
async fn unknown_verb_is_unhandled_refusal() {
    let kernel = kernel_with_leg();
    for (payload, verb) in [
        (json!({"type": "frob"}), json!("frob")),
        (json!({"type": "inbound_emit"}), json!("inbound_emit")),
        (json!({}), Value::Null),
        (json!({"type": 5}), json!(5)),
        (json!({"type": ""}), json!("")),
    ] {
        let reply = send(&kernel, &payload).await;
        assert_eq!(reply["reason"], json!("unhandled"), "{payload}");
        assert_eq!(reply["verb"], verb, "{payload}");
        let error = reply["error"].as_str().expect("error text");
        assert!(
            error.starts_with("unknown verb ")
                && error.contains("rest answers: get_routes, inbound_call"),
            "{error}"
        );
    }
}

/// `inbound_call` is checked by its declaration: the item's `target` and `payload` are
/// required, an unknown argument is refused by name.
#[tokio::test]
async fn inbound_call_is_checked_by_its_declaration() {
    let kernel = kernel_with_leg();
    for (payload, want) in [
        (
            json!({"type": "inbound_call"}),
            "inbound_call: missing argument 'item'",
        ),
        (
            json!({"type": "inbound_call", "item": {"target": "x"}}),
            "inbound_call: missing argument 'item.payload'",
        ),
        (
            json!({"type": "inbound_call", "item": {"target": "x", "payload": {}}, "extra": 1}),
            "inbound_call: unknown argument 'extra'",
        ),
    ] {
        let reply = send(&kernel, &payload).await;
        let error = reply["error"].as_str().unwrap_or_default();
        assert!(error.starts_with(want), "{payload} -> {reply}");
    }
}

/// The reflect frame: identity, sentence and the leg posture from `describe`.
#[tokio::test]
async fn reflect_frame_keys_are_exact() {
    let kernel = kernel_with_leg();
    let reply = send(&kernel, &json!({"type": "reflect"})).await;
    let obj = reply.as_object().expect("object");
    let keys: Vec<&str> = obj.keys().map(String::as_str).collect();
    assert_eq!(keys, vec!["id", "sentence",]);
}

/// Every argument, given as text, is read as the type it is declared; a wrong one is
/// refused by its path.
#[test]
fn every_declared_argument_reads_from_text_and_refuses_by_its_path() {
    use fantastic_kernel::test_support::arguments::{unread, unrefused};
    let wrong = [
        unread(&crate::WebRestBundle),
        unrefused(&crate::WebRestBundle),
    ]
    .concat();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
