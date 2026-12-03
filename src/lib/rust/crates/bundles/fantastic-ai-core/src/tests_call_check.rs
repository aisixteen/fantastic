//! The CALL CHECKER (#854): what a model wrote as a call that is not one. A call is
//! `<call>{json}</call>` (our form) or the model's own dialect's form; the checker reports
//! a call inside a wrapper tag, a wrapper that holds no call, a call in the old tag form
//! and a bare JSON call object, each with the call to write instead, in the model's own
//! dialect.

use super::{check, risky, MAX_REPORTS};
use crate::dialect::{by_id, Dialect, DEFAULT_ID};
use crate::model_format::texts::{FORM, REPORT_JSON, REPORT_TAGS, REPORT_WRAPPED};
use crate::think::without_thinking;
use crate::tool_parse::calls_of;
use serde_json::json;

const SEND: &str = "<call>{\"name\":\"send\",\"arguments\":{\"routing\":{\"target_id\":\"files\"},\"payload\":{\"type\":\"reflect\"}}}</call>";
const DONE: &str = "<call>{\"name\":\"done\",\"arguments\":{}}</call>";

fn ours() -> &'static Dialect {
    by_id(DEFAULT_ID)
}

fn check_ours(answer: &str, ran: usize) -> Vec<String> {
    check(answer, ran, ours())
}

#[test]
fn a_call_inside_a_wrapper_is_refused_with_the_bare_rewrite() {
    let answer = format!("I'll look at the files agent.\n<tool_call>{SEND}</tool_call>");
    assert!(calls_of(&answer).is_empty(), "a wrapped call is not dispatched");
    let r = check_ours(&answer, 0);
    assert_eq!(r.len(), 1, "{r:?}");
    let want_caret = format!("  ^~~~~~~~~~~ {REPORT_WRAPPED}");
    assert!(r[0].starts_with("[malformed call — nothing ran] line 2, col 1:\n  <tool_call>"), "{}", r[0]);
    assert!(r[0].contains(&want_caret), "{}", r[0]);
    assert!(r[0].contains(&format!("write it as:\n{SEND}")), "{}", r[0]);
    assert!(r[0].ends_with(FORM), "{}", r[0]);
    // the quote in the report cannot arm the reader
    assert!(calls_of(&r[0]).is_empty() || !r[0].contains("<tool_call><call>"), "{}", r[0]);
}

/// The wrapper is any tag, not a fixed list of names.
#[test]
fn a_call_inside_an_arbitrary_tag_is_refused() {
    let r = &check_ours(&format!("<foo>\n{SEND}\n</foo>"), 0)[0];
    assert!(r.starts_with("[malformed call — nothing ran] line 1, col 1:\n  <foo>\n  ^~~~~ "), "{r}");
    assert!(r.contains(&format!("write it as:\n{SEND}")), "{r}");
}

/// The form to write keeps each argument where the model wrote it: a routing name inside
/// the payload is the target's argument and stays in the payload.
#[test]
fn a_wrapped_call_keeps_a_payload_routing_name_in_its_payload() {
    let call = "<call>{\"name\":\"send\",\"arguments\":{\"routing\":{\"target_id\":\"kernel\",\"title\":\"drop worker\"},\"payload\":{\"type\":\"delete_agent\",\"id\":\"worker\",\"title\":\"old\"}}}</call>";
    let r = &check_ours(&format!("<tool_call>{call}</tool_call>"), 0)[0];
    assert!(r.contains(&format!("write it as:\n{call}")), "{r}");
}

/// The call to write instead is written in the model's own dialect.
/// A wrapped call with a fault inside is refused too, and the fault is named.
#[test]
fn a_malformed_call_inside_a_wrapper_names_its_fault() {
    let answer = "<tool_call><call>{\"name\":\"send\",\"arguments\":{\"routing\":</call></tool_call>";
    let r = &check_ours(answer, 0)[0];
    assert!(r.contains("also: the call inside does not parse"), "{r}");
    assert!(!r.contains("write it as:"), "{r}");
}

/// A native model that writes OUR form in its prose: reported, rewritten in its dialect,
/// and gone from the stored prose, so nothing dispatches it.
#[test]
fn a_native_models_call_in_our_form_is_reported_and_not_stored() {
    let qwen = by_id("qwen3");
    let (kept, reports) = super::other_form(qwen, &format!("Doing it.\n{SEND}\nThanks."));
    assert_eq!(kept, "Doing it.\n\nThanks.");
    assert_eq!(reports.len(), 1, "{reports:?}");
    assert!(reports[0].contains("write it as:") && !reports[0].contains("write it as:\n<call>"), "{}", reports[0]);
    let (kept, reports) = super::other_form(qwen, "no call here");
    assert!(reports.is_empty() && kept == "no call here");
}

#[test]
fn the_rewrite_is_in_the_models_own_dialect() {
    let qwen = by_id("qwen3");
    let r = &check(&format!("<function_calls>{SEND}</function_calls>"), 0, qwen)[0];
    let own = (qwen.render)(&[crate::dialect::Call {
        name: "send".into(),
        arguments: json!({"routing": {"target_id": "files"}, "payload": {"type": "reflect"}}),
    }])
    .unwrap();
    assert!(r.contains(&format!("write it as:\n{own}")), "{r}");
    assert!(!r.contains("write it as:\n<call>"), "{r}");
}

#[test]
fn a_call_in_the_old_tag_form_is_reported_with_the_json_form() {
    let r = check_ours("<call name=\"done\"></call>", 0);
    assert_eq!(r.len(), 1, "{r:?}");
    assert!(r[0].starts_with("[malformed call — nothing ran] line 1, col 1:\n  "), "{}", r[0]);
    assert!(r[0].contains(REPORT_TAGS), "{}", r[0]);
    assert!(r[0].contains(&format!("write it as:\n{DONE}")), "{}", r[0]);
}

#[test]
fn a_bare_json_call_is_reported_with_the_form_to_write() {
    let r = &check_ours(
        "{\"name\": \"send\", \"arguments\": {\"routing\": {\"target_id\": \"files\"}, \"payload\": {\"type\": \"list\", \"path\": \".\"}}}",
        0,
    )[0];
    assert!(r.contains(REPORT_JSON), "{r}");
    assert!(
        r.contains("write it as:\n<call>{\"name\":\"send\",\"arguments\":{\"routing\":{\"target_id\":\"files\"},\"payload\":{\"type\":\"list\",\"path\":\".\"}}}</call>"),
        "{r}"
    );
}

#[test]
fn prose_and_good_calls_get_no_report() {
    for answer in [
        "All done, the file is written.",
        "3 < 4 > 2, and a<b and c>d.",
        DONE,
        "Use <b>bold</b>.",
        "<br/>",
        "stray </invoke>",
        "```html\n<div>\n```\nok",
    ] {
        assert!(check_ours(answer, 0).is_empty(), "{answer}");
    }
}

/// What a call holds is never checked: quoted calls, tags, JSON objects.
#[test]
fn what_a_call_holds_is_never_checked() {
    let good = "<call>{\"name\":\"send\",\"arguments\":{\"routing\":{\"target_id\":\"notes\"},\"payload\":{\"type\":\"write\",\"path\":\"x.md\",\"bytes\":\"<send>no</send> </call> {\\\"name\\\": \\\"send\\\"} <tool_call>\"}}}</call>";
    assert!(check_ours(good, 1).is_empty(), "{:?}", check_ours(good, 1));
    let q = "<call>{\"name\":\"send\",\"arguments\":{\"routing\":{\"target_id\":\"x\"},\"payload\":{\"type\":\"y\"}}}</call>";
    let quoted = crate::tool_parse::render_call(&crate::dialect::Call {
        name: "send".into(),
        arguments: json!({"routing": {"target_id": "kernel"}, "payload": {"type": "spawn", "task": q}}),
    });
    assert!(check_ours(&quoted, 1).is_empty());
}

#[test]
fn the_report_says_the_other_calls_ran() {
    let answer = format!("{SEND}\n<tool_call>{SEND}</tool_call>");
    assert_eq!(calls_of(&answer).len(), 1);
    let reports = check_ours(&answer, 1);
    assert_eq!(reports.len(), 1, "{reports:?}");
    assert!(reports[0].starts_with("[malformed call — nothing ran] line 2, col 1:"));
    assert!(reports[0].ends_with("The other call of this answer ran — its reply is in this batch; do not write it again."));
    assert!(check_ours(&answer, 2)[0].ends_with(
        "The other 2 calls of this answer ran — their replies are in this batch; do not write them again."
    ));
}

#[test]
fn reports_are_capped() {
    let answer = (0..5).map(|i| format!("<call name=\"done\">{i}</call>")).collect::<Vec<_>>().join("\n");
    let reports = check_ours(&answer, 0);
    assert_eq!(reports.len(), MAX_REPORTS);
    assert!(reports[MAX_REPORTS - 1].ends_with("(2 more malformed calls not shown.)"));
}

#[test]
fn a_long_line_is_windowed_and_the_caret_follows() {
    let answer = format!("{}<call name=\"done\"></call>", "x".repeat(100));
    let r = &check_ours(&answer, 0)[0];
    let lines: Vec<&str> = r.split('\n').collect();
    let (quoted, caret) = (lines[1], lines[2]);
    assert!(quoted.starts_with("  …") && caret.trim_start().starts_with('^'));
    let q = quoted.chars().position(|c| c == '<').expect("the tag's <");
    let k = caret.chars().position(|c| c == '^').expect("^");
    assert_eq!(q, k, "{quoted}\n{caret}");
}

#[test]
fn a_multibyte_line_keeps_the_caret_under_the_token() {
    // byte offsets differ from char columns here; the report counts chars
    let r = &check_ours("é→ <call name=\"done\"></call>", 0)[0];
    assert!(r.starts_with("[malformed call — nothing ran] line 1, col 4:\n  é→ "), "{r}");
    assert!(r.contains("\n     ^~~~~"), "{r}");
}

/// An answer with no call at all whose tag is left open names the wrapper and shows the
/// form to write and the done line.
#[test]
fn an_empty_wrapper_gets_the_wrapper_report() {
    let r = check_ours("<tool_call>\n<function_calls>\n<function_calls>\n</function_calls>", 0);
    assert_eq!(r.len(), 1, "{r:?}");
    assert!(r[0].starts_with("[malformed call — nothing ran] line 1, col 1:\n  <tool_call>\n  ^~~~~~~~~~~ "), "{}", r[0]);
    assert!(r[0].contains("`<tool_call>` holds no call"), "{}", r[0]);
    assert!(r[0].contains("write it as:\n<call>{\"name\":\"send\""), "{}", r[0]);
    assert!(r[0].contains(&format!("If it is finished, end the chain explicitly: {DONE}")), "{}", r[0]);
}

#[test]
fn an_open_wrapper_after_prose_is_named() {
    let r = &check_ours("I'll look at the files.\n<tool_call>", 0)[0];
    assert!(r.starts_with("[malformed call — nothing ran] line 2, col 1:\n  <tool_call>"), "{r}");
}

/// A wrapper is only a wrapper while it is open: a closed one with no call in it is
/// nothing to report.
#[test]
fn a_closed_empty_wrapper_is_not_reported() {
    assert!(check_ours("<tool_call></tool_call>", 0).is_empty());
}

/// A closed tag before a call wraps nothing: the call runs and nothing is reported.
#[test]
fn a_call_after_a_closed_tag_is_not_wrapped() {
    let answer = format!("<b>x</b> {SEND}");
    assert_eq!(calls_of(&answer).len(), 1);
    assert!(check_ours(&answer, 1).is_empty());
}

/// Thinking is stripped before the answer is read: a call after `</think>` runs, and one
/// inside `<think>` is not an answer call at all.
#[test]
fn a_call_after_think_runs_and_one_inside_think_does_not() {
    let answer = format!("<think>plan {SEND}</think>\n{SEND}");
    let stripped = without_thinking(&answer);
    assert_eq!(calls_of(&stripped).len(), 1);
    assert!(check_ours(&stripped, 1).is_empty());
}

/// A tag-shaped token in inline code or a fence is code, not a wrapper.
#[test]
fn code_is_not_a_wrapper() {
    for prose in ["The helper returns `Vec<String>`.", "```html\n<div>\n```", "if a<b and c>d then", "line `line<br>` ends"] {
        let answer = format!("{prose}\n{SEND}");
        assert_eq!(calls_of(&answer).len(), 1, "{prose}");
        assert!(check_ours(&answer, 1).is_empty(), "{prose}: {:?}", check_ours(&answer, 1));
    }
    assert!(check_ours("returns `Vec<String>` and nothing else", 0).is_empty());
}

/// A backtick inside a call's argument must not open a code span that runs on past the
/// call and hides a wrapper after it.
#[test]
fn a_backtick_inside_a_call_argument_does_not_hide_a_wrapper_after_it() {
    let answer = format!(
        "<call>{{\"name\":\"send\",\"arguments\":{{\"routing\":{{\"target_id\":\"a\"}},\"payload\":{{\"type\":\"run\",\"cmd\":\"echo `x\"}}}}}}</call>\n<tool_call>`y` {SEND}</tool_call>"
    );
    assert_eq!(calls_of(&answer).len(), 1);
    let r = check_ours(&answer, 1);
    assert_eq!(r.len(), 1, "{r:?}");
    assert!(r[0].starts_with("[malformed call — nothing ran] line 2, col 1:\n  <tool_call>"), "{}", r[0]);
    assert!(r[0].ends_with("The other call of this answer ran — its reply is in this batch; do not write it again."), "{}", r[0]);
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
    assert_eq!(risky(&a("cd wt && git stash && cargo test && git stash pop")), Some("git stash"));
    assert_eq!(risky(&a("git -C /w/x stash")), Some("git stash"));
    assert_eq!(risky(&a("git reset --hard origin/main")), Some("git reset --hard"));
    assert_eq!(risky(&a("git reset --soft HEAD~1")), None);
    assert_eq!(risky(&a("git clean -fdx")), Some("git clean -f"));
    assert_eq!(risky(&a("git push --force origin b")), Some("git push --force"));
    assert_eq!(risky(&a("git push -u origin b")), None);
    assert_eq!(risky(&a("rm -rf target")), Some("rm -rf"));
    assert_eq!(risky(&a("rm -fR target")), Some("rm -rf"));
    assert_eq!(risky(&a("rm -r -f target")), Some("rm -rf"));
    assert_eq!(risky(&a("rm -f x")), None);
    assert_eq!(risky(&a("cargo test -p fantastic-ai-core")), None);
    let write = vec![("type".to_string(), json!("write")), ("bytes".to_string(), json!("git stash"))];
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
    let answer = "<tool_call><call>{\"name\":\"send\",\"arguments\":{\"routing\":{\"target_id\":\"exec\"},\"payload\":{\"type\":\"start\",\"command\":\"sh\",\"args\":[\"-c\",\"cd wt && git stash && cargo test\"]}}}</call></tool_call>";
    let r = &check_ours(answer, 0)[0];
    assert!(r.contains("careful: this command runs `git stash`"), "{r}");
    let form = r.split_once("write it as:\n").unwrap().1;
    assert!(!form.contains("git stash"), "{r}");
    assert!(form.contains("\"command\":\"LEFT OUT — write the command yourself\""), "{r}");
    assert!(form.contains("\"routing\":{\"target_id\":\"exec\"}"), "{r}");
}

/// #255: an exec call with rm -rf is shown without its command, also from a bare JSON call.
#[test]
fn a_bare_json_exec_call_with_rm_rf_is_shown_without_its_command() {
    let answer = "{\"name\": \"send\", \"arguments\": {\"routing\": {\"target_id\": \"exec\"}, \"payload\": {\"type\": \"run\", \"command\": \"rm\", \"args\": [\"-rf\", \"/tmp/x\"]}}}";
    let r = &check_ours(answer, 0)[0];
    assert!(r.contains("careful: this command runs `rm -rf`,"), "{r}");
    let form = r.split_once("write it as:\n").unwrap().1;
    assert!(!form.contains("-rf"), "{r}");
}

/// #255: a harmless exec call is still rewritten whole, with no careful line.
#[test]
fn a_harmless_exec_call_is_still_rewritten_whole() {
    let answer = "<tool_call><call>{\"name\":\"send\",\"arguments\":{\"routing\":{\"target_id\":\"exec\"},\"payload\":{\"type\":\"start\",\"command\":\"sh\",\"args\":[\"-c\",\"cargo test -p fantastic-ai-core\"]}}}</call></tool_call>";
    let r = &check_ours(answer, 0)[0];
    assert!(!r.contains("careful:"), "{r}");
    let form = r.split_once("write it as:\n").unwrap().1;
    assert!(form.contains("cargo test -p fantastic-ai-core"), "{r}");
}
