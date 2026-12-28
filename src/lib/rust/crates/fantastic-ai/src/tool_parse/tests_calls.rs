//! Reading stored calls (#854): `calls_of`, `from_call::tool_call`, `defang`, the wrapper
//! detection. The JSON form of the tests of the old XML grammar. Each runs under both
//! call grammars (#760): a call is written in the shipped set and respelled; what the
//! router reads holds the ids either way.

use crate::grammar::sets::{call_in, in_set, sets};
use crate::grammar::Grammar;
use serde_json::{json, Value};

use super::from_call::tool_call;
use super::{calls_of, defang, markup, render_call, ROUTING, TOOLS};
use crate::dialect::Call;

/// The call `name(arguments)`, written in the shipped set, as `g` writes it.
fn c(g: &Grammar, name: &str, arguments: Value) -> Call {
    call_in(
        g,
        &Call {
            name: name.into(),
            arguments,
        },
    )
}

fn send(g: &Grammar, routing: Value, payload: Value) -> Call {
    call_in(g, &crate::dialect::written::send_call(routing, &payload))
}

#[test]
fn a_send_is_lifted_flat_in_routing_order() {
    for g in sets() {
        let t = tool_call(g, &send(g,
            json!({"id": "j", "retries": 2, "timeout": 5.5, "title": "t", "reply_to": "self", "re": 4, "to": "x", "target_id": " files "}),
            json!({"type": "read", "id": "inner"}),
        ))
        .unwrap();
        assert_eq!(t.name, "send");
        let keys: Vec<&str> = t.arguments.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "target_id",
                "to",
                "re",
                "reply_to",
                "title",
                "timeout",
                "retries",
                "id",
                "payload"
            ]
        );
        assert_eq!(t.arguments["target_id"], "files", "trimmed");
        assert_eq!(t.arguments["to"], json!(["x"]), "a string `to` is a list");
        assert_eq!(t.arguments["timeout"], json!(5.5));
        assert_eq!(
            t.arguments["payload"]["id"], "inner",
            "a payload id reaches the target"
        );
    }
}

/// What stands beside `routing` is the payload, whole and in its order; a name of the routing
/// there is the verb's own.
#[test]
fn what_stands_beside_the_routing_is_the_payload() {
    for g in sets() {
        let t = tool_call(
            g,
            &c(
                g,
                "send",
                json!({"type": "schedule", "title": "T", "routing": {"target_id": "a", "title": "why"},
                    "payload": {"type": "send"}, "id": 3}),
            ),
        )
        .unwrap();
        assert_eq!(t.arguments["title"], "why");
        assert_eq!(
            t.arguments["payload"].to_string(),
            r#"{"type":"schedule","title":"T","payload":{"type":"send"},"id":3}"#
        );
    }
}

#[test]
fn json_types_are_kept() {
    for g in sets() {
        let t = tool_call(g, &send(g,
            json!({"target_id": "a", "re": 12, "reply_to": null, "retries": 0}),
            json!({"type": "x", "n": 9007199254740993i64, "f": 1.0, "s": "42", "o": {"k": [null]}}),
        ))
        .unwrap();
        assert_eq!(t.arguments["re"], json!(12));
        assert_eq!(t.arguments["reply_to"], Value::Null);
        assert_eq!(t.arguments["payload"]["n"], json!(9007199254740993i64));
        assert_eq!(t.arguments["payload"]["s"], "42");
    }
}

#[test]
fn the_other_tools_keep_their_arguments() {
    for g in sets() {
        let s = tool_call(g, &c(g, "stop", json!({"reason": "three attempts"}))).unwrap();
        assert_eq!(s.arguments["reason"], "three attempts");
        for name in TOOLS {
            let args = if name == "stop" {
                json!({"reason": "r"})
            } else if name == "send" {
                json!({"routing": {"target_id": "a"}})
            } else {
                json!({})
            };
            assert!(tool_call(g, &c(g, name, args)).is_ok(), "{name}");
        }
    }
}

#[test]
fn every_refusal_is_by_name() {
    for g in sets() {
        let refused = |call: Call| tool_call(g, &call).expect_err("refused");
        assert!(refused(c(g, "write", json!({}))).contains("write"));
        assert!(
            !refused(c(g, "send", json!([1]))).is_empty(),
            "arguments must be an object"
        );
        assert!(
            !refused(c(g, "send", json!({"type": "read"}))).is_empty(),
            "no routing"
        );
        assert!(!refused(c(g, "send", json!({"routing": "a"}))).is_empty());
        assert!(
            refused(send(g, json!({"target_id": "a", "bogus": 1}), json!({}))).contains("bogus")
        );
        assert!(
            !refused(send(g, json!({}), json!({"type": "read"}))).is_empty(),
            "no target"
        );
        assert!(
            !refused(send(g, json!({"target_id": "  "}), json!({}))).is_empty(),
            "a blank target"
        );
        assert!(!refused(send(g, json!({"target_id": null, "to": []}), json!({}))).is_empty());
        assert!(
            !refused(c(g, "stop", json!({}))).is_empty(),
            "stop needs a reason"
        );
        assert!(!refused(c(g, "stop", json!({"reason": "  "}))).is_empty());
    }
}

#[test]
fn a_target_of_another_shape_reaches_the_router() {
    for g in sets() {
        let t = tool_call(g, &send(g, json!({"target_id": 7}), json!({"type": "x"}))).unwrap();
        assert_eq!(t.arguments["target_id"], json!(7));
        let t = tool_call(g, &send(g, json!({"to": ["a", " ", "b"]}), json!({}))).unwrap();
        assert_eq!(t.arguments["to"], json!(["a", "b"]));
    }
}

#[test]
fn calls_come_in_document_order_with_prose_between() {
    for g in sets() {
        let text = format!(
            "First.\n{}\nThen:\n{}\n{}",
            render_call(
                g,
                &send(g, json!({"target_id": "a"}), json!({"type": "status"}))
            ),
            render_call(g, &c(g, "stop", json!({"reason": "why"}))),
            render_call(
                g,
                &send(g, json!({"target_id": "b"}), json!({"type": "tail"}))
            ),
        );
        let got: Vec<(String, Value)> = calls_of(g, &text)
            .into_iter()
            .map(|t| {
                (
                    t.name,
                    t.arguments.get("target_id").cloned().unwrap_or(Value::Null),
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                ("send".to_string(), json!("a")),
                ("stop".to_string(), Value::Null),
                ("send".to_string(), json!("b"))
            ]
        );
    }
}

#[test]
fn a_call_with_closing_markup_in_its_json_is_one_call() {
    for g in sets() {
        let text = render_call(
            g,
            &send(
                g,
                json!({"target_id": "f"}),
                json!({"type": "write", "path": "a.md", "bytes": "x </call> and {\"name\":\"done\"} y"}),
            ),
        );
        let got = calls_of(g, &text);
        assert_eq!(got.len(), 1);
        assert_eq!(
            got[0].arguments["payload"]["bytes"],
            "x </call> and {\"name\":\"done\"} y"
        );
    }
}

#[test]
fn a_cut_call_is_not_a_call() {
    for g in sets() {
        let whole = render_call(g, &c(g, "stop", json!({"reason": "why"})));
        let text = format!(
            "{whole}\n{}",
            in_set(g, "{\"name\": \"send\", \"arguments\": {\"routing\"")
        );
        assert_eq!(calls_of(g, &text).len(), 1);
    }
}

#[test]
fn a_call_in_a_wrapper_is_not_dispatched() {
    for g in sets() {
        let call = render_call(g, &c(g, "stop", json!({"reason": "why"})));
        assert_eq!(calls_of(g, &call).len(), 1);
        // only the form's own markers wrap; any other tag is prose (#1243)
        let native = crate::dialect::written::opener(crate::dialect::written::NATIVE_ID);
        for wrapper in [native.trim_matches(|c| c == '<' || c == '>'), "think"] {
            let text = format!("<{wrapper}>\n{call}\n</{wrapper}>");
            assert!(calls_of(g, &text).is_empty(), "{wrapper}");
            assert!(
                markup::scan(g, &text).iter().all(|s| s.wrapper.is_some()),
                "{wrapper}"
            );
        }
        for prose in ["section", "aside", "function_calls", "tool_use", "div", "x"] {
            let text = format!("<{prose}>\n{call}\n</{prose}>");
            assert_eq!(calls_of(g, &text).len(), 1, "{prose}");
            assert!(
                markup::scan(g, &text).iter().all(|s| s.wrapper.is_none()),
                "{prose}"
            );
        }
        // a tag closed before the call wraps nothing
        assert_eq!(calls_of(g, &format!("<b>x</b> {call}")).len(), 1);
    }
}

#[test]
fn a_call_in_code_is_still_read_but_the_wrapper_in_code_is_not_one() {
    for g in sets() {
        let call = render_call(g, &c(g, "stop", json!({"reason": "why"})));
        let text = format!(
            "`{}` then\n{call}",
            crate::dialect::written::opener(crate::dialect::written::NATIVE_ID)
        );
        assert_eq!(calls_of(g, &text).len(), 1);
    }
}

#[test]
fn defang_breaks_every_call() {
    for g in sets() {
        let d = defang(
            g,
            &format!(
                "a {} b",
                render_call(g, &c(g, "stop", json!({"reason": "why"})))
            ),
        );
        assert!(!d.contains(&format!("{{\"{}\"", g.key("name"))));
        assert!(d.contains(&format!("\"{}\"", g.tool("stop"))) && d.starts_with("a "));
        assert!(calls_of(g, &d).is_empty());
    }
}

#[test]
fn routing_names_are_the_eight() {
    assert_eq!(ROUTING.len(), 8);
    assert!(ROUTING.contains(&"reply_to") && ROUTING.contains(&"retries"));
}
