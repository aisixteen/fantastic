//! The answer, read once, and the texts the map writes from (#766, #854): R1-R10 and S9-S16
//! in the JSON form. A model of our own form is stored as written; a native model's answer
//! is read by its dialect and stored in our form.

use crate::grammar::Grammar;
use serde_json::{json, Value};

use super::read::{answer_of, read, read_at};
use super::texts::{self, EMPTY_ANSWER, FAULT_NOT_A_TOOL, HOWTO_SEND, STOP_REASON};
use super::{fill, of, Section, DEFAULT};
use crate::dialect::{self, Body, Call};
use crate::tool_parse::calls_of;

fn call(name: &str, args: Value) -> String {
    dialect::render_one(
        Grammar::shipped(),
        &Call {
            name: name.into(),
            arguments: args,
        },
    )
}

fn send(target: &str, payload: Value) -> String {
    let c = dialect::written::send_call(json!({"target_id": target}), &payload);
    dialect::render_one(Grammar::shipped(), &c)
}

#[test]
fn an_answer_of_our_form_is_stored_as_written() {
    let raw = format!(
        "Reading it.\n{}\n",
        send("files", json!({"type": "read", "path": "a.rs"}))
    );
    let r = read(&raw, of(DEFAULT));
    assert_eq!(r.text, raw);
    assert_eq!(r.bad, None);
    assert!(!r.open);
    assert_eq!(calls_of(Grammar::shipped(), &r.text).len(), 1);
}

#[test]
fn several_calls_are_all_read() {
    let raw = format!(
        "{}\n{}\n{}",
        send("a", json!({"type": "status"})),
        send("b", json!({"type": "tail", "job_id": 7})),
        call("stop", json!({"reason": "why"}))
    );
    let r = read(&raw, of(DEFAULT));
    assert_eq!(r.bad, None);
    let got: Vec<String> = calls_of(Grammar::shipped(), &r.text)
        .into_iter()
        .map(|c| c.name)
        .collect();
    assert_eq!(got, ["send", "send", "stop"]);
}

#[test]
fn a_call_that_is_not_json_is_reported_with_its_whole_block() {
    let raw = "{\"name\": \"send\", \"arguments\": {oops}";
    let r = read(raw, of(DEFAULT));
    let bad = r.bad.expect("reported");
    assert!(
        bad.starts_with("[malformed call — nothing ran] line 1, col 1:"),
        "{bad}"
    );
    let (_, block) = bad.split_once("your block:\n").expect("the block is shown");
    assert!(block.contains("oops"), "{bad}");
    assert!(
        !block.contains("{\"name\"") && calls_of(Grammar::shipped(), block).is_empty(),
        "the block is defanged: {bad}"
    );
    assert!(calls_of(Grammar::shipped(), &r.text).is_empty());
}

#[test]
fn a_call_cut_at_the_bound_is_open_and_not_reported() {
    let raw = "Writing.\n{\"name\": \"send\", \"arguments\": {\"routing\": {\"target_id\": \"f";
    let r = read_at(raw, of(DEFAULT), true);
    assert!(r.open);
    assert_eq!(r.bad, None);
    assert_eq!(r.text, raw);
    assert!(
        calls_of(Grammar::shipped(), &r.text).is_empty(),
        "a cut call is not a call"
    );
}

#[test]
fn a_call_in_thinking_is_thinking() {
    let raw = format!(
        "<think>I will {}</think>\nNo call yet.",
        send("a", json!({"type": "status"}))
    );
    let r = read(&raw, of(DEFAULT));
    assert!(calls_of(Grammar::shipped(), &answer_of(crate::dialect::by_id(crate::dialect::DEFAULT_ID), &raw)).is_empty());
    assert_eq!(answer_of(crate::dialect::by_id(crate::dialect::DEFAULT_ID), &raw), "No call yet.");
    assert_eq!(r.text, raw);
}

#[test]
fn think_text_inside_a_call_is_kept() {
    let raw = format!(
        "<think>plan</think>{}",
        send(
            "files",
            json!({"type": "write", "path": "a.md", "bytes": "<think>keep me</think> and <think>unclosed"})
        )
    );
    let answer = answer_of(crate::dialect::by_id(crate::dialect::DEFAULT_ID), &raw);
    let calls = calls_of(Grammar::shipped(), &answer);
    assert_eq!(calls.len(), 1, "{answer}");
    assert_eq!(
        calls[0].arguments["payload"]["bytes"],
        "<think>keep me</think> and <think>unclosed"
    );
}

/// A file's text may hold a stray `</think>`: it is a file's text, not the end of thinking.
#[test]
fn a_stray_think_close_inside_a_call_is_kept() {
    let raw = send(
        "files",
        json!({"type": "write", "path": "a.md", "bytes": "x </think> y"}),
    );
    let calls = calls_of(Grammar::shipped(), &answer_of(crate::dialect::by_id(crate::dialect::DEFAULT_ID), &raw));
    assert_eq!(calls.len(), 1, "{raw}");
    assert_eq!(calls[0].arguments["payload"]["bytes"], "x </think> y");
}

#[test]
fn a_tool_that_is_not_one_is_refused_by_name() {
    let raw = call("write", json!({"path": "a"}));
    let r = read(&raw, of(DEFAULT));
    let bad = r.bad.expect("reported");
    assert!(bad.contains("write"), "{bad}");
    let want = crate::tool_parse::from_call::keyed(
        Grammar::shipped(),
        FAULT_NOT_A_TOOL,
        &[
            ("name", "write"),
            ("tools", &crate::tool_parse::TOOLS.join(", ")),
        ],
    );
    assert!(bad.contains(&want), "{bad}");
}

#[test]
fn a_wrapped_call_is_refused() {
    let raw = format!(
        "{}\n{}\n{}",
        crate::dialect::written::opener(crate::dialect::written::NATIVE_ID),
        send("a", json!({"type": "status"})),
        crate::dialect::written::closer(crate::dialect::written::NATIVE_ID)
    );
    let r = read(&raw, of(DEFAULT));
    assert!(r.bad.is_some(), "a call inside a wrapper is not dispatched");
}

#[test]
fn a_native_answer_is_stored_in_our_form() {
    let d = of("qwen3");
    let calls = vec![Call {
        name: "send".into(),
        arguments: json!({"routing": {"target_id": "files"}, "type": "read", "path": "a \"q\".rs"}),
    }];
    let raw = format!("Looking.\n{}", crate::dialect::written::calls_in(d.dialect, &calls).expect("renders"));
    let r = read(&raw, d);
    assert_eq!(r.bad, None, "{raw}");
    assert!(!r.open);
    let got = calls_of(Grammar::shipped(), &r.text);
    assert_eq!(got.len(), 1);
    assert!(r.text.starts_with("Looking."));
    assert!(
        r.text.contains("{\"name\":\"send\""),
        "stored as our form: {}",
        r.text
    );
    assert_eq!(got[0].arguments["payload"]["path"], "a \"q\".rs");
}

#[test]
fn a_native_answer_that_does_not_parse_is_reported_whole() {
    let d = of("qwen3");
    let cut = format!(
        "{}\n{{\"name\": \"send\", \"arguments\": {{\"routing\"",
        crate::dialect::written::opener(crate::dialect::written::NATIVE_ID)
    );
    let r = read(&cut, d);
    assert!(r.bad.is_some() || r.open, "{r:?}");
}

#[test]
fn every_text_that_shows_a_call_shows_a_whole_one() {
    for s in Section::ALL {
        let text = texts::texts(s);
        for f in dialect::scan(Grammar::shipped(), text) {
            assert!(
                !matches!(f.body, Body::Bad(_)),
                "{s:?}: a malformed call example at {}",
                f.start
            );
        }
    }
    for t in [HOWTO_SEND, STOP_REASON, EMPTY_ANSWER] {
        assert!(!t.trim().is_empty());
    }
}

/// How an answer ends (#1527), in the how-to: every answer carries a call until the task is
/// completed, saying a step does not do it, `done` only when it is completed, no call only to
/// wait, and a text that is to reach another agent goes in a call.
#[test]
fn the_how_to_says_that_done_is_for_a_completed_task_alone() {
    let text = HOWTO_SEND.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut from = 0;
    for part in [
        "Until the task is completed, every answer carries a call.",
        "make that call in the same answer: saying it does not do it.",
        "When the task is completed and checked, and only then, end your answer with {\"name\":\"done\",\"arguments\":{}}",
        "An answer with no call runs nothing. Write one only when a reply, a message or the end of a job you started is still to come: it wakes you;",
        "With no reply and no job of yours still out, nothing wakes you.",
        "The text of an answer stays in this chat: what has to reach another agent goes in a call.",
    ] {
        let at = text[from..].find(part);
        from += at.unwrap_or_else(|| panic!("{part:?} does not follow in: {text}"));
    }
}

/// A chat reads its how-to in one call form, whichever of the shipped ones it is: every call a
/// section shows is a whole call, so the chat's own form writes it, and no piece of another form
/// is left in the prose around them.
#[test]
fn a_how_to_shows_calls_in_the_chats_form_alone() {
    let g = Grammar::shipped();
    let mut bad = Vec::new();
    for id in dialect::ids() {
        let d = of(id).dialect;
        for s in Section::ALL {
            let read = d
                .render_text(texts::texts(s))
                .and_then(|shown| crate::dialect::written::read_in(d, &shown));
            let (prose, calls) = match read {
                Ok(read) => read,
                Err(why) => {
                    bad.push(format!("{id} {s:?}: a call it shows does not read back: {why}"));
                    continue;
                }
            };
            let ours = calls_of(g, texts::texts(s)).len();
            if calls.len() != ours {
                bad.push(format!("{id} {s:?}: {} calls read of {ours}", calls.len()));
            }
            for key in ["arguments", "routing"] {
                let piece = format!("\"{}\":", g.key(key));
                if prose.contains(&piece) {
                    bad.push(format!("{id} {s:?} holds a piece of a call: {piece}"));
                }
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// A wait ends an answer with no call. The working rules say the same.
#[test]
fn a_wait_ends_the_answer_with_no_call() {
    let words = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ");
    // every way a call may be sent is told: a model cannot guess a key of `routing`
    for key in ["`timeout`", "`retries`", "`id`", "`reply_to`", "`ledger`"] {
        assert!(words(HOWTO_SEND).contains(key), "{key}");
    }
    assert!(words(HOWTO_SEND).contains("An answer with no call runs nothing."));
    assert!(words(texts::HOWTO_WORKING).contains(
        "is not the result: go on with what does not need it; with nothing else to do, end your answer with no call, and the job's end message wakes you with it."
    ));
}

/// A chat that does not know it apologizes for a call it will not find again (#1333).
#[test]
fn the_instructions_say_that_a_broken_call_leaves_the_chat() {
    let all = texts::HOWTO_WORKING.split_whitespace().collect::<Vec<_>>().join(" ");
    for part in [
        "A call that could not be read did not run. Write it again in the right form and go on.",
        "the broken call and the note about it are removed from this chat.",
    ] {
        assert!(all.contains(part), "{part}");
    }
}

#[test]
fn quote_escapes_the_four_entities() {
    assert_eq!(
        texts::quote("a<b>&\"c\""),
        "\"a&lt;b&gt;&amp;&quot;c&quot;\""
    );
}

#[test]
fn fill_is_one_pass() {
    assert_eq!(
        fill("{a} {b} {a}", &[("a", "{b}"), ("b", "x")]),
        "{b} x {b}"
    );
    assert_eq!(fill("{nope} {a}", &[("a", "1")]), "{nope} 1");
}

/// THE NEW LINES OF A FRAMED TEXT are told to the one form that drops them.
#[test]
fn the_new_line_after_an_opening_tag_is_told_where_it_is_dropped() {
    use crate::dialect::{by_id, ids, Holds, XML_ID};
    for id in ids() {
        let d = by_id(id);
        if d.holds != Holds::Elements {
            continue;
        }
        let read = |value: &str| {
            let text = d
                .value(&serde_json::json!({"k": "VALUE"}))
                .replace("VALUE", value);
            d.value_in(&text).expect("read")["k"].clone()
        };
        let drops = read("\n") == "" && read("\none\n") == "one";
        assert_eq!(drops, id == XML_ID, "{id}");
        let told = super::texts::values(d);
        assert_eq!(told.contains("new line right after"), drops, "{id}: {told}");
        // as told: one more in front, or the line right after the tag
        if drops {
            assert_eq!(read("\n\n"), "\n");
            assert_eq!(read("one\n"), "one\n");
        }
    }
}

/// A TEXT THAT HOLDS A TAG WRITTEN WITH ITS ENTITY is read back as it was meant only when its
/// `&` is marked too: the form that reads so tells it (#1322).
#[test]
fn how_to_keep_an_entity_before_a_tag_is_told_where_it_is_read() {
    use crate::dialect::{by_id, ids, Holds, XML_ID};
    for id in ids() {
        let d = by_id(id);
        if d.holds != Holds::Elements {
            continue;
        }
        let text = "&lt;/parameter>";
        let sent = d.value(&serde_json::json!({ "k": text }));
        assert_eq!(d.value_in(&sent).expect("read")["k"], text, "{id}");
        let marks = sent.contains("&amp;lt;");
        assert_eq!(marks, id == XML_ID, "{id}: {sent}");
        let told = super::texts::values(d);
        assert_eq!(told.contains("`&amp;lt;`"), marks, "{id}: {told}");
    }
}
