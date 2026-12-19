//! The CALL CHECKER (#854): what a model wrote as a call that is not one. A call is
//! `{json}` (our form) or the model's own dialect's form; the checker reports
//! a call inside a wrapper tag, a wrapper that holds no call
//! and a bare JSON call object, each with the call to write instead, in the model's own
//! dialect.
//!
//! The tests of our own form run under both call grammars (#760): each answer and each
//! call in an expected text is written in the shipped set and read through [`t`]; the
//! report texts (`REPORT_*`, `FORM`) are resource texts and stay as they are. The tests of
//! a native dialect run under the shipped set only.

use super::{check, risky, MAX_REPORTS};
use crate::dialect::by_id;
use crate::dialect::written::{closer, opener, NATIVE_ID};
use crate::grammar::sets::{call_in, in_set, json_of, sets};
use crate::grammar::Grammar;
use crate::model_format::texts::{FORM, REPORT_JSON, REPORT_WRAPPED};
use crate::think::without_thinking;
use crate::tool_parse::calls_of;
use serde_json::json;

const SEND: &str = "{\"name\":\"send\",\"arguments\":{\"routing\":{\"target_id\":\"files\"},\"payload\":{\"type\":\"reflect\"}}}";
const DONE: &str = "{\"name\":\"done\",\"arguments\":{}}";

/// The opener of a wrapper block of a native dialect (the call checker's wrapper tag), as that
/// dialect writes it.
fn open() -> String {
    opener(NATIVE_ID)
}

/// Its closer.
fn shut() -> String {
    closer(NATIVE_ID)
}

/// `inner` between the wrapper's opener and closer.
fn wrap(inner: &str) -> String {
    format!("{}{inner}{}", open(), shut())
}

/// The caret line under a tag of `tag`'s width.
fn carets(tag: &str) -> String {
    format!("^{}", "~".repeat(tag.len() - 1))
}

/// `text`, written in the shipped set, as `g` writes it.
fn t(g: &Grammar, text: &str) -> String {
    in_set(g, text)
}

/// The reports on `answer` (written in the shipped set) in our own form under `g`.
fn check_ours(g: &'static Grammar, answer: impl AsRef<str>, ran: usize) -> Vec<String> {
    check(&t(g, answer.as_ref()), ran, json_of(g))
}

#[test]
fn a_call_inside_a_wrapper_is_refused_with_the_bare_rewrite() {
    for g in sets() {
        let answer = t(g, &format!("I'll look at the files agent.\n{}", wrap(SEND)));
        assert!(
            calls_of(g, &answer).is_empty(),
            "a wrapped call is not dispatched"
        );
        let r = check_ours(g, &answer, 0);
        assert_eq!(r.len(), 1, "{r:?}");
        let want_caret = format!("  {} {REPORT_WRAPPED}", carets(&open()));
        assert!(
            r[0].starts_with(&format!(
                "[malformed call — nothing ran] line 2, col 1:\n  {}",
                open()
            )),
            "{}",
            r[0]
        );
        assert!(r[0].contains(&want_caret), "{}", r[0]);
        assert!(
            r[0].contains(&t(g, &format!("write it as:\n{SEND}"))),
            "{}",
            r[0]
        );
        assert!(r[0].ends_with(FORM), "{}", r[0]);
        // the quote in the report cannot arm the reader
        assert!(
            calls_of(g, &r[0]).is_empty()
                || !r[0].contains(&t(g, &format!("{}{{\"name\"", open()))),
            "{}",
            r[0]
        );
    }
}

/// A wrapper is one of the active form's own call markers (#1243): any other tag is prose,
/// so a call after or inside it is dispatched and nothing is refused.
#[test]
fn a_tag_that_is_no_call_marker_is_prose() {
    for g in sets() {
        for prose in [
            "I see <div> here",
            "<foo>",
            "<bar>",
            "<function_calls>",
            "<tool_use>",
            "a < b and <b>bold",
        ] {
            let answer = t(g, &format!("{prose}\n{SEND}"));
            assert_eq!(calls_of(g, &answer).len(), 1, "{prose}");
            assert!(
                check_ours(g, &answer, 1).is_empty(),
                "{prose}: {:?}",
                check_ours(g, &answer, 1)
            );
            let alone = format!("{prose} and nothing else");
            assert!(
                check_ours(g, &alone, 0).is_empty(),
                "{alone}: {:?}",
                check_ours(g, &alone, 0)
            );
        }
        let wrapped = t(g, &format!("<foo>\n{SEND}\n</foo>"));
        assert_eq!(calls_of(g, &wrapped).len(), 1);
        assert!(check_ours(g, &wrapped, 1).is_empty());
    }
}

/// The form to write keeps each argument where the model wrote it: a routing name inside
/// the payload is the target's argument and stays in the payload.
#[test]
fn a_wrapped_call_keeps_a_payload_routing_name_in_its_payload() {
    for g in sets() {
        let call = "{\"name\":\"send\",\"arguments\":{\"routing\":{\"target_id\":\"kernel\",\"title\":\"drop worker\"},\"payload\":{\"type\":\"delete_agent\",\"id\":\"worker\",\"title\":\"old\"}}}";
        let r = &check_ours(g, &wrap(call), 0)[0];
        assert!(r.contains(&t(g, &format!("write it as:\n{call}"))), "{r}");
    }
}

/// The call to write instead is written in the model's own dialect.
/// A wrapped call with a fault inside is refused too, and the fault is named.
#[test]
fn a_malformed_call_inside_a_wrapper_names_its_fault() {
    for g in sets() {
        let answer = wrap("{\"name\":\"send\",\"arguments\":{\"routing\":");
        let r = &check_ours(g, &answer, 0)[0];
        assert!(r.contains("also: the call inside does not parse"), "{r}");
        assert!(
            !r.contains('{') || !r.contains("{form}") && !r.contains("{done}"),
            "unfilled filler: {r}"
        );
        assert!(!r.contains("write it as:"), "{r}");
    }
}

/// A native model that writes OUR form in its prose: reported, rewritten in its dialect,
/// and gone from the stored prose, so nothing dispatches it.
#[test]
fn a_native_models_call_in_our_form_is_reported_and_not_stored() {
    let qwen = by_id("qwen3");
    let (kept, reports) = super::other_form(qwen, &format!("Doing it.\n{SEND}\nThanks."));
    assert_eq!(kept, "Doing it.\n\nThanks.");
    assert_eq!(reports.len(), 1, "{reports:?}");
    assert!(
        reports[0].contains("write it as:") && !reports[0].contains("write it as:\n{\"name\""),
        "{}",
        reports[0]
    );
    let (kept, reports) = super::other_form(qwen, "no call here");
    assert!(reports.is_empty() && kept == "no call here");
}

#[test]
fn the_rewrite_is_in_the_models_own_dialect() {
    let qwen = by_id("qwen3");
    let r = &check(&wrap(SEND), 0, qwen)[0];
    let own = (qwen.render)(&[crate::dialect::Call {
        name: "send".into(),
        arguments: json!({"routing": {"target_id": "files"}, "payload": {"type": "reflect"}}),
    }])
    .unwrap();
    assert!(r.contains(&format!("write it as:\n{own}")), "{r}");
    assert!(!r.contains("write it as:\n{\"name\""), "{r}");
}

#[test]
fn a_json_call_in_another_shape_is_reported_with_the_form_to_write() {
    for g in sets() {
        let r = &check_ours(
            g,
            "{\"tool\": \"send\", \"parameters\": {\"routing\": {\"target_id\": \"files\"}, \"payload\": {\"type\": \"list\", \"path\": \".\"}}}",
            0,
        )[0];
        assert!(r.contains(REPORT_JSON), "{r}");
        assert!(
            r.contains(&t(g, "write it as:\n{\"name\":\"send\",\"arguments\":{\"routing\":{\"target_id\":\"files\"},\"payload\":{\"type\":\"list\",\"path\":\".\"}}}")),
            "{r}"
        );
    }
}

#[test]
fn prose_and_good_calls_get_no_report() {
    let stray = format!("stray {}", Grammar::shipped().call_close());
    for g in sets() {
        for answer in [
            "All done, the file is written.",
            "3 < 4 > 2, and a<b and c>d.",
            DONE,
            "Use <b>bold</b>.",
            "<br/>",
            stray.as_str(),
            "```html\n<div>\n```\nok",
        ] {
            assert!(check_ours(g, answer, 0).is_empty(), "{answer}");
        }
    }
}

/// What a call holds is never checked: quoted calls, tags, JSON objects.
#[test]
fn what_a_call_holds_is_never_checked() {
    for g in sets() {
        let good = json!({"name": "send", "arguments": {"routing": {"target_id": "notes"}, "payload": {"type": "write", "path": "x.md", "bytes": format!("<send>no</send> </call> {{\"name\": \"send\"}} {}", open())}}}).to_string();
        assert!(
            check_ours(g, &good, 1).is_empty(),
            "{:?}",
            check_ours(g, &good, 1)
        );
        let q = t(g, "{\"name\":\"send\",\"arguments\":{\"routing\":{\"target_id\":\"x\"},\"payload\":{\"type\":\"y\"}}}");
        let quoted = crate::tool_parse::render_call(
            g,
            &call_in(
                g,
                &crate::dialect::Call {
                    name: "send".into(),
                    arguments: json!({"routing": {"target_id": "kernel"}, "payload": {"type": "spawn", "task": q}}),
                },
            ),
        );
        assert!(check_ours(g, &quoted, 1).is_empty());
    }
}

#[test]
fn the_report_says_the_other_calls_ran() {
    for g in sets() {
        let answer = t(g, &format!("{SEND}\n{}", wrap(SEND)));
        assert_eq!(calls_of(g, &answer).len(), 1);
        let reports = check_ours(g, &answer, 1);
        assert_eq!(reports.len(), 1, "{reports:?}");
        assert!(reports[0].starts_with("[malformed call — the other calls ran] line 2, col 1:"));
        assert!(reports[0].ends_with("The other call of this answer ran — its reply is in this batch; do not write it again."));
        assert!(check_ours(g, &answer, 2)[0].ends_with(
            "The other 2 calls of this answer ran — their replies are in this batch; do not write them again."
        ));
    }
}

#[test]
fn reports_are_capped() {
    for g in sets() {
        let answer = (0..5)
            .map(|i| format!("{{\"tool\":\"done\",\"parameters\":{{\"n\":{i}}}}}"))
            .collect::<Vec<_>>()
            .join("\n");
        let reports = check_ours(g, &answer, 0);
        assert_eq!(reports.len(), MAX_REPORTS);
        assert!(reports[MAX_REPORTS - 1].ends_with("(2 more malformed calls not shown.)"));
    }
}

#[test]
fn a_long_line_is_windowed_and_the_caret_follows() {
    for g in sets() {
        let answer = t(
            g,
            &format!(
                "{}{{\"tool\":\"done\",\"parameters\":{{}}}}",
                "x".repeat(100)
            ),
        );
        let r = &check_ours(g, &answer, 0)[0];
        let lines: Vec<&str> = r.split('\n').collect();
        let (quoted, caret) = (lines[1], lines[2]);
        assert!(quoted.starts_with("  …") && caret.trim_start().starts_with('^'));
        let q = quoted
            .chars()
            .position(|c| c == '{')
            .expect("the object's {");
        let k = caret.chars().position(|c| c == '^').expect("^");
        assert_eq!(q, k, "{quoted}\n{caret}");
    }
}

#[test]
fn a_multibyte_line_keeps_the_caret_under_the_token() {
    for g in sets() {
        // byte offsets differ from char columns here; the report counts chars
        let r = &check_ours(g, "é→ {\"tool\":\"done\",\"parameters\":{}}", 0)[0];
        assert!(
            r.starts_with("[malformed call — nothing ran] line 1, col 4:\n  é→ "),
            "{r}"
        );
        assert!(r.contains("\n     ^~~~~"), "{r}");
    }
}

/// An answer with no call at all whose tag is left open names the wrapper and shows the
/// form to write and the done line.
#[test]
fn an_empty_wrapper_gets_the_wrapper_report() {
    for g in sets() {
        let (o, c) = (open(), shut());
        let r = check_ours(g, &format!("{o}\n{o}\n{o}\n{c}"), 0);
        assert_eq!(r.len(), 1, "{r:?}");
        assert!(
            r[0].starts_with(&format!(
                "[malformed call — nothing ran] line 1, col 1:\n  {o}\n  {} ",
                carets(&o)
            )),
            "{}",
            r[0]
        );
        assert!(r[0].contains(&format!("`{o}` holds no call")), "{}", r[0]);
        assert!(
            r[0].contains(&t(g, "write it as:\n{\"name\":\"send\"")),
            "{}",
            r[0]
        );
        assert!(
            r[0].contains(&format!(
                "If it is finished, end the chain explicitly: {}",
                t(g, DONE)
            )),
            "{}",
            r[0]
        );
    }
}

#[test]
fn an_open_wrapper_after_prose_is_named() {
    for g in sets() {
        let r = &check_ours(g, &format!("I'll look at the files.\n{}", open()), 0)[0];
        assert!(
            r.starts_with(&format!(
                "[malformed call — nothing ran] line 2, col 1:\n  {}",
                open()
            )),
            "{r}"
        );
    }
}

/// A wrapper is only a wrapper while it is open: a closed one with no call in it is
/// nothing to report.
#[test]
fn a_closed_empty_wrapper_is_not_reported() {
    for g in sets() {
        assert!(check_ours(g, &wrap(""), 0).is_empty());
    }
}

/// A closed tag before a call wraps nothing: the call runs and nothing is reported.
#[test]
fn a_call_after_a_closed_tag_is_not_wrapped() {
    for g in sets() {
        let answer = t(g, &format!("<b>x</b> {SEND}"));
        assert_eq!(calls_of(g, &answer).len(), 1);
        assert!(check_ours(g, &answer, 1).is_empty());
    }
}

/// Thinking is stripped before the answer is read: a call after `</think>` runs, and one
/// inside `<think>` is not an answer call at all.
#[test]
fn a_call_after_think_runs_and_one_inside_think_does_not() {
    for g in sets() {
        let answer = t(g, &format!("<think>plan {SEND}</think>\n{SEND}"));
        let stripped = without_thinking(g, &answer);
        assert_eq!(calls_of(g, &stripped).len(), 1);
        assert!(check_ours(g, &stripped, 1).is_empty());
    }
}

/// A tag-shaped token in inline code or a fence is code, not a wrapper.
#[test]
fn code_is_not_a_wrapper() {
    for g in sets() {
        for prose in [
            "The helper returns `Vec<String>`.",
            "```html\n<div>\n```",
            "if a<b and c>d then",
            "line `line<br>` ends",
        ] {
            let answer = t(g, &format!("{prose}\n{SEND}"));
            assert_eq!(calls_of(g, &answer).len(), 1, "{prose}");
            assert!(
                check_ours(g, &answer, 1).is_empty(),
                "{prose}: {:?}",
                check_ours(g, &answer, 1)
            );
        }
        assert!(check_ours(g, "returns `Vec<String>` and nothing else", 0).is_empty());
    }
}

/// A backtick inside a call's argument must not open a code span that runs on past the
/// call and hides a wrapper after it.
#[test]
fn a_backtick_inside_a_call_argument_does_not_hide_a_wrapper_after_it() {
    for g in sets() {
        let answer = t(g, &format!(
            "{{\"name\":\"send\",\"arguments\":{{\"routing\":{{\"target_id\":\"a\"}},\"payload\":{{\"type\":\"run\",\"cmd\":\"echo `x\"}}}}}}\n{}",
            wrap(&format!("`y` {SEND}"))
        ));
        assert_eq!(calls_of(g, &answer).len(), 1);
        let r = check_ours(g, &answer, 1);
        assert_eq!(r.len(), 1, "{r:?}");
        assert!(
            r[0].starts_with(&format!(
                "[malformed call — the other calls ran] line 2, col 1:\n  {}",
                open()
            )),
            "{}",
            r[0]
        );
        assert!(r[0].ends_with("The other call of this answer ran — its reply is in this batch; do not write it again."), "{}", r[0]);
    }
}

/// #255: each destructive pattern is named; benign commands and other verbs are not.
#[test]
fn risky_names_each_destructive_pattern() {
    let a = |line: &str| {
        vec![
            ("type".to_string(), json!("start")),
            ("command".to_string(), json!("sh")),
            ("args".to_string(), json!(["-c", line])),
        ]
    };
    assert_eq!(
        risky(&a("cd wt && git stash && cargo test && git stash pop")),
        Some("git stash")
    );
    assert_eq!(risky(&a("git -C /w/x stash")), Some("git stash"));
    assert_eq!(
        risky(&a("git reset --hard origin/main")),
        Some("git reset --hard")
    );
    assert_eq!(risky(&a("git reset --soft HEAD~1")), None);
    assert_eq!(risky(&a("git clean -fdx")), Some("git clean -f"));
    assert_eq!(
        risky(&a("git push --force origin b")),
        Some("git push --force")
    );
    assert_eq!(risky(&a("git push -u origin b")), None);
    assert_eq!(risky(&a("rm -rf target")), Some("rm -rf"));
    assert_eq!(risky(&a("rm -fR target")), Some("rm -rf"));
    assert_eq!(risky(&a("rm -r -f target")), Some("rm -rf"));
    assert_eq!(risky(&a("rm -f x")), None);
    assert_eq!(risky(&a("cargo test -p fantastic-ai-core")), None);
    let write = vec![
        ("type".to_string(), json!("write")),
        ("bytes".to_string(), json!("git stash")),
    ];
    assert_eq!(risky(&write), None);
    let run = vec![
        ("type".to_string(), json!("run")),
        ("command".to_string(), json!("sh")),
        ("args".to_string(), json!(["-c", "git stash"])),
    ];
    assert_eq!(risky(&run), Some("git stash"));
}

/// #255: a wrapped exec call that stashes is not rewritten ready to run.
#[test]
fn a_wrapped_exec_call_that_stashes_is_not_rewritten_ready_to_run() {
    for g in sets() {
        let answer = wrap(
            r#"{"name":"send","arguments":{"routing":{"target_id":"exec"},"payload":{"type":"start","command":"sh","args":["-c","cd wt && git stash && cargo test"]}}}"#,
        );
        let r = &check_ours(g, &answer, 0)[0];
        assert!(r.contains("careful: this command runs `git stash`"), "{r}");
        let form = r.split_once("write it as:\n").unwrap().1;
        assert!(!form.contains("git stash"), "{r}");
        assert!(
            form.contains("\"command\":\"LEFT OUT — write the command yourself\""),
            "{r}"
        );
        assert!(
            form.contains(&t(g, "\"routing\":{\"target_id\":\"exec\"}")),
            "{r}"
        );
    }
}

/// #255: an exec call with rm -rf is shown without its command, also from a bare JSON call.
#[test]
fn a_json_exec_call_in_another_shape_with_rm_rf_is_shown_without_its_command() {
    for g in sets() {
        let answer = "{\"tool\": \"send\", \"parameters\": {\"routing\": {\"target_id\": \"exec\"}, \"payload\": {\"type\": \"run\", \"command\": \"rm\", \"args\": [\"-rf\", \"/tmp/x\"]}}}";
        let r = &check_ours(g, answer, 0)[0];
        assert!(r.contains("careful: this command runs `rm -rf`,"), "{r}");
        let form = r.split_once("write it as:\n").unwrap().1;
        assert!(!form.contains("-rf"), "{r}");
    }
}

/// #255: a harmless exec call is still rewritten whole, with no careful line.
#[test]
fn a_harmless_exec_call_is_still_rewritten_whole() {
    for g in sets() {
        let answer = wrap(
            r#"{"name":"send","arguments":{"routing":{"target_id":"exec"},"payload":{"type":"start","command":"sh","args":["-c","cargo test -p fantastic-ai-core"]}}}"#,
        );
        let r = &check_ours(g, &answer, 0)[0];
        assert!(!r.contains("careful:"), "{r}");
        let form = r.split_once("write it as:\n").unwrap().1;
        assert!(form.contains("cargo test -p fantastic-ai-core"), "{r}");
    }
}
