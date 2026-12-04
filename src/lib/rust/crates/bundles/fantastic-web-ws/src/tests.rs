//! Unit tests for this bundle crate.

use super::*;
use fantastic_kernel::Agent;

/// A kernel holding one `web_ws` leg "ws" with the given record fields.
fn kernel_with_leg(meta: Value) -> Arc<Kernel> {
    let kernel = Arc::new(Kernel::new());
    fantastic_kernel::test_support::register(&kernel, Agent::new(
        AgentId::from("ws"),
        Some("web_ws.tools".into()),
        None,
        meta.as_object().cloned().unwrap_or_default(),
        std::path::PathBuf::new(),
        false,
    ));
    kernel
}

/// One payload to the leg `ws`, through the bundle's entry (the call is checked before
/// the handler runs).
async fn send(kernel: &Arc<Kernel>, payload: &Value) -> Value {
    <WebWsBundle as fantastic_kernel::Bundle>::handle_binary(
        &WebWsBundle,
        &AgentId::from("ws"),
        payload.clone(),
        None,
        kernel,
    )
    .await
    .expect("handled")
    .0
    .expect("reply")
}

/// `get_routes` declares python's one websocket spec, with NO `method`
/// key (python also carries a live `endpoint` callable, which has no wire
/// spelling).
#[tokio::test]
async fn get_routes_match_python() {
    let kernel = kernel_with_leg(json!({}));
    assert_eq!(
        ask(&kernel, "get_routes").await,
        json!({"routes": [{"kind": "websocket", "path": "/{host_id}/ws"}]})
    );
}

/// An unknown verb is refused by the leg's own entry, naming what the leg answers; the
/// raw `type` is echoed back (`null` when absent, `5`, `""`).
#[tokio::test]
async fn unknown_verb_is_unhandled_refusal() {
    let kernel = kernel_with_leg(json!({}));
    for (payload, verb) in [
        (json!({"type": "frob"}), json!("frob")),
        (json!({}), Value::Null),
        (json!({"type": 5}), json!(5)),
        (json!({"type": ""}), json!("")),
    ] {
        let reply = send(&kernel, &payload).await;
        assert_eq!(reply["reason"], json!("unhandled"), "{payload}");
        assert_eq!(reply["verb"], verb, "{payload}");
        let error = reply["error"].as_str().expect("error text");
        assert!(error.starts_with("unknown verb "), "{error}");
        assert!(
            error.contains(
                "ws answers: get_routes, inbound_call, inbound_emit, inbound_watch, \
                 inbound_state_subscribe"
            ),
            "{error}"
        );
    }
}

/// The reflect frame: no `kind`, no `mounted_on`, the leg posture from `describe`.
#[tokio::test]
async fn reflect_keys_match_python() {
    let kernel = kernel_with_leg(json!({}));
    let reply = ask(&kernel, "reflect").await;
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
    assert_eq!(
        obj["sentence"],
        json!(crate::MAN)
    );
}

/// The inbound verbs refuse what their declaration does not take, by name: an unknown
/// argument, a missing one, a wrongly typed one — before any handler runs.
#[tokio::test]
async fn the_inbound_verbs_are_checked_by_their_declaration() {
    let kernel = kernel_with_leg(json!({}));
    for (payload, want) in [
        (
            json!({"type": "inbound_emit", "target": "x", "payload": {}, "extra": 1}),
            "inbound_emit: unknown argument 'extra'",
        ),
        (
            json!({"type": "inbound_emit", "payload": {}}),
            "inbound_emit: missing argument 'target'",
        ),
        (
            json!({"type": "inbound_emit", "target": "x", "payload": "s"}),
            "inbound_emit: argument 'payload' must be",
        ),
        (
            json!({"type": "inbound_watch", "src": "a"}),
            "inbound_watch: missing argument 'reader'",
        ),
        (
            json!({"type": "inbound_call", "item": {"payload": {}}}),
            "inbound_call: missing argument 'item.target'",
        ),
        (
            json!({"type": "inbound_state_subscribe", "x": 1}),
            "inbound_state_subscribe: unknown argument 'x'",
        ),
    ] {
        let reply = send(&kernel, &payload).await;
        let error = reply["error"].as_str().unwrap_or_default();
        assert!(error.starts_with(want), "{payload} -> {reply}");
    }
}

/// The record declaration judges the ingress rule: a name no rule spells, a number, an
/// object, or a bad `token_env` is refused; each rule it implements is not.
#[test]
fn the_record_declaration_judges_the_ingress_rule() {
    let check = |meta: serde_json::Value| {
        fantastic_kernel::verbs::check_record(
            "update_agent",
            "web_ws",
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

async fn ask(kernel: &Arc<Kernel>, verb: &str) -> Value {
    send(kernel, &json!({"type": verb})).await
}

/// No `route` (absent or null): the leg keeps the catch-all.
#[tokio::test]
async fn a_leg_without_route_keeps_the_catch_all() {
    for meta in [json!({}), json!({"route": null})] {
        let kernel = kernel_with_leg(meta);
        assert_eq!(
            ask(&kernel, "get_routes").await,
            json!({"routes": [{"kind": "websocket", "path": "/{host_id}/ws"}]})
        );
    }
}

/// A `route` mounts only that literal.
#[tokio::test]
async fn a_route_mounts_only_its_literal() {
    let kernel = kernel_with_leg(json!({"route": "/page_ws/ws"}));
    assert_eq!(
        ask(&kernel, "get_routes").await,
        json!({"routes": [{"kind": "websocket", "path": "/page_ws/ws"}]})
    );
}

/// A `route` of the wrong type, empty, not starting with `/`, or holding `{`/`}`, is refused by the record declaration.
#[test]
fn the_record_declaration_refuses_a_route_of_the_wrong_type() {
    for bad in [json!(5), json!(true), json!(["/a"]), json!(""),
        json!("page_ws"), json!("/{host_id}/ws"), json!("/a/{x}"), json!("/a}")] {
        let mut meta = Map::new();
        meta.insert("route".into(), bad.clone());
        let refused = <WebWsBundle as fantastic_kernel::Bundle>::check_record(
            &WebWsBundle,
            "create_agent",
            &meta,
        )
        .expect_err(&format!("{bad} must be refused"));
        assert_eq!(refused["arg"], "route", "{refused}");
    }
}


/// Rule 10 (gm:75): a frame handed to a leg is sent onward AS THE LEG, so it passes or
/// fails on the leg's own lines alone. An agent that may hand frames to the leg gets no
/// more through it than the leg holds, whatever lines it holds itself.
#[tokio::test]
async fn an_inbound_frame_is_decided_only_by_the_legs_lines() {
    let mut k = Kernel::new();
    k.bundles.register(HANDLER_MODULE, WebWsBundle);
    let kernel = Arc::new(k);
    let root = Agent::new(AgentId::from("kernel"), None, None, Map::new(), std::path::PathBuf::new(), false);
    fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
    kernel.set_root(root);
    for id in ["ws", "t1", "t2", "other"] {
        fantastic_kernel::test_support::adopt(&kernel, Agent::new(
            AgentId::from(id),
            Some(HANDLER_MODULE.into()),
            Some(AgentId::from("kernel")),
            Map::new(),
            std::path::PathBuf::new(),
            false,
        ));
    }
    fantastic_kernel::test_support::grant(&kernel, "ws", "t1", json!({"call": ["get_routes"]}));
    fantastic_kernel::test_support::grant(&kernel, "other", "ws", json!({"call": ["inbound_call"]}));
    fantastic_kernel::test_support::grant(&kernel, "other", "t2", json!({"call": ["get_routes"]}));
    let frame = |target: &str| {
        fantastic_kernel::Item::new(
            AgentId::from("ws"),
            json!({"type": "inbound_call", "item": {"target": target, "payload": {"type": "get_routes"}}}),
        )
    };
    // the transport's hand-in: the onward call is the leg's
    let r = fantastic_kernel::test_support::send_settled(&kernel, vec![frame("t1")]).await.remove(0).result;
    assert!(r.get("error").is_none(), "the leg holds get_routes on t1: {r}");
    let r = fantastic_kernel::test_support::send_settled(&kernel, vec![frame("t2")]).await.remove(0).result;
    assert_eq!(r, fantastic_kernel::refusal::unknown_agent("t2"), "the leg holds nothing on t2");
    // an agent handing a frame in gets only the leg's lines, not its own
    let r = fantastic_kernel::test_support::as_agent("other", fantastic_kernel::test_support::settled(&kernel, vec![frame("t2")]))
        .await
        .remove(0)
        .result;
    assert_eq!(r, fantastic_kernel::refusal::unknown_agent("t2"), "{r}");
    let direct = fantastic_kernel::Item::new(AgentId::from("t2"), json!({"type": "get_routes"}));
    let r = fantastic_kernel::test_support::as_agent("other", fantastic_kernel::test_support::settled(&kernel, vec![direct]))
        .await
        .remove(0)
        .result;
    assert!(r.get("error").is_none(), "its own line holds on its own call: {r}");
}

/// The leg's `ingress_rule` is the door for EXTERNAL WebSocket clients only. An
/// in-kernel agent's call to the leg meets the kernel's `can` lines alone: a leg
/// sealed to the outside (or behind a password) answers a caller holding a line,
/// and a caller with no line gets the unknown answer, whatever the rule says.
#[tokio::test]
async fn the_ingress_rule_never_judges_an_in_kernel_caller() {
    for rule in [None, Some("deny_ingress"), Some("password_ingress")] {
        let mut kernel = Kernel::new();
        kernel.bundles.register("web_ws.tools", WebWsBundle);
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
            ("ws", Some("web_ws.tools".to_string()), leg),
            ("stranger", None, Map::new()),
            (
                "holder",
                None,
                json!({"can": {"ws": {"call": ["*"]}}}).as_object().cloned().unwrap(),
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
            .resolve_target("ws")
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
                        AgentId::from("ws"),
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
        let hand_in = json!({"type": "inbound_call", "item": {"target": "ws", "payload": {"type": "get_routes"}}});
        let mut payloads = vec![json!({"type": "get_routes"}), hand_in];
        payloads.push(json!({"type": "inbound_watch", "src": "holder", "reader": "stranger"}));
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
                fantastic_kernel::refusal::unknown_agent("ws"),
                "{rule:?} {payload}"
            );
        }
    }
}
