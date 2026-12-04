//! Unit tests for this bundle crate.

use super::*;
use fantastic_kernel::Agent;

/// A kernel holding one `web_rest` leg "rest".
fn kernel_with_leg() -> Arc<Kernel> {
    let kernel = Arc::new(Kernel::new());
    fantastic_kernel::test_support::register(&kernel, Agent::new(
        AgentId::from("rest"),
        Some("web_rest.tools".into()),
        None,
        Map::new(),
        std::path::PathBuf::new(),
        false,
    ));
    kernel
}

/// One payload to the leg `rest`, through the bundle's entry (the call is checked
/// before the handler runs).
async fn send(kernel: &Arc<Kernel>, payload: &Value) -> Value {
    <WebRestBundle as fantastic_kernel::Bundle>::handle_binary(
        &WebRestBundle,
        &AgentId::from("rest"),
        payload.clone(),
        None,
        kernel,
    )
    .await
    .expect("handled")
    .0
    .expect("reply")
}

/// `get_routes` declares python's three specs: `{kind:"http", method,
/// path}` (python also carries a live `endpoint` callable, which has no wire
/// spelling).
#[test]
fn get_routes_match_python() {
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
            error.starts_with("unknown verb ") && error.contains("rest answers: get_routes, inbound_call"),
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
async fn reflect_keys_match_python() {
    let kernel = kernel_with_leg();
    let reply = send(&kernel, &json!({"type": "reflect"})).await;
    let obj = reply.as_object().expect("object");
    let keys: Vec<&str> = obj.keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        vec![
            "id",
            "sentence",
            "ingress_rule",
            "egress_rule",
        ]
    );
}

/// The record declaration judges the ingress rule: a name no rule spells, a number, an
/// object, or a bad `token_env` is refused; each rule it implements is not.
#[test]
fn the_record_declaration_judges_the_ingress_rule() {
    let check = |meta: serde_json::Value| {
        fantastic_kernel::verbs::check_record(
            "update_agent",
            "web_rest",
            meta.as_object().unwrap(),
            &fantastic_kernel::declared::record::RECORD,
            &crate::record::RECORD,
        )
    };
    for bad in [
        json!({"ingress_rule": "open_sesame"}),
        json!({"ingress_rule": 7}),
        json!({"ingress_rule": {"type": "password_ingress", "env": "X"}}),
        json!({"token_env": 7}),
    ] {
        let r = check(bad.clone()).expect_err("refused");
        assert_eq!(r["reason"], "bad_arg", "{bad}: {r}");
    }
    for ok in ["allow_all_ingress", "deny_ingress", "password_ingress"] {
        assert!(check(json!({"ingress_rule": ok})).is_ok(), "{ok}");
    }
}

/// The leg's `ingress_rule` is the door for EXTERNAL HTTP clients only. An
/// in-kernel agent's call to the leg meets the kernel's `can` lines alone: a leg
/// sealed to the outside (or behind a password) answers a caller holding a line,
/// and a caller with no line gets the unknown answer, whatever the rule says.
#[tokio::test]
async fn the_ingress_rule_never_judges_an_in_kernel_caller() {
    for rule in [None, Some("deny_ingress"), Some("password_ingress")] {
        let mut kernel = Kernel::new();
        kernel.bundles.register("web_rest.tools", WebRestBundle);
        let kernel = Arc::new(kernel);
        let root = Agent::new(
            AgentId::from("kernel_state"),
            None,
            None,
            Map::new(),
            std::path::PathBuf::new(),
            false,
        );
        fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
        kernel.set_root(root);
        let mut leg = Map::new();
        if let Some(r) = rule {
            leg.insert("ingress_rule".into(), json!(r));
        }
        let agents = vec![
            ("rest", Some("web_rest.tools".to_string()), leg),
            ("stranger", None, Map::new()),
            (
                "holder",
                None,
                json!({"can": {"rest": {"call": ["*"]}}}).as_object().cloned().unwrap(),
            ),
        ];
        for (id, hm, meta) in agents {
            fantastic_kernel::test_support::register(
                &kernel,
                Agent::new(
                    AgentId::from(id),
                    hm,
                    Some(AgentId::from("kernel_state")),
                    meta,
                    std::path::PathBuf::new(),
                    false,
                ),
            );
        }
        // the rule under test is really on the leg's record
        let stored = kernel
            .resolve_target("rest")
            .expect("the leg")
            .record()
            .meta
            .get("ingress_rule")
            .and_then(|v| v.as_str().map(str::to_string));
        assert_eq!(stored.as_deref(), rule, "the leg carries the rule under test");
        let ask = |who: &'static str, payload: Value| {
            let kernel = Arc::clone(&kernel);
            async move {
                fantastic_kernel::test_support::as_agent(
                    AgentId::from(who),
                    fantastic_kernel::test_support::send_settled(&kernel, vec![fantastic_kernel::Item::new(
                        AgentId::from("rest"),
                        payload,
                    )]),
                )
                .await
                .remove(0)
                .result
            }
        };
        // every verb the transport reaches the leg by: a caller holding a line is
        // answered whatever the rule, a caller without one gets the unknown answer
        let hand_in = json!({"type": "inbound_call", "item": {"target": "rest", "payload": {"type": "get_routes"}}});
        let payloads = vec![json!({"type": "get_routes"}), hand_in];
        for payload in payloads {
            let held = ask("holder", payload.clone()).await;
            let said = held.to_string();
            assert!(!said.contains("sealed by policy"), "{rule:?} {payload}: {held}");
            if payload["type"] != "inbound_watch" {
                assert!(
                    held.get("error").is_none(),
                    "{rule:?} {payload}: {held}"
                );
            }
            assert_eq!(
                ask("stranger", payload.clone()).await,
                fantastic_kernel::refusal::unknown_agent("rest"),
                "{rule:?} {payload}"
            );
        }
    }
}
