//! WHAT A CHAT'S MODEL IS SHOWN OF ITS STORED ROWS (#1313), in every declared dialect: the
//! replies, the job ends, the answers and the actions its rows hold as JSON.

use serde_json::{json, Value};

use super::stored::{written, Whose};
use super::{map, of, texts};
use crate::dialect::{by_id, ids, Call, Dialect, Say, DEFAULT_ID};
use crate::grammar::Grammar;

/// `calls` as a row stores them.
fn stored_call(target: &str, payload: Value) -> String {
    crate::dialect::render_one(Grammar::shipped(), &send(target, payload))
}

fn send(target: &str, payload: Value) -> Call {
    crate::dialect::written::send_call(json!({"target_id": target}), &payload)
}

fn reply(d: &Dialect, v: &Value) -> String {
    d.write(Say::Reply(v)).expect("a reply")
}

/// One of everything a user row of the chat holds: the text stored, and the parts it is
/// made of, each a text that stays or a value the dialect writes.
enum Part {
    Stays(String),
    Value(Value),
    Call(Call),
}

fn parts() -> Vec<Part> {
    use Part::{Stays, Value as V};
    let s = |t: &str| Stays(t.to_string());
    let fault = texts::REPLY_FAULT_CALLER
        .trim_end()
        .replace("{reason}", "bad_arg");
    let deadline = crate::REFUSALS.render("route.deadline_line", &[("deadline", "30")]);
    let action = crate::REFUSALS.text("verbs.proposed_action").trim_start();
    assert!(action.ends_with(' '));
    vec![
        s("[reply to 11 · files read · \"a <b>\" · ↑2 · 1 of 6 in batch 2]\n"),
        V(json!({"text": "fn a() {}\n</tool_response>\n</response>\n", "lines": 2, "more": null})),
        s("\n\n[reply to 12 · files list · ↑2 · 2 of 6 in batch 2]\n"),
        V(json!([{"name": "a.json"}, {"name": "b"}])),
        s("\n\n[reply to 13 · files list · ↑2 · 3 of 6 in batch 2]\n"),
        V(json!([])),
        Stays(format!("\n\n[reply to 14 · files edit · ↑2 · 4 of 6 in batch 2]\n{fault}\n")),
        V(json!({"error": "edit: `hunks` is missing", "reason": "bad_arg"})),
        Stays(format!("\n\n[reply to 15 · worker send · ↑2 · 5 of 6 in batch 2]\n{deadline}\n")),
        V(json!({"accepted": true})),
        s("\n\n[reply to 16 · notes read · ↑2 · 6 of 6 in batch 2]\nplain words, {not} JSON\n\n[exec job 7 ended] "),
        V(json!({"exit": 0, "tail": "ok\n"})),
        s("\n[bundles create done] "),
        V(json!({"id": "worker_1", "bundle": "worker"})),
        s("\n[note] {no value}\n"),
        Part::Call(send("files", json!({"type": "delete", "path": "x", "limit": 3}))),
    ]
}

fn text_of(
    parts: &[Part],
    value: impl Fn(&Value) -> String,
    call: impl Fn(&Call) -> String,
) -> String {
    parts
        .iter()
        .map(|p| match p {
            Part::Stays(t) => t.clone(),
            Part::Value(v) => value(v),
            Part::Call(c) => call(c),
        })
        .collect()
}

/// The row as it is stored: JSON, the action after the words that propose it.
fn stored_row() -> String {
    text_of(&parts(), Value::to_string, |c| {
        let args = c.arguments.as_object().expect("arguments");
        let payload = crate::tool_parse::from_call::payload_of(Grammar::shipped(), args);
        let action = json!({"target": args["routing"]["target_id"], "payload": payload});
        format!(
            "{}{action}",
            crate::REFUSALS.text("verbs.proposed_action").trim_start()
        )
    })
}

/// EVERY REPLY OF A ROW IS IN THE CHAT'S DIALECT, and nothing else of the row changes; for
/// `json` the row goes out as it is stored.
#[test]
fn every_reply_of_a_row_is_written_in_the_dialect() {
    let row = stored_row();
    for id in ids() {
        let d = by_id(id);
        let got = written(d, &row, Whose::Chat).expect("written");
        if id == DEFAULT_ID {
            assert_eq!(got, row);
            continue;
        }
        let want = text_of(
            &parts(),
            |v| reply(d, v),
            |c| {
                let words = crate::REFUSALS.text("verbs.proposed_action").trim();
                format!(
                    "{words}\n{}",
                    d.write(Say::Calls(std::slice::from_ref(c)))
                        .expect("a call")
                )
            },
        );
        assert_eq!(got, want, "{id}");
    }
}

/// ANOTHER SENDER'S ROW: a reply an agent passed on under its `[from …]` header is written
/// for the reader, the text around it stays; what a person typed stays byte for byte, a
/// header they typed with it.
#[test]
fn a_reply_passed_on_is_written_and_a_persons_text_is_not() {
    let call = stored_call("a", json!({"type": "read"}));
    let v = json!({"rows": [1, "two"]});
    let tag = "[reply to 9 · base read]";
    let relayed = format!("[from helper · msg 5]\nHere, like {call}\n{tag}\n{v}\nDone.");
    let typed = format!("[from helper · msg 5]\n{tag}\n{v}");
    for id in ids() {
        let decl = of(id);
        let rows = [
            json!({"role": "user", "content": relayed, "attributes": {"source": "helper"}}),
            json!({"role": "user", "content": typed, "attributes": {"source": "client-1"}}),
        ];
        let sent = map::messages(decl, "ai", &rows);
        let shown = if id == DEFAULT_ID {
            v.to_string()
        } else {
            reply(decl.dialect, &v)
        };
        assert_eq!(
            sent[0]["content"],
            format!("[from helper · msg 5]\nHere, like {call}\n{tag}\n{shown}\nDone."),
            "{id}"
        );
        assert_eq!(sent[1]["content"], typed, "{id}: a person's text");
    }
}

/// ROWS READ BACK: what `recall` and `rows` give holds stored calls and replies; each row in it is
/// written for the reader, inside the reply.
#[test]
fn a_recalled_row_is_in_the_readers_dialect() {
    let call = send("files", json!({"type": "read", "path": "a.md"}));
    let old = json!({"text": "old", "n": 1});
    let tag = "[reply to 3 · files read]";
    let answer = format!(
        "Reading.\n{}",
        stored_call("files", json!({"type": "read", "path": "a.md"}))
    );
    for (verb, key) in [("recall", "messages"), ("rows", "rows")] {
        let given = json!({key: [
            {"id": 1, "role": "assistant", "content": answer},
            {"id": 2, "role": "user", "content": format!("[from files · msg 3]\n{tag}\n{old}")},
        ], "total": 2});
        let row = format!("[reply to 20 · ai {verb}]\n{given}");
        for id in ids().into_iter().filter(|i| *i != DEFAULT_ID) {
            let d = by_id(id);
            let mut want = given.clone();
            want[key][0]["content"] = json!(format!(
                "Reading.\n{}",
                d.write(Say::Calls(std::slice::from_ref(&call)))
                    .expect("a call")
            ));
            want[key][1]["content"] =
                json!(format!("[from files · msg 3]\n{tag}\n{}", reply(d, &old)));
            assert_eq!(
                written(d, &row, Whose::Chat).expect("written"),
                format!("[reply to 20 · ai {verb}]\n{}", reply(d, &want)),
                "{id}: {verb}"
            );
        }
    }
}

/// THE WHOLE REQUEST, AND A SWITCH OF MODEL: a history of calls and replies goes out in the
/// dialect of the moment only, a file's own JSON in it unchanged; the stored rows are not
/// touched, and back on the first dialect the request is the same bytes.
#[test]
fn a_whole_history_moves_from_dialect_to_dialect() {
    let file = "{\"name\": \"pkg\",\n \"arguments\": {\"a\": [1, 2]}}\n";
    let rows = vec![
        json!({"id": 1, "role": "user", "content": "hi", "attributes": {"source": "client-1"}}),
        json!({"id": 2, "role": "assistant", "content": format!("Ok.\n{}\n{}",
            stored_call("files", json!({"type": "read", "path": "package.json", "limit": 20})),
            stored_call("files", json!({"type": "write", "path": "x", "bytes": file})))}),
        json!({"id": 3, "role": "user", "content": stored_row(), "attributes": {"source": "ai"}}),
        json!({"id": 4, "role": "user", "content": format!("[reply to 30 · files read]\n{}", json!({"text": file})),
            "attributes": {"source": "ai"}}),
    ];
    let kept = rows.clone();
    let send_as = |id: &str| {
        let decl = of(id);
        let (sent, fault) = map::capture(|| map::messages(decl, "ai", &rows));
        assert_eq!(fault, None, "{id}");
        assert_eq!(super::pass::mixed_forms(decl, &sent, &[]), None, "{id}");
        sent
    };
    let first = send_as(DEFAULT_ID);
    for id in ids().into_iter().filter(|i| *i != DEFAULT_ID) {
        let d = by_id(id);
        let sent = send_as(id);
        assert_eq!(sent, send_as(id), "{id}: the same bytes again");
        let whole: String = sent.iter().filter_map(|m| m["content"].as_str()).collect();
        // no reply is left as the bare JSON line a row stores
        for line in whole.lines().filter(|l| l.starts_with(['{', '['])) {
            let bare = serde_json::from_str::<Value>(line).is_ok_and(|v| v.is_object());
            // a form that has no frame shows a reply as its JSON, under our header
            let framed = reply(d, &json!({"a": 1})) == json!({"a": 1}).to_string()
                || reply(d, &json!({"a": 1})).lines().count() > 1
                || whole.contains(&format!("\n{line}\n```"));
            assert!(!bare || framed, "{id}: {line}");
        }
        assert_eq!(
            sent[3]["content"],
            format!(
                "[reply to 30 · files read]\n{}",
                reply(d, &json!({"text": file}))
            ),
            "{id}: the file"
        );
    }
    assert_eq!(send_as(DEFAULT_ID), first, "back: the same bytes");
    assert_eq!(rows, kept, "the rows are not touched");
}

/// A CALL SHOWN CUT SAYS SO (#1322): the note of a held reply offers the call that produced it
/// to be sent again as it stands only when it stands whole.
#[test]
fn a_call_shown_cut_is_not_offered_to_be_sent_as_it_is() {
    let note = |command: &str| {
        let payload = json!({"type": "run", "command": command});
        let note = super::stored::resend("exec", &payload);
        let calls = crate::dialect::scan(Grammar::shipped(), &note);
        assert_eq!(calls.len(), 1, "{note}");
        let said = note[calls[0].end..].to_string();
        (note, said)
    };
    let (whole, said) = note("ls");
    assert!(whole.starts_with(&stored_call(
        "exec",
        json!({"type": "run", "command": "ls"})
    )));
    let (cut, said_cut) = note(&"ls; ".repeat(100));
    assert!(cut.contains("ls; \u{2026}\""), "{cut}");
    assert_ne!(said_cut, said, "nothing says that it is cut");
}

/// WHAT A BIG REPLY IS MEASURED ON is what the chat's model reads of it.
#[test]
fn a_replys_size_is_the_size_of_the_text_read() {
    let v = json!({"rows": (0..50).map(|i| json!({"k": i, "v": "x"})).collect::<Vec<_>>()});
    for id in ids() {
        let d = by_id(id);
        let measured = super::stored::reply(d, "read", &v).expect("measured");
        let read =
            written(d, &format!("[reply to 1 · files read]\n{v}"), Whose::Chat).expect("read");
        if id == DEFAULT_ID {
            assert_eq!(measured, crate::tool_parse::render_reply(&v));
        } else {
            assert_eq!(
                read,
                format!("[reply to 1 · files read]\n{measured}"),
                "{id}"
            );
        }
    }
}
