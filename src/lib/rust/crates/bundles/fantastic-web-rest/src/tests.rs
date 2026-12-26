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

/// `get_routes` through the leg's entry bakes the leg's OWN id into every path, so two
/// REST legs under one web host mount apart.
#[tokio::test]
async fn each_leg_mounts_its_routes_under_its_own_id() {
    let kernel = kernel_with_leg();
    let reply = send(&kernel, &json!({"type": "get_routes"})).await;
    assert_eq!(reply, get_routes(&AgentId::from("rest")));
    let other = get_routes(&AgentId::from("rest_b"));
    let paths = |v: &Value| -> Vec<String> {
        v["routes"]
            .as_array()
            .expect("routes")
            .iter()
            .map(|r| r["path"].as_str().expect("a path").to_string())
            .collect()
    };
    assert!(
        paths(&reply).iter().all(|p| p.starts_with("/rest/")),
        "{reply}"
    );
    assert!(
        paths(&other).iter().all(|p| !paths(&reply).contains(p)),
        "{other}"
    );
}

/// A kernel whose root holds the REST leg `rest` and the agents `t1`, `t2` and `other`,
/// every one answered by this bundle (so each answers `get_routes` with its own id).
fn kernel_with_targets() -> Arc<Kernel> {
    let mut k = Kernel::new();
    k.bundles.register(HANDLER_MODULE, WebRestBundle);
    let kernel = Arc::new(k);
    let root = Agent::new(
        AgentId::from("kernel"),
        None,
        None,
        Map::new(),
        std::path::PathBuf::new(),
        false,
    );
    fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
    kernel.set_root(root);
    for id in ["rest", "t1", "t2", "other"] {
        fantastic_kernel::test_support::adopt(
            &kernel,
            Agent::new(
                AgentId::from(id),
                Some(HANDLER_MODULE.into()),
                Some(AgentId::from("kernel")),
                Map::new(),
                std::path::PathBuf::new(),
                false,
            ),
        );
    }
    kernel
}

/// The hand-in of one admitted REST call to the leg `rest`.
fn rest_call(target: &str) -> fantastic_kernel::Item {
    fantastic_kernel::Item::new(
        AgentId::from("rest"),
        json!({"type": "inbound_call", "item": {"target": target, "payload": {"type": "get_routes"}}}),
    )
}

/// A REST call is sent onward AS THE LEG: the caller gets the target's own reply when
/// the leg holds the line, and the unknown answer when it does not. An agent that may
/// hand a call to the leg gets no more through it than the leg holds, whatever lines
/// it holds itself.
#[tokio::test]
async fn a_rest_call_is_decided_only_by_the_legs_lines() {
    let kernel = kernel_with_targets();
    fantastic_kernel::test_support::grant(&kernel, "rest", "t1", json!({"call": ["get_routes"]}));
    fantastic_kernel::test_support::grant(
        &kernel,
        "other",
        "rest",
        json!({"call": ["inbound_call"]}),
    );
    fantastic_kernel::test_support::grant(&kernel, "other", "t2", json!({"call": ["get_routes"]}));
    // the transport's hand-in: the onward call is the leg's, and its reply is t1's own
    let r = fantastic_kernel::test_support::send_settled(&kernel, vec![rest_call("t1")])
        .await
        .remove(0)
        .result;
    assert_eq!(r, get_routes(&AgentId::from("t1")), "{r}");
    // the leg holds nothing on t2
    let r = fantastic_kernel::test_support::send_settled(&kernel, vec![rest_call("t2")])
        .await
        .remove(0)
        .result;
    assert_eq!(
        r,
        fantastic_kernel::test_support::unknown_to(&kernel, "rest", "t2"),
        "{r}"
    );
    // an agent handing a call in gets only the leg's lines, not its own
    let r = fantastic_kernel::test_support::as_agent(
        "other",
        fantastic_kernel::test_support::settled(&kernel, vec![rest_call("t2")]),
    )
    .await
    .remove(0)
    .result;
    assert_eq!(
        r,
        fantastic_kernel::test_support::unknown_to(&kernel, "rest", "t2"),
        "{r}"
    );
}

/// A refused onward call settles the leg's own call as errored, and an answered one as
/// completed: what the HTTP server turns into the response's status.
#[tokio::test]
async fn the_legs_call_ends_as_its_onward_call_ended() {
    let kernel = kernel_with_targets();
    fantastic_kernel::test_support::grant(&kernel, "rest", "t1", json!({"call": ["get_routes"]}));
    let ok = fantastic_kernel::test_support::send_settled(&kernel, vec![rest_call("t1")])
        .await
        .remove(0);
    assert_eq!(
        ok.status,
        fantastic_kernel::Status::Completed,
        "{}",
        ok.result
    );
    let refused = fantastic_kernel::test_support::send_settled(&kernel, vec![rest_call("t2")])
        .await
        .remove(0);
    assert_eq!(
        refused.status,
        fantastic_kernel::Status::Errored,
        "{}",
        refused.result
    );
    // a target that does not exist is the same unknown answer, errored
    let gone = fantastic_kernel::test_support::send_settled(&kernel, vec![rest_call("nobody")])
        .await
        .remove(0);
    assert_eq!(
        gone.status,
        fantastic_kernel::Status::Errored,
        "{}",
        gone.result
    );
    assert_eq!(
        gone.result,
        fantastic_kernel::test_support::unknown_to(&kernel, "rest", "nobody"),
        "{}",
        gone.result
    );
}
