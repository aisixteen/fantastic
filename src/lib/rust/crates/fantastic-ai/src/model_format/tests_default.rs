//! The `json` dialect, our own form (ported from the old `default` type's R1-R10 and
//! S9-S25, #766 W3, in the JSON form of #854): every call round trips through its stored
//! text and its reader, the tool list is as `TOOLS` has it, the render is the identity on
//! a recorded history, and what is not a call (a mention, a quote, a foreign form) is
//! reported or left alone as before.

use crate::grammar::Grammar;
use serde_json::{json, Value};

use super::read::{answer_of, read, read_at};
use super::{of, DEFAULT};
use crate::dialect::written::{closer, opener, xml_block, xml_param, NATIVE_ID};
use crate::dialect::{self, Call};
use crate::tool_parse::{calls_of, render_call, TOOLS};

const HISTORY: &str = include_str!("res/test/history.json");

fn call(name: &str, arguments: Value) -> Call {
    Call {
        name: name.into(),
        arguments,
    }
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
        .map(|c| format!("go\n{}", render_call(Grammar::shipped(), c)))
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(
        of(DEFAULT).dialect.render_text(&text).expect("renders"),
        text,
        "the render is the identity"
    );
    let r = read(&text, of(DEFAULT));
    assert_eq!(r.bad, None, "{text}");
    assert!(!r.open && !r.cut, "{text}");
    assert_eq!(r.text, text);
    let got = calls_of(Grammar::shipped(), &r.text);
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
        round_trip(&[send(
            json!({"routing": routing, "payload": {"type": "read"}}),
        )]);
    }
}

// R3
#[test]
fn roundtrip_bytes() {
    let wrapper_end = closer(NATIVE_ID);
    for body in [
        format!("line one\nline \"two\" with \\ and \\n\nfn f() {{ println!(\"{{}}\", 1); }}\n{wrapper_end} </call> \"}}\n"),
        "no trailing newline </call>".to_string(),
        "crlf\r\nlines\r\n".to_string(),
        String::new(),
        "Привіт, світе: ї й\n".to_string(),
    ] {
        let c = send(json!({"routing": {"target_id": "notes"}, "payload": {"type": "write", "path": "a.md", "bytes": body}}));
        round_trip(std::slice::from_ref(&c));
        let got = calls_of(Grammar::shipped(), &render_call(Grammar::shipped(), &c));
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
        "</call> and {\"name\":\"done\"} are text here",
    ] {
        round_trip(&[call("stop", json!({"reason": reason}))]);
    }
}

// R9: the not-a-tool refusal lists the tools as `TOOLS` has them
#[test]
fn golden_tool_list() {
    let r = read(
        &render_call(Grammar::shipped(), &call("grep", json!({}))),
        of(DEFAULT),
    )
    .bad
    .expect("a refusal");
    assert!(
        r.contains(&format!("the tools are {};", TOOLS.join(", "))),
        "{r}"
    );
    assert_eq!(TOOLS.len(), 6);
    assert_eq!(TOOLS.last(), Some(&"stop"));
    assert!(
        r.contains("the tools are send, done, inquiry_answer, keep, line_summary, stop;"),
        "{r}"
    );
}

// R9: the render is the identity on a recorded history, and the type is registered
#[test]
fn golden_render_identity_on_history() {
    let rows: Vec<Value> = serde_json::from_str(HISTORY).expect("history.json");
    let d = of(DEFAULT);
    let mut n = 0;
    for row in &rows {
        if let Some(c) = row.get("content").and_then(Value::as_str) {
            assert_eq!(d.dialect.render_text(c).expect("renders"), c);
            n += 1;
        }
    }
    assert!(n > 0);
    assert_eq!(d.name(), DEFAULT);
    assert_eq!(dialect::for_model("some-unknown-model", None).id, DEFAULT);
}

/// What the reader says of an answer, as the first line of its report.
fn report_head(raw: &str) -> Option<String> {
    read(raw, of(DEFAULT))
        .bad
        .map(|b| b.lines().next().unwrap_or_default().to_string())
}

// S9: a model of our form that writes a native block wrote a foreign call
#[test]
fn a_native_block_is_foreign() {
    let hermes = crate::dialect::written::send(NATIVE_ID, "notes", json!({"type": "read"}));
    let hermes = hermes.as_str();
    let r = report_head(hermes).expect("reported");
    assert!(r.starts_with("[malformed call — nothing ran]"), "{r}");
    assert!(calls_of(Grammar::shipped(), hermes).is_empty());
}

// S10: a call that is not JSON, a wrapped call, a JSON call in another shape: each reported, none runs
#[test]
fn bad_calls_are_reported_and_none_runs() {
    let good = render_call(
        Grammar::shipped(),
        &send(json!({"routing": {"target_id": "n"}, "payload": {"type": "reflect"}})),
    );
    for bad in [
        "{\"name\": \"send\", \"arguments\": {oops}".to_string(),
        format!("{}\n{good}\n{}", opener(NATIVE_ID), closer(NATIVE_ID)),
        "{\"tool\": \"send\", \"parameters\": {\"routing\": {\"target_id\": \"n\"}, \"payload\": {\"type\": \"reflect\"}}}".to_string(),
    ] {
        let r = read(&bad, of(DEFAULT));
        assert!(r.bad.is_some(), "{bad}");
        assert!(calls_of(Grammar::shipped(), &r.text).is_empty(), "{bad}");
    }
}

// S14: an opener in a fence, in inline code, in a quoted example: a mention, no call
#[test]
fn an_opener_in_code_is_a_mention() {
    let done = render_call(Grammar::shipped(), &call("done", json!({})));
    for text in [
        format!("Write it like this:\n```\n{done}\n```\nThat is all."),
        format!("Use `{done}` to end."),
    ] {
        let r = read(&text, of(DEFAULT));
        assert_eq!(r.bad, None, "{text}");
        assert!(
            calls_of(Grammar::shipped(), &answer_of(Grammar::shipped(), &r.text)).is_empty(),
            "a call in code is a mention: {text}"
        );
    }
}

// S25: a `stop` with no reason, an empty one, one of spaces only: refused; one with a reason runs
#[test]
fn a_stop_needs_its_reason() {
    for args in [json!({}), json!({"reason": ""}), json!({"reason": "   "})] {
        let r = read(
            &render_call(Grammar::shipped(), &call("stop", args.clone())),
            of(DEFAULT),
        );
        assert!(r.bad.is_some(), "{args}");
    }
    let r = read(
        &render_call(
            Grammar::shipped(),
            &call("stop", json!({"reason": "cannot go on"})),
        ),
        of(DEFAULT),
    );
    assert_eq!(r.bad, None);
    assert_eq!(calls_of(Grammar::shipped(), &r.text).len(), 1);
}

// S12 (what is written is the guard's own call): a destructive exec call is reported
// with its command left out, in the same pass as the wrapper report
#[test]
fn a_destructive_command_is_left_out_of_the_rewrite() {
    let wrapped = format!(
        "Running it now.\n{}{}{}",
        opener(NATIVE_ID),
        render_call(
            Grammar::shipped(),
            &send(json!({
                "routing": {"target_id": "sh"},
                "payload": {"type": "run", "command": "git reset --hard origin/main"},
            }))
        ),
        closer(NATIVE_ID)
    );
    let r = read(&wrapped, of(DEFAULT)).bad.expect("reported");
    assert!(
        r.contains("careful: this command runs `git reset --hard`"),
        "{r}"
    );
    assert!(r.contains("LEFT OUT — write the command yourself"), "{r}");
    // the rewrite, ready to run, holds no command; nor does the model's own block shown
    // after it (#255)
    let rewrite = r.split("write it as:\n").nth(1).expect("a rewrite");
    let rewrite = rewrite
        .split("\n\nyour block:")
        .next()
        .expect("the rewrite");
    assert!(!rewrite.contains("origin/main"), "{r}");
    assert!(!r.contains("origin/main"), "{r}");
}

// S15: reasoning markers inside a call's value are value bytes
#[test]
fn marker_in_bytes() {
    for body in [
        "a <think>b</think> c",
        "only </think> here",
        "open <think> never closed\n",
    ] {
        let call = send(json!({
            "routing": {"target_id": "notes"},
            "payload": {"type": "write", "path": "a.md", "bytes": body},
        }));
        let text = format!(
            "<think>plan</think>{}",
            render_call(Grammar::shipped(), &call)
        );
        let r = read(&text, of(DEFAULT));
        assert_eq!(r.bad, None, "{body}");
        assert_eq!(r.text, text, "{body}");
        let got = calls_of(Grammar::shipped(), &answer_of(Grammar::shipped(), &text));
        assert_eq!(got.len(), 1, "{body}");
        assert_eq!(got[0].arguments["payload"]["bytes"], json!(body));
    }
}

// S16: a name that is not a tool: the report lists `TOOLS`, in the resource's words
#[test]
fn not_a_tool() {
    let text = render_call(Grammar::shipped(), &call("grep", json!({"query": "x"})));
    let r = report_head(&text).expect("reported");
    assert!(r.contains("`grep` is not a tool"), "{r}");
    let whole = read(&text, of(DEFAULT)).bad.expect("reported");
    assert!(
        whole.contains(&format!("the tools are {};", TOOLS.join(", "))),
        "{whole}"
    );
    assert!(whole.contains("keep, line_summary, stop;"), "{whole}");
}

// S25: the reason's report is the resource's, and shows the call to write
#[test]
fn the_stop_report_shows_the_call_to_write() {
    let r = read(
        &render_call(Grammar::shipped(), &call("stop", json!({}))),
        of(DEFAULT),
    )
    .bad
    .expect("reported");
    assert!(r.starts_with("[malformed call — nothing ran] "), "{r}");
    assert!(
        r.contains("a stop needs a reason")
            && r.contains(r#"{"name":"stop","arguments":{"reason":"#),
        "{r}"
    );
}

// The how-to teaches `stop` in its section on ending an answer, after `done` (1.8)
#[test]
fn howto_teaches_stop() {
    let section = crate::model_format::texts::HOWTO_SEND
        .split("## Ending an answer")
        .nth(1)
        .and_then(|s| s.split("\n## ").next())
        .expect("an Ending an answer section");
    let flat = section.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        flat.contains(
            "When the work cannot be done, end it with \
             {\"name\":\"stop\",\"arguments\":{\"reason\":\"WHY\"}} and say why."
        ),
        "{flat}"
    );
    assert!(
        flat.find("\"name\":\"done\"") < flat.find("\"name\":\"stop\""),
        "{flat}"
    );
}

// H9: a stored cut marker and a quoted broken call are text, rendered as they stand
#[test]
fn verbatim_texts() {
    let broken = "[reply to - · - -]\nyour block:\n‹call›{\"name\":\"send\"}‹/call›\nand \
                  {\"name\":\"send\",\"arguments\":{\"payload\":{\"type\":\"x\"}}} quoted";
    assert_eq!(
        of(DEFAULT).dialect.render_text(broken).expect("renders"),
        broken
    );
    let marker = crate::stream_parts::cut_marker(
        "{\"name\":\"send\",\"arguments\":{\"routing\":{\"target_id\":\"notes\"},",
        "generation stopped",
    );
    assert_eq!(
        marker,
        "[generation stopped]\n[a send call to notes was not sent]"
    );
    assert_eq!(
        of(DEFAULT).dialect.render_text(&marker).expect("renders"),
        marker
    );
}

// S7 (our form's half): a call cut at the output bound is open, and names what was whole;
// below the bound it is a malformed call (#1306)
#[test]
fn open_call_names_its_head() {
    for (text, want) in [
        (
            "{\"name\":\"send\"",
            "[a send call to the caller was not sent]",
        ),
        (
            "{\"name\":\"send\",\"arguments\":{\"routing\":{\"target_id\":\"no",
            "[a send call to the caller was not sent]",
        ),
        (
            "{\"name\":\"send\",\"arguments\":{\"routing\":{\"target_id\":\"notes\"},\"payload\":{",
            "[a send call to notes was not sent]",
        ),
        (
            "done.\n{\"name\":\"done\",\"arguments\":",
            "[a done call to the caller was not sent]",
        ),
    ] {
        let below = read(text, of(DEFAULT));
        assert!(!below.open && below.bad.is_some(), "{text}");
        let r = read_at(text, of(DEFAULT), true);
        assert!(r.open, "{text}");
        assert_eq!(r.bad, None, "{text}");
        assert!(calls_of(Grammar::shipped(), &r.text).is_empty(), "{text}");
        let marker = crate::stream_parts::cut_marker(text, "stopped");
        assert!(marker.ends_with(want), "{text}: {marker}");
    }
    // a call inside reasoning that never closed is reasoning, not a cut call
    let r = "<think>maybe {\"name\":\"done\"";
    assert!(!read_at(r, of(DEFAULT), true).open);
}

// R9: the goldens, as JSON-form recordings: each text is one answer, with what the layer
// reads of it (the calls by name, whether a report and whether open) fixed here. The
// texts are the shapes of the old corpus: prose around calls, several calls, a call that
// holds the form's own delimiters, a file's text, thinking, a quoted example.
#[test]
fn golden_corpus() {
    let read_a = send(
        json!({"routing": {"target_id": "notes"}, "payload": {"type": "read", "path": "a.md"}}),
    );
    let write = send(json!({
        "routing": {"target_id": "notes"},
        "payload": {"type": "write", "path": "b.md", "bytes": "x </call> y <call> z\n```\n"},
    }));
    let done = call("done", json!({}));
    let cases: Vec<(String, Vec<&str>, bool)> = vec![
        (String::new(), vec![], false),
        ("plain words, no call".into(), vec![], false),
        (
            render_call(Grammar::shipped(), &read_a),
            vec!["send"],
            false,
        ),
        (
            format!(
                "first\n{}\nthen\n{}",
                render_call(Grammar::shipped(), &read_a),
                render_call(Grammar::shipped(), &done)
            ),
            vec!["send", "done"],
            false,
        ),
        (render_call(Grammar::shipped(), &write), vec!["send"], false),
        (
            format!(
                "<think>{}</think>\n{}",
                render_call(Grammar::shipped(), &read_a),
                render_call(Grammar::shipped(), &done)
            ),
            vec!["done"],
            false,
        ),
        (
            format!("{}\n```\n", render_call(Grammar::shipped(), &done)),
            vec!["done"],
            false,
        ),
        // a call that never closes, the provider not at its bound (#1306)
        ("{\"name\":\"done\"".into(), vec![], true),
        // a call without arguments is malformed (no default of {}, owner 2026-12-03)
        ("{\"name\":\"done\"}".into(), vec![], true),
        (
            format!(
                "{}{}{}",
                opener(NATIVE_ID),
                render_call(Grammar::shipped(), &done),
                closer(NATIVE_ID)
            ),
            vec![],
            true,
        ),
        (
            render_call(Grammar::shipped(), &call("grep", json!({}))),
            vec![],
            true,
        ),
    ];
    for (text, names, bad) in cases {
        let r = read(&text, of(DEFAULT));
        assert_eq!(r.text, text, "{text:?}");
        assert_eq!(r.bad.is_some(), bad, "{text:?}: {:?}", r.bad);
        let got: Vec<String> =
            calls_of(Grammar::shipped(), &answer_of(Grammar::shipped(), &r.text))
                .into_iter()
                .map(|c| c.name)
                .collect();
        assert_eq!(got, names, "{text:?}");
    }
}

/// A call block of the `xml` form: foreign to a chat of the default form (#971).
fn invoke() -> String {
    crate::dialect::written::send(
        crate::dialect::XML_ID,
        "notes",
        json!({"type": "read", "path": "a.md"}),
    )
}

// #971: a native call block in an answer of our form is no call of ours: the answer is
// re-asked whole, alone or next to a valid call, and the report shows the block
#[test]
fn a_native_block_fails_an_answer_of_our_form() {
    let invoke = invoke();
    let done = render_call(Grammar::shipped(), &call("done", json!({})));
    for text in [
        format!("Sending.\n{invoke}"),
        format!("{invoke}\n{invoke}"),
        format!("Reading it.\n{invoke}\n{done}"),
    ] {
        let r = read(&text, of(DEFAULT));
        let bad = r.bad.unwrap_or_else(|| panic!("re-asked: {text}"));
        assert!(
            bad.starts_with("[malformed call — nothing ran] line ")
                && bad.contains("this is not your call form: it is not run."),
            "{bad}"
        );
        assert!(
            bad.ends_with(&format!(
                "your block:\n{}",
                crate::tool_parse::defang(Grammar::shipped(), &invoke)
            )),
            "the first block, whole: {bad}"
        );
        assert_eq!(r.text, text, "{text}");
    }
    // a block in code or in thinking is a mention: the answer stands
    for text in [
        format!("like this:\n```\n{invoke}\n```\n{done}"),
        format!("<think>{invoke}</think>\n{done}"),
    ] {
        assert_eq!(read(&text, of(DEFAULT)).bad, None, "{text}");
    }
    // a call's argument holding the markup as its text is a value: the answer stands, and a
    // context holding it as a row is not refused either (one test for both)
    let write = render_call(
        Grammar::shipped(),
        &send(
            json!({"routing": {"target_id": "notes"}, "payload": {"type": "write", "path": "a.md", "bytes": format!("{}x{}", opener(NATIVE_ID), closer(NATIVE_ID))}}),
        ),
    );
    let text = format!("{write}\n{done}");
    assert_eq!(read(&text, of(DEFAULT)).bad, None, "{text}");
    assert_eq!(
        super::pass::mixed_forms(
            of(DEFAULT),
            &[json!({"role": "assistant", "content": text})],
            &[]
        ),
        None
    );
}

// #971: in an `xml` chat the block IS the call: read and run, nothing re-asked
#[test]
fn an_invoke_block_is_the_call_of_an_xml_chat() {
    let text = format!(
        "Reading it.\n{}\n{}",
        invoke(),
        crate::dialect::written::done(crate::dialect::XML_ID)
    );
    let r = read(&text, of(crate::dialect::XML_ID));
    assert_eq!(r.bad, None, "{text}");
    let got: Vec<String> = calls_of(Grammar::shipped(), &r.text)
        .into_iter()
        .map(|c| c.name)
        .collect();
    assert_eq!(got, ["send", "done"]);
}

// #709 item 2: a chat's answers are read in the grammar its record offers. Off, a
// `line_summary` call is no tool: the answer is re-asked with the not-a-tool fault, which
// lists only the offered tools. On, it reads as any call.
#[test]
fn a_line_summary_call_reads_as_a_tool_only_where_the_record_offers_it() {
    let text = "{\"name\":\"line_summary\",\"arguments\":{\"text\":\"reading\"}}\n{\"name\":\"done\",\"arguments\":{}}";
    let on = read(text, super::offering(DEFAULT, true));
    assert_eq!(on.bad, None, "on");
    let off = read(text, super::offering(DEFAULT, false));
    // off: the `done` beside it runs, and the bad block alone is told back
    assert_eq!(off.bad, None);
    let bad = off.slips.expect("off: the bad block is told");
    assert!(bad.contains("`line_summary` is not a tool"), "{bad}");
    assert!(
        bad.contains("the tools are send, done, inquiry_answer, keep, stop;"),
        "{bad}"
    );
    // the whole set is still `of`'s: a stored text reads every tool
    assert!(std::ptr::eq(of(DEFAULT), super::offering(DEFAULT, true)));
}

// #709 item 2, every dialect: the set without `line_summary` writes a request byte for
// byte as the whole set does (a stored line is rendered the same), and reads a native
// `line_summary` call as no call of ours.
#[test]
fn every_dialect_renders_the_same_on_and_off() {
    let text = format!(
        "go\n{}\n{}",
        render_call(
            Grammar::shipped(),
            &call("line_summary", json!({"text": "reading"}))
        ),
        render_call(Grammar::shipped(), &call("done", json!({})))
    );
    for id in dialect::ids() {
        let (on, off) = (super::offering(id, true), super::offering(id, false));
        assert!(
            std::ptr::eq(on.dialect.grammar, Grammar::offering(true)),
            "{id}"
        );
        assert!(
            std::ptr::eq(off.dialect.grammar, Grammar::offering(false)),
            "{id}"
        );
        assert_eq!(
            on.dialect.render_text(&text),
            off.dialect.render_text(&text),
            "{id}"
        );
        // the model's own form of the call: on it reads as our call, off it does not run
        let native = on.dialect.render_text(&text).expect("renders");
        let read_on = super::read::read(&native, on);
        assert_eq!(read_on.bad, None, "{id}: on: {native}");
        assert_eq!(
            calls_of(Grammar::shipped(), &read_on.text).len(),
            2,
            "{id}: on"
        );
        let read_off = super::read::read(&native, off);
        let ran: Vec<String> = calls_of(Grammar::offering(false), &read_off.text)
            .into_iter()
            .map(|c| c.name)
            .collect();
        assert!(
            read_off.bad.is_some() || !ran.contains(&"line_summary".to_string()),
            "{id}: off: {read_off:?}"
        );
    }
}

// `send`'s arguments written bare, with no call around them (`{"routing":…,"payload":…}`):
// nothing runs, and the re-ask shows that call written in the chat's own form — not the
// bare "no call was dispatched", which names neither the fault nor the form
#[test]
fn bare_send_arguments_are_reported_with_the_call_written_out() {
    let bare = "Reading it.\n{\"routing\":{\"target_id\":\"notes\"},\"payload\":{\"type\":\"read\",\"path\":\"a.md\"}}";
    let xml = read(bare, of(crate::dialect::XML_ID));
    let bad = xml.bad.expect("xml: re-asked");
    assert!(
        bad.contains(&opener(crate::dialect::XML_ID)) && bad.contains("\"path\":\"a.md\""),
        "{bad}"
    );
    let ours = read(bare, of(DEFAULT));
    let bad = ours.bad.expect("json: re-asked");
    assert!(
        bad.contains("\"name\":\"send\"") && bad.contains("\"path\":\"a.md\""),
        "{bad}"
    );
    // a JSON value with only one of the two keys is prose, not a call
    assert_eq!(
        read(
            "The routing was {\"routing\":{\"target_id\":\"notes\"}} as planned.",
            of(DEFAULT)
        )
        .bad
        .is_some(),
        read("The routing was as planned.", of(DEFAULT))
            .bad
            .is_some()
    );
}

// An xml parameter whose value opens as JSON but does not parse (an unescaped quote in a
// script) is that parse error, named with its key — not a string that later fails as
// "payload is an object", which names neither what broke nor where
#[test]
fn an_xml_parameter_that_opens_as_json_but_is_not_json_names_its_error() {
    let text = format!(
        "Writing it.\n{}",
        xml_block(
            "send",
            &[
                ("routing", r#"{"target_id":"notes"}"#),
                (
                    "payload",
                    r#"{"type":"write","path":"a.py","bytes":"print("hi")"}"#
                )
            ]
        )
    );
    let bad = read(&text, of(crate::dialect::XML_ID))
        .bad
        .expect("re-asked");
    assert!(
        bad.contains("parameter \"payload\" opens as JSON but is not JSON"),
        "{bad}"
    );
    assert!(!bad.contains("\"payload\" is an object"), "{bad}");
    // a plain-text value stays a string, as written
    let plain = xml_block("stop", &[("reason", "done here")]);
    assert_eq!(read(&plain, of(crate::dialect::XML_ID)).bad, None);
}

// A call written in the model's own token-marked form (`<|open|>call tool="send"…`) is a
// call: it is reported as not the chat's form and shown rewritten — not "no call was
// dispatched", which tells the model it wrote none
#[test]
fn a_token_marked_call_is_reported_with_the_call_written_out() {
    let text = "I'll look.\n<|open|>tools<|sep|><|open|>call tool=\"send\" index=\"1\"<|sep|><|open|>argument key=\"routing\" type=\"object\"<|sep|><|open|>argument key=\"target_id\" type=\"string\"<|sep|>kernel<|close|>argument<|sep|><|close|>object<|sep|><|close|>argument<|sep|><|open|>argument key=\"payload\" type=\"object\"<|sep|><|open|>argument key=\"type\" type=\"string\"<|sep|>reflect<|close|>argument<|sep|><|open|>argument key=\"depth\" type=\"integer\"<|sep|>2<|close|>argument<|sep|><|close|>object<|sep|><|close|>argument<|sep|><|close|>call<|sep|><|close|>tools<|sep|>";
    let xml = read(text, of(crate::dialect::XML_ID))
        .bad
        .expect("re-asked");
    assert!(xml.contains("this is not your call form"), "{xml}");
    assert!(xml.contains(&opener(crate::dialect::XML_ID)), "{xml}");
    assert!(xml.contains("\"target_id\":\"kernel\""), "{xml}");
    assert!(xml.contains("\"depth\":2"), "{xml}");
    let json = read(text, of(DEFAULT)).bad.expect("re-asked");
    assert!(json.contains("\"name\":\"send\""), "{json}");
}

// A whole JSON value with a closer too many after it (`{"type":"list"}}`) names that text
// to remove — not only a column, which a model cannot act on
#[test]
fn an_xml_parameter_with_a_closer_too_many_names_it() {
    let text = xml_block(
        "send",
        &[
            ("routing", r#"{"target_id":"notes"}"#),
            ("payload", r#"{"type":"list"}}"#),
        ],
    );
    let bad = read(&text, of(crate::dialect::XML_ID))
        .bad
        .expect("re-asked");
    assert!(
        bad.contains("parameter \"payload\" is one JSON value and then `}`"),
        "{bad}"
    );
}

// Parameters and a closer with the opening line left out are a call that
// did not run: reported as such and shown whole — not "no call was dispatched"
#[test]
fn parameters_with_no_opener_are_reported_with_the_call_written_out() {
    let text = format!(
        "Now the schema.\n{}\n{}\n{}",
        xml_param("routing", r#"{"target_id":"ai"}"#),
        xml_param("payload", r#"{"type":"reflect","tree":"none"}"#),
        Grammar::shipped().call_close()
    );
    let bad = read(&text, of(crate::dialect::XML_ID))
        .bad
        .expect("re-asked");
    assert!(
        bad.contains("these are a call's arguments with no tool named around them"),
        "{bad}"
    );
    assert!(bad.contains(&opener(crate::dialect::XML_ID)), "{bad}");
    // a whole call is not reported
    let whole = xml_block(
        "send",
        &[
            ("routing", r#"{"target_id":"ai"}"#),
            ("payload", r#"{"type":"reflect"}"#),
        ],
    );
    assert_eq!(read(&whole, of(crate::dialect::XML_ID)).bad, None);
}

// parameters shown in a code block are prose, not a headless call
#[test]
fn parameters_in_code_are_not_a_headless_call() {
    let text = format!(
        "The form is:\n```\n{}\n```\nThat is all.",
        xml_param("routing", r#"{"target_id":"ai"}"#)
    );
    let r = read(&text, of(crate::dialect::XML_ID));
    assert!(
        !r.bad
            .as_deref()
            .unwrap_or("")
            .contains("no tool named around them"),
        "{:?}",
        r.bad
    );
}

// the token-marked form as a model also writes it: `<|sep>` for `<|sep|>`, and an object
// argument closed by its argument's closer alone — still read, still shown rewritten
#[test]
fn a_loosely_token_marked_call_is_still_written_out() {
    let text = "I'll look.<|open|>tools<|sep><|open|>call tool=\"send\" index=\"1\"<|sep><|open|>argument key=\"routing\" type=\"object\"<|sep><|open|>argument key=\"target_id\" type=\"string\"<|sep>vault<|close|>argument<|close|>argument<|sep><|open|>argument key=\"payload\" type=\"object\"<|sep><|open|>argument key=\"type\" type=\"string\"<|sep>reflect<|close|>argument<|sep><|open|>argument key=\"verb\" type=\"string\"<|sep>write<|close|>argument<|close|>argument<|close|>call<|sep><|close|>tools<|sep><|close|>message<|sep>";
    let bad = read(text, of(crate::dialect::XML_ID))
        .bad
        .expect("re-asked");
    assert!(bad.contains("this is not your call form"), "{bad}");
    assert!(bad.contains(&opener(crate::dialect::XML_ID)), "{bad}");
    assert!(bad.contains("\"target_id\":\"vault\""), "{bad}");
    assert!(bad.contains("\"verb\":\"write\""), "{bad}");
}
