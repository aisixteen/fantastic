//! A broken call must have a VOICE (ported from the old `malformed_calls` tests, #854): a
//! call that cannot be read returns no call from `calls_of`, which is byte-identical to a
//! pass that emitted none — and that means "done": nothing parsed, nothing dispatched, no
//! error came back, and the run ends looking finished with the task untouched. The reader
//! ([`crate::model_format::read`]) says what is wrong, in words the router delivers
//! verbatim.

use crate::grammar::Grammar;
use serde_json::json;

use super::{calls_of, render_call};
use crate::dialect::Call;
use crate::model_format::read::read;
use crate::model_format::texts::{FAULT_NOT_A_TOOL, FAULT_NO_TARGET, HINT};
use crate::model_format::{fill, of, DEFAULT};

fn bad_of(raw: &str) -> Option<String> {
    read(raw, of(DEFAULT)).bad
}

fn send(arguments: serde_json::Value) -> String {
    render_call(Grammar::shipped(), &Call { name: "send".into(), arguments })
}

fn reflect_to(target: &str) -> String {
    send(json!({"routing": {"target_id": target}, "payload": {"type": "reflect"}}))
}

/// The advice is a PROMPT, not a diagnostic: a model reads it and retries from it. Pinned
/// as LITERAL TEXT, so "tidying" a sentence shows up as a failing test rather than as
/// silent drift.
#[test]
fn the_hint_is_verbatim() {
    assert_eq!(
        HINT,
        "The shape: {\"name\":\"send\",\"arguments\":{\"routing\":{\"target_id\":\"agent id\"},\
         \"payload\":{\"type\":\"verb\",\"path\":\"a.md\",\"bytes\":\"document, escaped as a JSON string\"}}}"
    );
}

/// A call that is not JSON: the composed sentence is the reader's, with the hint, and
/// the block is what sat between the opener and the closer, whole and defanged.
#[test]
fn the_report_is_one_composed_sentence_and_the_block() {
    let bad = bad_of("{\"name\": \"send\", \"arguments\": {oops}").expect("reported");
    let (head, block) = bad.split_once("\n\nyour block:\n").expect("a block follows");
    assert!(head.starts_with("call NOT dispatched: a call is not JSON: "), "{head}");
    assert!(head.ends_with(&format!(". Nothing ran. {HINT}")), "{head}");
    assert!(block.contains("oops"), "{block}");
    assert!(!block.contains("{\"name\"") && crate::tool_parse::calls_of(Grammar::shipped(), block).is_empty(), "the block is defanged: {block}");
}

/// PLAIN TEXT, not JSON — the model-harness path carries none in either direction, and a
/// JSON-dumped refusal shows doubled backslashes.
#[test]
fn the_body_delivered_to_the_model_is_plain_text() {
    let bad = bad_of(&send(json!({"routing": {"reply_to": "self"}, "payload": {"type": "reflect"}}))).expect("reported");
    assert!(bad.starts_with("[malformed call — nothing ran] a send names its target"), "{bad}");
    assert!(!bad.starts_with('{'));
}

/// Two broken calls are two reports, in document order: a batch of calls is answered as a
/// batch, and a model that broke two of them must see both.
#[test]
fn every_broken_call_gets_its_own_report() {
    let text = format!(
        "{}\n{}",
        send(json!({"routing": {"reply_to": "self"}, "payload": {"type": "reflect"}})),
        render_call(Grammar::shipped(), &Call { name: "nope".into(), arguments: json!({"target_id": "n"}) })
    );
    let bad = bad_of(&text).expect("reported");
    let parts: Vec<&str> = bad.split("\n\n").collect();
    assert_eq!(parts.len(), 2, "{bad}");
    assert!(parts[0].contains("a send names its target"), "{bad}");
    assert!(parts[1].contains("\"nope\" is not a tool"), "{bad}");
}

/// A pass that parsed is silent: nothing to report, nothing to nudge.
#[test]
fn a_good_pass_reports_nothing() {
    let text = reflect_to("n");
    assert_eq!(calls_of(Grammar::shipped(), &text).len(), 1);
    assert_eq!(bad_of(&text), None);
}

/// The router delivers the reader's sentence verbatim, nothing reworded on the way: the
/// refusal of a send with no target is exactly the resource text, the not-a-tool refusal
/// the filled one.
#[test]
fn the_reader_words_reach_the_model_verbatim() {
    let no_target = bad_of(&send(json!({"routing": {"reply_to": "self"}, "payload": {"type": "reflect"}}))).expect("reported");
    assert_eq!(no_target, FAULT_NO_TARGET);
    let not_a_tool = bad_of(&render_call(Grammar::shipped(), &Call { name: "nope".into(), arguments: json!({}) })).expect("reported");
    assert_eq!(not_a_tool, fill(FAULT_NOT_A_TOOL, &[("name", "nope"), ("tools", &super::TOOLS.join(", "))]));
}

/// A trailing code fence after the last call is prose, not a call: the calls before it
/// dispatch, and the fence is no fault (#177).
#[test]
fn a_trailing_fence_after_the_calls_leaves_them_dispatchable() {
    let text = format!(
        "{}\n{}\n```\n",
        send(json!({"routing": {"target_id": "exec"}, "payload": {"type": "tail", "text": "go"}})),
        render_call(Grammar::shipped(), &Call { name: "done".into(), arguments: json!({}) })
    );
    let calls = calls_of(Grammar::shipped(), &text);
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert_eq!((calls[0].name.as_str(), calls[1].name.as_str()), ("send", "done"));
    assert_eq!(bad_of(&text), None);
}

/// A native block (`<invoke …>`) BEFORE valid calls is no call of ours, and it fails the
/// whole answer (#971): the calls after it still read, none of them runs, it is re-asked.
#[test]
fn a_leading_invoke_block_fails_the_valid_calls_after_it() {
    let text = format!(
        "<invoke name=\"x\"></invoke>\n{}\n{}",
        send(json!({"routing": {"target_id": "exec"}, "payload": {"type": "tail", "text": "go"}})),
        render_call(Grammar::shipped(), &Call { name: "done".into(), arguments: json!({}) })
    );
    let calls = calls_of(Grammar::shipped(), &text);
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert_eq!((calls[0].name.as_str(), calls[1].name.as_str()), ("send", "done"));
    let bad = bad_of(&text).expect("re-asked");
    assert!(bad.ends_with("your block:\n<invoke name=\"x\"></invoke>"), "{bad}");
}

/// Both at once: an `<invoke …>` block before the calls and a fence after them. The calls
/// still read, in order, and the block is reported (#971).
#[test]
fn a_leading_invoke_block_and_a_trailing_fence_together() {
    let text = format!(
        "<invoke name=\"x\"></invoke>\n{}\n{}\n```\n",
        send(json!({"routing": {"target_id": "exec"}, "payload": {"type": "tail", "text": "go"}})),
        render_call(Grammar::shipped(), &Call { name: "done".into(), arguments: json!({}) })
    );
    let calls = calls_of(Grammar::shipped(), &text);
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(bad_of(&text).is_some_and(|b| b.ends_with("your block:\n<invoke name=\"x\"></invoke>")));
}

// ── the same cases, in a model's own (native) form ───────────────────────────────────

/// A native model's answer: its own text for `calls`, written by its dialect.
fn native(id: &str, calls: &[Call]) -> String {
    (of(id).dialect.render)(calls).expect("renders")
}

fn native_bad(id: &str, raw: &str) -> Option<String> {
    read(raw, of(id)).bad
}

fn call_of(name: &str, arguments: serde_json::Value) -> Call {
    Call { name: name.into(), arguments }
}

const NATIVE: [&str; 4] = ["qwen3", "qwen3coder", "glm47", "deepseek_v3"];

/// A good native answer is silent and its calls are the ones written.
#[test]
fn a_good_native_pass_reports_nothing() {
    for id in NATIVE {
        let want = call_of("send", json!({"routing": {"target_id": "n"}, "payload": {"type": "reflect"}}));
        let raw = format!("Looking.\n{}", native(id, std::slice::from_ref(&want)));
        let r = read(&raw, of(id));
        assert_eq!(r.bad, None, "{id}: {raw}");
        assert_eq!(calls_of(Grammar::shipped(), &r.text).len(), 1, "{id}");
    }
}

/// A native send with no target: the reader's own sentence, verbatim, as for our form.
#[test]
fn a_native_call_with_no_target_gets_the_readers_sentence() {
    for id in NATIVE {
        let raw = native(id, &[call_of("send", json!({"routing": {"reply_to": "self"}, "payload": {"type": "reflect"}}))]);
        assert_eq!(native_bad(id, &raw).as_deref(), Some(FAULT_NO_TARGET), "{id}: {raw}");
        assert!(calls_of(Grammar::shipped(), &read(&raw, of(id)).text).is_empty(), "{id}");
    }
}

/// A native call of a name that is no tool: the filled not-a-tool sentence.
#[test]
fn a_native_call_that_is_no_tool_is_refused_by_name() {
    for id in NATIVE {
        let raw = native(id, &[call_of("nope", json!({}))]);
        let want = fill(FAULT_NOT_A_TOOL, &[("name", "nope"), ("tools", &super::TOOLS.join(", "))]);
        assert_eq!(native_bad(id, &raw), Some(want), "{id}: {raw}");
    }
}

/// Two broken native calls are two reports, in document order.
#[test]
fn every_broken_native_call_gets_its_own_report() {
    for id in NATIVE {
        let raw = native(
            id,
            &[
                call_of("send", json!({"routing": {"reply_to": "self"}, "payload": {"type": "reflect"}})),
                call_of("nope", json!({})),
            ],
        );
        let bad = native_bad(id, &raw).expect("reported");
        let parts: Vec<&str> = bad.split("\n\n").collect();
        assert_eq!(parts.len(), 2, "{id}: {bad}");
        assert!(parts[0].contains("a send names its target"), "{id}: {bad}");
        assert!(parts[1].contains("\"nope\" is not a tool"), "{id}: {bad}");
    }
}

/// A native call whose block does not parse runs nothing and is REPORTED (decision 10: a
/// malformed call is re-asked, not lost): the dialect's parser leaves such a block as prose
/// or skips it, and the layer names the block no call came out of.
#[test]
fn an_unparsable_native_block_is_reported() {
    let raw = "<tool_call>\n{\"name\": \"send\", \"arguments\": {oops}\n</tool_call>";
    let r = read(raw, of("qwen3"));
    assert!(calls_of(Grammar::shipped(), &r.text).is_empty(), "{r:?}");
    assert!(!r.open && !r.cut, "{r:?}");
    let bad = r.bad.expect("reported");
    assert!(bad.starts_with("call NOT dispatched: only 0 of 1 call blocks could be read"), "{bad}");
    assert!(bad.contains("{oops}"), "{bad}");
}

/// A good block and a broken one in one answer: the broken one is reported, never lost
/// silently with the answer re-asked on nothing.
#[test]
fn a_good_block_and_an_unparsable_one_are_reported() {
    let good = native("qwen3", &[call_of("done", json!({}))]);
    let raw = format!("{good}\n<tool_call>\n{{\"name\": \"send\", \"arguments\": {{oops}}\n</tool_call>");
    let r = read(&raw, of("qwen3"));
    let bad = r.bad.expect("reported");
    assert!(bad.starts_with("call NOT dispatched: only 1 of 2 call blocks could be read"), "{bad}");
}

/// A section format (one marker for every call) cut inside its last call: the whole calls
/// go out and the cut one is named as not sent (owner, 2026-12-03).
#[test]
fn a_cut_section_format_dispatches_its_whole_calls() {
    for id in ["deepseek_v3", "deepseek_v31", "kimi_k2", "qwen3"] {
        let d = of(id).dialect;
        let three = [call_of("done", json!({})), call_of("done", json!({})), call_of("send", json!({"routing": {"target_id": "notes"}, "payload": {"type": "read"}}))];
        let full = native(id, &three);
        let last = *(d.starts)(&full).last().expect("a block start");
        let at = full[last..].char_indices().nth(40).map_or(full.len(), |(i, _)| last + i);
        let r = crate::model_format::read::read_at(&full[..at], of(id), true);
        assert_eq!(r.bad, None, "{id}: {r:?}");
        assert!(r.cut, "{id}: {r:?}");
        assert_eq!(calls_of(Grammar::shipped(), &r.text).len(), 2, "{id}: {r:?}");
        assert!(r.text.contains("was not sent]"), "{id}: {r:?}");
    }
}

/// A trailing fence after native calls is prose; the calls before it dispatch.
#[test]
fn a_trailing_fence_after_native_calls_leaves_them_dispatchable() {
    for id in NATIVE {
        let raw = format!("{}\n```\n", native(id, &[call_of("done", json!({}))]));
        let r = read(&raw, of(id));
        assert_eq!(r.bad, None, "{id}: {raw}");
        assert_eq!(calls_of(Grammar::shipped(), &r.text).len(), 1, "{id}");
    }
}
