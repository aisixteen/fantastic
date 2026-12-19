//! The two renderers. `render_call` is the reader's inverse (our form, pure JSON);
//! `render_reply` is the notation a REPLY comes back in: compact JSON for an object or a
//! list, a scalar as its text.

use crate::grammar::sets::{call_in, sets};
use serde_json::json;

use super::{calls_of, render_call, render_reply};
use crate::dialect::Call;

#[test]
fn a_dict_is_compact_json() {
    assert_eq!(
        render_reply(&json!({"path": "a.md", "size": 12, "ok": true})),
        r#"{"path":"a.md","size":12,"ok":true}"#
    );
}

#[test]
fn a_nested_dict_and_a_list_are_json_too() {
    assert_eq!(
        render_reply(&json!({"agent": {"id": "notes", "verbs": "read"}})),
        r#"{"agent":{"id":"notes","verbs":"read"}}"#
    );
    assert_eq!(render_reply(&json!(["a", "b"])), r#"["a","b"]"#);
    assert_eq!(render_reply(&json!({"lines": []})), r#"{"lines":[]}"#);
}

/// A string inside the JSON is escaped, so a reply that quotes call markup cannot arm it.
#[test]
fn a_multiline_value_is_one_escaped_line() {
    let r = render_reply(&json!({"text": "one\ntwo \"q\" \\ <call>x</call>"}));
    assert!(!r.contains('\n'), "{r}");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&r).unwrap()["text"],
        "one\ntwo \"q\" \\ <call>x</call>"
    );
}

#[test]
fn null_is_empty_and_a_bare_scalar_is_its_text() {
    assert_eq!(render_reply(&json!({"next": null})), r#"{"next":null}"#);
    assert_eq!(render_reply(&json!(null)), "");
    assert_eq!(render_reply(&json!("just text")), "just text");
    assert_eq!(render_reply(&json!(false)), "false");
    assert_eq!(render_reply(&json!(true)), "true");
}

#[test]
fn reply_scalars_are_their_text() {
    assert_eq!(render_reply(&json!(1e-5)), "0.00001");
    assert_eq!(render_reply(&json!(1e16)), "1e+16");
    assert_eq!(render_reply(&json!(0.5)), "0.5");
    assert_eq!(render_reply(&json!(3.0)), "3.0");
}

/// What `render_call` writes, `calls_of` reads: the same name and arguments, under both
/// call grammars (#760).
#[test]
fn render_call_is_what_calls_of_reads() {
    for g in sets() {
        let call = call_in(
            g,
            &Call {
                name: "send".into(),
                arguments: json!({"routing": {"target_id": "notes", "reply_to": null}, "payload": {"type": "read", "path": "a.md"}}),
            },
        );
        let text = render_call(g, &call);
        assert!(text.starts_with('{') && text.ends_with('}'), "{text}");
        let got = calls_of(g, &text);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].name, "send");
        assert_eq!(got[0].arguments["target_id"], "notes");
        assert_eq!(got[0].arguments["reply_to"], serde_json::Value::Null);
        assert_eq!(
            got[0].arguments["payload"],
            json!({"type": "read", "path": "a.md"})
        );
    }
}
