//! The `json` dialect, our own form (ported from the old `default` type's R1-R10 and
//! S9-S25, #766 W3, in the JSON form of #854): every call round trips through its stored
//! text and its reader, the tool list is as `TOOLS` has it, the render is the identity on
//! a recorded history, and what is not a call (a mention, a quote, a foreign form) is
//! reported or left alone as before.

use serde_json::{json, Value};

use super::read::read;
use super::{of, DEFAULT};
use crate::dialect::{self, Call};
use crate::tool_parse::{calls_of, render_call, TOOLS};

const HISTORY: &str = include_str!("res/test/history.json");

fn call(name: &str, arguments: Value) -> Call {
    Call { name: name.into(), arguments }
}

fn send(arguments: Value) -> Call {
    call("send", arguments)
}

/// R1-R8: `calls` written as our form, with prose between them, rendered by the type
/// (the identity), read as the model's answer: nothing to report, nothing cut, the stored
/// text the answer as written, and the dispatched calls the very ones written.
fn round_trip(calls: &[Call]) {
    let text = calls
        .iter()
        .map(|c| format!("go\n{}", render_call(c)))
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(of(DEFAULT).dialect.render_text(&text), text, "the render is the identity");
    let r = read(&text, of(DEFAULT));
    assert_eq!(r.bad, None, "{text}");
    assert!(!r.open && !r.cut, "{text}");
    assert_eq!(r.text, text);
    let got = calls_of(&r.text);
    assert_eq!(got.len(), calls.len(), "{text}");
    for (g, want) in got.iter().zip(calls) {
        assert_eq!(g.name, want.name, "{text}");
    }
    // the very arguments: the call as the layer reads it back
    let (_, back) = (of(DEFAULT).dialect.parse)(&text).expect("parses");
    assert_eq!(back, calls, "{text}");
}

// R1
#[test]
fn roundtrip_routing() {
    round_trip(&[send(json!({
        "routing": {"target_id": "notes", "to": ["x", "y"], "re": 4, "reply_to": "self", "title": "write the report", "timeout": 30, "retries": 2, "id": "c1"},
        "payload": {"type": "read", "path": "a.md"},
    }))]);
}

// R2
#[test]
fn roundtrip_reply_to() {
    for reply_to in [Some(Value::Null), None, Some(json!("lead-7"))] {
        let mut routing = json!({"target_id": "notes"});
        if let Some(r) = reply_to {
            routing["reply_to"] = r;
        }
        round_trip(&[send(json!({"routing": routing, "payload": {"type": "read"}}))]);
    }
}

// R3
#[test]
fn roundtrip_bytes() {
    for body in [
        "line one\nline \"two\" with \\ and \\n\nfn f() { println!(\"{}\", 1); }\n</tool_call> </call> \"}\n",
        "no trailing newline </call>",
        "crlf\r\nlines\r\n",
        "",
        "Привіт, світе: ї й\n",
    ] {
        let c = send(json!({"routing": {"target_id": "notes"}, "payload": {"type": "write", "path": "a.md", "bytes": body}}));
        round_trip(std::slice::from_ref(&c));
        let got = calls_of(&render_call(&c));
        assert_eq!(got[0].arguments["payload"]["bytes"], json!(body));
    }
}

// R4
#[test]
fn roundtrip_odd_keys() {
    round_trip(&[send(json!({
        "routing": {"target_id": "lead|7*"},
        "payload": {"type": "update_agent", "can": {"$parent": {"call": ["send"]}}, "id": "a|b*c"},
    }))]);
}

// R5
#[test]
fn roundtrip_nested() {
    round_trip(&[send(json!({
        "routing": {"target_id": "notes"},
        "payload": {"type": "patch", "edits": [{"path": "a.py", "hunks": 2}, {"path": "b.py", "hunks": 1}], "ids": [1, 2, 3], "opts": {"deep": {"deeper": "x"}}, "empty": ""},
    }))]);
}

// R6: our form keeps every JSON type the model wrote
#[test]
fn roundtrip_scalars() {
    round_trip(&[send(json!({
        "routing": {"target_id": "notes"},
        "payload": {"type": "read", "offset": 12, "length": 1.5, "all": true, "none": null, "text": "12"},
    }))]);
}

// R7
#[test]
fn roundtrip_several_calls() {
    let a = send(json!({"routing": {"target_id": "a"}, "payload": {"type": "read"}}));
    let b = send(json!({"routing": {"target_id": "b"}, "payload": {"type": "list"}}));
    round_trip(&[a.clone(), b, a]);
}

// R8: the tools that are no `send`
#[test]
fn roundtrip_control_calls() {
    for c in [
        call("done", json!({})),
        call("inquiry_answer", json!({"answer": "yes, \"both\""})),
        call("keep", json!({"of": 12, "summary": "the plan"})),
        call("line_summary", json!({"text": "read a.md: 3 sections"})),
    ] {
        round_trip(&[c]);
    }
}

// R8: `stop` and its reason, Ukrainian and the form's own characters included
#[test]
fn roundtrip_stop() {
    for reason in [
        "the file it names does not exist",
        "файл, який він називає, не існує",
        "a \"quoted\" reason with \\ and & in it",
        "</call> and <call>{\"name\":\"done\"}</call> are text here",
    ] {
        round_trip(&[call("stop", json!({"reason": reason}))]);
    }
}

// R9: the not-a-tool refusal lists the tools as `TOOLS` has them
#[test]
fn golden_tool_list() {
    let r = read(&render_call(&call("grep", json!({}))), of(DEFAULT)).bad.expect("a refusal");
    assert!(r.contains(&format!("the tools are {}.", TOOLS.join(", "))), "{r}");
    assert_eq!(TOOLS.len(), 6);
    assert_eq!(TOOLS.last(), Some(&"stop"));
    assert!(r.contains("the tools are send, done, inquiry_answer, keep, line_summary, stop."), "{r}");
}

// R9: the render is the identity on a recorded history, and the type is registered
#[test]
fn golden_render_identity_on_history() {
    let rows: Vec<Value> = serde_json::from_str(HISTORY).expect("history.json");
    let d = of(DEFAULT);
    let mut n = 0;
    for row in &rows {
        if let Some(c) = row.get("content").and_then(Value::as_str) {
            assert_eq!(d.dialect.render_text(c), c);
            n += 1;
        }
    }
    assert!(n > 0);
    assert_eq!(d.name(), DEFAULT);
    assert_eq!(dialect::for_model("some-unknown-model").id, DEFAULT);
}

/// What the reader says of an answer, as the first line of its report.
fn report_head(raw: &str) -> Option<String> {
    read(raw, of(DEFAULT)).bad.map(|b| b.lines().next().unwrap_or_default().to_string())
}

// S9: a model of our form that writes the hermes form wrote a foreign call
#[test]
fn hermes_form_is_foreign() {
    let hermes = "<tool_call>\n{\"name\": \"send\", \"arguments\": {\"routing\": {\"target_id\": \"notes\"}, \"payload\": {\"type\": \"read\"}}}\n</tool_call>";
    let r = report_head(hermes).expect("reported");
    assert!(r.starts_with("[malformed call — nothing ran]"), "{r}");
    assert!(calls_of(hermes).is_empty());
}

// S10: a call that is not JSON, a wrapped call, a bare JSON call: each reported, none runs
#[test]
fn bad_calls_are_reported_and_none_runs() {
    let good = render_call(&send(json!({"routing": {"target_id": "n"}, "payload": {"type": "reflect"}})));
    for bad in [
        "<call>{\"name\": \"send\", \"arguments\": {oops}</call>".to_string(),
        format!("<tool_use>\n{good}\n</tool_use>"),
        "{\"name\": \"send\", \"arguments\": {\"routing\": {\"target_id\": \"n\"}, \"payload\": {\"type\": \"reflect\"}}}".to_string(),
    ] {
        let r = read(&bad, of(DEFAULT));
        assert!(r.bad.is_some(), "{bad}");
        assert!(calls_of(&r.text).is_empty(), "{bad}");
    }
}

// S14: an opener in a fence, in inline code, in a quoted example: a mention, no call
#[test]
fn an_opener_in_code_is_a_mention() {
    for text in [
        "Write it like this:\n```\n<call> then its JSON, then </call>\n```\nThat is all.",
        "Use `<call>` to open one, `</call>` to close it.",
        "The opener is <call> followed by a JSON object.",
    ] {
        let r = read(text, of(DEFAULT));
        assert_eq!(r.bad, None, "{text}");
        assert!(!r.open, "{text}");
        assert!(calls_of(text).is_empty(), "{text}");
    }
}

// S25: a `stop` with no reason, an empty one, one of spaces only: refused; one with a reason runs
#[test]
fn a_stop_needs_its_reason() {
    for args in [json!({}), json!({"reason": ""}), json!({"reason": "   "})] {
        let r = read(&render_call(&call("stop", args.clone())), of(DEFAULT));
        assert!(r.bad.is_some(), "{args}");
    }
    let r = read(&render_call(&call("stop", json!({"reason": "cannot go on"}))), of(DEFAULT));
    assert_eq!(r.bad, None);
    assert_eq!(calls_of(&r.text).len(), 1);
}
