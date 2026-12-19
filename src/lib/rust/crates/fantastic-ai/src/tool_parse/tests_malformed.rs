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
use crate::model_format::texts::{FAULT_NOT_A_TOOL, FAULT_NO_TARGET};
use crate::model_format::{of, DEFAULT};
use crate::tool_parse::defang;
use crate::tool_parse::from_call::keyed;

fn bad_of(raw: &str) -> Option<String> {
    read(raw, of(DEFAULT)).bad
}

fn send(arguments: serde_json::Value) -> String {
    render_call(
        Grammar::shipped(),
        &Call {
            name: "send".into(),
            arguments,
        },
    )
}

fn reflect_to(target: &str) -> String {
    send(json!({"routing": {"target_id": target}, "payload": {"type": "reflect"}}))
}

/// A call that is not JSON: the composed sentence is the reader's, with the hint, and
/// the block is what sat between the opener and the closer, whole and defanged.
#[test]
fn the_report_is_one_composed_sentence_and_the_block() {
    let bad = bad_of("{\"name\": \"send\", \"arguments\": {oops}").expect("reported");
    let (head, block) = bad
        .split_once("\n\nyour block:\n")
        .expect("a block follows");
    assert!(head.starts_with("[malformed call — nothing ran] line 1, col 1: the call cannot be read — a call is not a valid JSON object: "), "{head}");
    assert!(head.contains(". The shape: {\"name\":\"send\""), "{head}");
    assert!(block.contains("oops"), "{block}");
    assert!(
        !block.contains("{\"name\"")
            && crate::tool_parse::calls_of(Grammar::shipped(), block).is_empty(),
        "the block is defanged: {block}"
    );
}

/// PLAIN TEXT, not JSON — the model-harness path carries none in either direction, and a
/// JSON-dumped refusal shows doubled backslashes.
#[test]
fn the_body_delivered_to_the_model_is_plain_text() {
    let bad = bad_of(&send(
        json!({"routing": {"reply_to": "self"}, "payload": {"type": "reflect"}}),
    ))
    .expect("reported");
    assert!(
        bad.starts_with("[malformed call — nothing ran]")
            && bad.contains("a send names its target"),
        "{bad}"
    );
    assert!(!bad.starts_with('{'));
}

/// Two broken calls are two reports, in document order: a batch of calls is answered as a
/// batch, and a model that broke two of them must see both.
#[test]
fn every_broken_call_gets_its_own_report() {
    let text = format!(
        "{}\n{}",
        send(json!({"routing": {"reply_to": "self"}, "payload": {"type": "reflect"}})),
        render_call(
            Grammar::shipped(),
            &Call {
                name: "nope".into(),
                arguments: json!({"target_id": "n"})
            }
        )
    );
    let bad = bad_of(&text).expect("reported");
    let parts: Vec<&str> = bad.split("[malformed call").skip(1).collect();
    assert_eq!(parts.len(), 2, "{bad}");
    assert!(parts[0].contains("a send names its target"), "{bad}");
    assert!(parts[1].contains("`nope` is not a tool"), "{bad}");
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
    let no_target = bad_of(&send(
        json!({"routing": {"reply_to": "self"}, "payload": {"type": "reflect"}}),
    ))
    .expect("reported");
    assert!(
        no_target.contains(&keyed(Grammar::shipped(), FAULT_NO_TARGET, &[])),
        "{no_target}"
    );
    let not_a_tool = bad_of(&render_call(
        Grammar::shipped(),
        &Call {
            name: "nope".into(),
            arguments: json!({}),
        },
    ))
    .expect("reported");
    assert!(
        not_a_tool.contains(&keyed(
            Grammar::shipped(),
            FAULT_NOT_A_TOOL,
            &[("name", "nope"), ("tools", &super::TOOLS.join(", "))]
        )),
        "{not_a_tool}"
    );
}

/// A trailing code fence after the last call is prose, not a call: the calls before it
/// dispatch, and the fence is no fault (#177).
#[test]
fn a_trailing_fence_after_the_calls_leaves_them_dispatchable() {
    let text = format!(
        "{}\n{}\n```\n",
        send(json!({"routing": {"target_id": "exec"}, "payload": {"type": "tail", "text": "go"}})),
        render_call(
            Grammar::shipped(),
            &Call {
                name: "done".into(),
                arguments: json!({})
            }
        )
    );
    let calls = calls_of(Grammar::shipped(), &text);
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert_eq!(
        (calls[0].name.as_str(), calls[1].name.as_str()),
        ("send", "done")
    );
    assert_eq!(bad_of(&text), None);
}

/// A block of the `xml` form: a native block to a chat of the default form.
fn xml_block() -> String {
    crate::dialect::written::call(crate::dialect::XML_ID, "x", json!({}))
}

/// A native block BEFORE valid calls is no call of ours, and it fails the
/// whole answer (#971): the calls after it still read, none of them runs, it is re-asked.
#[test]
fn a_leading_invoke_block_fails_the_valid_calls_after_it() {
    let text = format!(
        "{}\n{}\n{}",
        xml_block(),
        send(json!({"routing": {"target_id": "exec"}, "payload": {"type": "tail", "text": "go"}})),
        render_call(
            Grammar::shipped(),
            &Call {
                name: "done".into(),
                arguments: json!({})
            }
        )
    );
    let calls = calls_of(Grammar::shipped(), &text);
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert_eq!(
        (calls[0].name.as_str(), calls[1].name.as_str()),
        ("send", "done")
    );
    let bad = bad_of(&text).expect("re-asked");
    assert!(
        bad.ends_with(&format!(
            "your block:\n{}",
            defang(Grammar::shipped(), &xml_block())
        )),
        "{bad}"
    );
}

/// Both at once: a native block before the calls and a fence after them. The calls
/// still read, in order, and the block is reported (#971).
#[test]
fn a_leading_invoke_block_and_a_trailing_fence_together() {
    let text = format!(
        "{}\n{}\n{}\n```\n",
        xml_block(),
        send(json!({"routing": {"target_id": "exec"}, "payload": {"type": "tail", "text": "go"}})),
        render_call(
            Grammar::shipped(),
            &Call {
                name: "done".into(),
                arguments: json!({})
            }
        )
    );
    let calls = calls_of(Grammar::shipped(), &text);
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(bad_of(&text).is_some_and(|b| b.ends_with(&format!(
        "your block:\n{}",
        defang(Grammar::shipped(), &xml_block())
    ))));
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
    Call {
        name: name.into(),
        arguments,
    }
}

/// A block of the `qwen3` dialect whose body is not JSON.
fn broken_native() -> String {
    format!(
        "{}\n{{\"name\": \"send\", \"arguments\": {{oops}}\n{}",
        crate::dialect::written::opener("qwen3"),
        crate::dialect::written::closer("qwen3")
    )
}

const NATIVE: [&str; 4] = ["qwen3", "qwen3coder", "glm47", "deepseek_v3"];

/// A good native answer is silent and its calls are the ones written.
#[test]
fn a_good_native_pass_reports_nothing() {
    for id in NATIVE {
        let want = call_of(
            "send",
            json!({"routing": {"target_id": "n"}, "payload": {"type": "reflect"}}),
        );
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
        let raw = native(
            id,
            &[call_of(
                "send",
                json!({"routing": {"reply_to": "self"}, "payload": {"type": "reflect"}}),
            )],
        );
        let bad = native_bad(id, &raw).unwrap_or_default();
        assert!(
            bad.contains(&keyed(Grammar::shipped(), FAULT_NO_TARGET, &[])),
            "{id}: {bad}"
        );
        assert!(
            calls_of(Grammar::shipped(), &read(&raw, of(id)).text).is_empty(),
            "{id}"
        );
    }
}

/// A native call of a name that is no tool: the filled not-a-tool sentence.
#[test]
fn a_native_call_that_is_no_tool_is_refused_by_name() {
    for id in NATIVE {
        let raw = native(id, &[call_of("nope", json!({}))]);
        let want = keyed(
            Grammar::shipped(),
            FAULT_NOT_A_TOOL,
            &[("name", "nope"), ("tools", &super::TOOLS.join(", "))],
        );
        let bad = native_bad(id, &raw).unwrap_or_default();
        assert!(bad.contains(&want), "{id}: {bad}");
    }
}

/// Two broken native calls are two reports, in document order.
#[test]
fn every_broken_native_call_gets_its_own_report() {
    for id in NATIVE {
        let raw = native(
            id,
            &[
                call_of(
                    "send",
                    json!({"routing": {"reply_to": "self"}, "payload": {"type": "reflect"}}),
                ),
                call_of("nope", json!({})),
            ],
        );
        let bad = native_bad(id, &raw).expect("reported");
        let parts: Vec<&str> = bad.split("[malformed call").skip(1).collect();
        assert_eq!(parts.len(), 2, "{id}: {bad}");
        assert!(parts[0].contains("a send names its target"), "{id}: {bad}");
        assert!(parts[1].contains("`nope` is not a tool"), "{id}: {bad}");
    }
}

/// A native call whose block does not parse runs nothing and is REPORTED (decision 10: a
/// malformed call is re-asked, not lost): the dialect's parser leaves such a block as prose
/// or skips it, and the layer names the block no call came out of.
#[test]
fn an_unparsable_native_block_is_reported() {
    let raw = broken_native();
    let r = read(&raw, of("qwen3"));
    assert!(calls_of(Grammar::shipped(), &r.text).is_empty(), "{r:?}");
    assert!(!r.open && !r.cut, "{r:?}");
    let bad = r.bad.expect("reported");
    assert!(
        bad.contains("only 0 of 1 call blocks could be read"),
        "{bad}"
    );
    assert!(bad.contains("{oops}"), "{bad}");
}

/// A good block and a broken one in one answer: the broken one is reported, never lost
/// silently with the answer re-asked on nothing.
#[test]
fn a_good_block_and_an_unparsable_one_are_reported() {
    let good = native("qwen3", &[call_of("done", json!({}))]);
    let raw = format!("{good}\n{}", broken_native());
    let r = read(&raw, of("qwen3"));
    // the good block runs; only the broken one is told, and that one call ran
    assert_eq!(r.bad, None, "{r:?}");
    assert_eq!(calls_of(Grammar::shipped(), &r.text).len(), 1, "{r:?}");
    let slips = r.slips.expect("reported");
    assert!(
        slips.starts_with("[malformed call — the other calls ran]"),
        "{slips}"
    );
    assert!(
        slips.contains("only 0 of 1 call blocks could be read"),
        "{slips}"
    );
    assert!(slips.ends_with("The other call of this answer ran — its reply is in this batch; do not write it again."), "{slips}");
}

/// A section format (one marker for every call) cut inside its last call: the whole calls
/// go out and the cut one is named as not sent (owner, 2026-12-03).
#[test]
fn a_cut_section_format_dispatches_its_whole_calls() {
    for id in ["deepseek_v3", "deepseek_v31", "kimi_k2", "qwen3"] {
        let d = of(id).dialect;
        let three = [
            call_of("done", json!({})),
            call_of("done", json!({})),
            call_of(
                "send",
                json!({"routing": {"target_id": "notes"}, "payload": {"type": "read"}}),
            ),
        ];
        let full = native(id, &three);
        let last = *(d.starts)(&full).last().expect("a block start");
        let at = full[last..]
            .char_indices()
            .nth(40)
            .map_or(full.len(), |(i, _)| last + i);
        let r = crate::model_format::read::read_at(&full[..at], of(id), true);
        assert_eq!(r.bad, None, "{id}: {r:?}");
        assert!(r.cut, "{id}: {r:?}");
        assert_eq!(
            calls_of(Grammar::shipped(), &r.text).len(),
            2,
            "{id}: {r:?}"
        );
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

// ── the good ones run (#1252) ────────────────────────────────────────────────────────

const XML_ID: &str = crate::dialect::XML_ID;

/// One call in the XML form, written by that form's own dialect (no tag text here).
fn xml_send(target: &str) -> String {
    native(
        XML_ID,
        &[call_of(
            "send",
            json!({"routing": {"target_id": target}, "payload": {"type": "reflect"}}),
        )],
    )
}

/// `xml_send(target)` with a stray `}` after its payload's JSON.
fn xml_send_stray(target: &str) -> String {
    let t = xml_send(target);
    let p = "{\"type\":\"reflect\"}";
    assert!(
        t.contains(p),
        "the dialect writes the payload as compact JSON: {t}"
    );
    t.replacen(p, &format!("{p}}}"), 1)
}

/// The first closing tag the dialect writes in `t` (a parameter's end).
fn first_close(t: &str) -> &str {
    let at = t.find("</").expect("a closing tag");
    &t[at..at + t[at..].find('>').expect("tag end") + 1]
}

/// Two XML calls, the second with a stray `}` after its `payload`: the first runs, and the
/// re-ask names the key and the extra text, and says one other call ran.
#[test]
fn an_xml_call_with_a_stray_brace_is_told_alone_and_the_other_runs() {
    let good = xml_send("a");
    let bad = xml_send_stray("b");
    let r = read(&format!("{good}{bad}"), of(XML_ID));
    assert_eq!(r.bad, None, "{r:?}");
    let calls = calls_of(Grammar::shipped(), &r.text);
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert!(
        calls[0]
            .arguments
            .clone()
            .into_iter()
            .map(|(_, v)| v.to_string())
            .collect::<String>()
            .contains("\"a\""),
        "{calls:?}"
    );
    let slips = r.slips.expect("the bad block is told");
    assert_eq!(slips.matches("[malformed call").count(), 1, "{slips}");
    assert!(
        slips.contains("\"payload\"") && slips.contains("`}`"),
        "{slips}"
    );
    assert!(slips.ends_with("The other call of this answer ran — its reply is in this batch; do not write it again."), "{slips}");
}

/// A bad block in the middle: the calls before and after it run in their written order,
/// and only the bad one is told (owner, 2026-12-18: good, bad, good runs both good ones).
#[test]
fn the_good_calls_run_in_their_written_order_around_a_bad_one() {
    let bad = xml_send_stray("x");
    let r = read(
        &format!("{}{bad}{}", xml_send("a"), xml_send("c")),
        of(XML_ID),
    );
    let calls = calls_of(Grammar::shipped(), &r.text);
    assert_eq!(calls.len(), 2, "{r:?}");
    assert!(
        calls[0]
            .arguments
            .clone()
            .into_iter()
            .map(|(_, v)| v.to_string())
            .collect::<String>()
            .contains("\"a\"")
            && calls[1]
                .arguments
                .clone()
                .into_iter()
                .map(|(_, v)| v.to_string())
                .collect::<String>()
                .contains("\"c\""),
        "{calls:?}"
    );
    let slips = r.slips.expect("the bad block is told");
    assert_eq!(slips.matches("[malformed call").count(), 1, "{slips}");
    assert!(
        slips.contains("\"payload\"") && slips.contains("`}`"),
        "{slips}"
    );
    assert!(
        slips.contains("The other 2 calls of this answer ran"),
        "{slips}"
    );
}

/// The same in every form, each answer written by its own renderer and read as the chat
/// reads it (the settle's cut, then the read): a good call, a call no tool is named by, a
/// good call — both good ones run, the bad one is told.
#[test]
fn every_form_runs_the_good_calls_around_a_bad_one() {
    let g = Grammar::shipped();
    let to = |t: &str| {
        call_of(
            "send",
            json!({"routing": {"target_id": t}, "payload": {"type": "reflect"}}),
        )
    };
    for id in crate::dialect::ids() {
        let d = crate::model_format::of(id);
        let one = |c: Call| (d.dialect.render)(&[c]).expect("renders") + "\n";
        let t = format!(
            "{}{}{}",
            one(to("a")),
            one(call_of("nope", json!({}))),
            one(to("c"))
        );
        let r = read(crate::model_format::end::settle(&t, d).0, d);
        let calls = calls_of(g, &r.text);
        assert_eq!(calls.len(), 2, "{id}: {r:?}");
        assert!(
            format!("{:?}", calls[0]).contains("\"a\"")
                && format!("{:?}", calls[1]).contains("\"c\""),
            "{id}: {calls:?}"
        );
        let slips = r
            .slips
            .as_ref()
            .unwrap_or_else(|| panic!("{id}: the bad block is told: {r:?}"));
        assert!(
            slips.contains("The other 2 calls of this answer ran"),
            "{id}: {slips}"
        );
    }
}

/// Our form, five calls, the fifth with a payload that is not JSON: four run, one is told.
#[test]
fn four_of_five_calls_of_our_form_run_and_the_bad_one_is_told() {
    let mut text = String::new();
    for t in ["a", "b", "c", "d"] {
        text.push_str(&reflect_to(t));
        text.push('\n');
    }
    text.push_str("{\"name\":\"send\",\"arguments\":{oops}}");
    let r = read(&text, of(DEFAULT));
    assert_eq!(r.bad, None, "{r:?}");
    assert_eq!(calls_of(Grammar::shipped(), &r.text).len(), 4, "{r:?}");
    let slips = r.slips.expect("told");
    assert!(
        slips.contains("The other 4 calls of this answer ran"),
        "{slips}"
    );
    assert_eq!(slips.matches("[malformed call").count(), 1, "{slips}");
}

/// A block of an XML call closed twice: the report names the extra closing tag.
#[test]
fn a_duplicated_closing_tag_is_reported_by_name() {
    let good = xml_send("a");
    let close = first_close(&good).to_string();
    let text = good.replacen(&close, &format!("{close}{close}"), 1);
    let text = text.as_str();
    let r = read(text, of(XML_ID));
    let bad = r.bad.or(r.slips).expect("reported");
    assert!(bad.contains(&close), "{bad}");
    assert!(calls_of(Grammar::shipped(), &read(text, of(XML_ID)).text).is_empty());
}

/// Good XML calls followed by text that breaks the parser outright: the calls before the
/// break run, and the re-ask names the break and says how many ran.
#[test]
fn the_calls_before_a_parser_break_run() {
    let cut = xml_send("c");
    let cut = &cut[..cut.len() / 2];
    let r = read(
        &format!("{}{}{cut}", xml_send("a"), xml_send("b")),
        of(XML_ID),
    );
    assert_eq!(r.bad, None, "{r:?}");
    assert_eq!(calls_of(Grammar::shipped(), &r.text).len(), 2, "{r:?}");
    let slips = r.slips.expect("the break is told");
    assert!(
        slips.contains("The other 2 calls of this answer ran"),
        "{slips}"
    );
}

/// A `keep` with a broken call beside it, in our form and in XML: a note is no call that
/// ran, so the answer is re-asked whole and the broken call is named — never replaced by
/// the no-call reminder.
#[test]
fn a_bad_block_beside_only_a_note_is_told_and_nothing_runs() {
    let keep = call_of("keep", json!({"of": [12], "summary": "the point"}));
    let ours = render_call(Grammar::shipped(), &keep);
    assert_eq!(
        calls_of(Grammar::shipped(), &ours).len(),
        1,
        "the keep reads: {ours}"
    );
    let r = read(
        &format!("{ours}\n{{\"name\":\"send\",\"arguments\":{{oops}}}}"),
        of(DEFAULT),
    );
    assert_eq!((r.slips, r.unran), (None, None));
    assert!(
        r.bad
            .as_deref()
            .is_some_and(|b| b.starts_with("[malformed call — nothing ran]")),
        "{:?}",
        r.bad
    );
    let r = read(
        &format!("{}{}", native(XML_ID, &[keep]), xml_send_stray("b")),
        of(XML_ID),
    );
    assert_eq!(r.slips, None, "{r:?}");
    let bad = r.bad.expect("re-asked whole");
    assert!(
        bad.starts_with("[malformed call — nothing ran]") && bad.contains("\"payload\""),
        "{bad}"
    );
}

/// A call quoted raw inside another call's value (an example of a call in a text) opens no
/// block of its own: when the answer breaks after it, the quoted call never runs; the call
/// before the quoting block does.
#[test]
fn a_call_quoted_inside_a_value_never_runs() {
    let holder = native(XML_ID, &[call_of("stop", json!({"reason": "PLACE"}))]);
    assert!(holder.contains("\"PLACE\""), "{holder}");
    let holder = holder.replacen(
        "\"PLACE\"",
        &format!("an example: {}", xml_send("quoted")),
        1,
    );
    let r = read(
        &format!("{}{holder}{}", xml_send("a"), xml_send_stray("b")),
        of(XML_ID),
    );
    let calls = calls_of(Grammar::shipped(), &r.text);
    assert_eq!(calls.len(), 1, "{r:?}");
    assert!(
        format!("{calls:?}").contains("\"a\"") && !format!("{calls:?}").contains("quoted"),
        "{calls:?}"
    );
    assert!(r
        .slips
        .is_some_and(|s| s.contains("The other call of this answer ran")));
}

/// Our XML twin whose parser refuses any answer of more than two blocks, though each block
/// reads alone: a parser that breaks over the whole answer only.
fn breaks_past_two() -> &'static crate::model_format::Decl {
    let crate::dialect::Dialect {
        id,
        render,
        parse,
        marker,
        starts,
        grammar,
    } = crate::dialect::xml_dialect(Grammar::shipped());
    let count = crate::dialect::xml_dialect(Grammar::shipped()).starts;
    let parse = Box::new(move |t: &str| {
        if count(t).len() > 2 {
            Err("the parser broke".to_string())
        } else {
            parse(t)
        }
    });
    let dialect = Box::leak(Box::new(crate::dialect::Dialect {
        id,
        render,
        parse,
        marker,
        starts,
        grammar,
    }));
    Box::leak(Box::new(crate::model_format::Decl { dialect }))
}

/// Every block reads alone and the whole answer still breaks: the break is the last block,
/// and only the calls before it run — the block told as the break never runs.
#[test]
fn the_block_told_as_the_break_does_not_run() {
    let r = read(
        &format!("{}{}{}", xml_send("a"), xml_send("b"), xml_send("c")),
        breaks_past_two(),
    );
    let calls = calls_of(Grammar::shipped(), &r.text);
    assert_eq!(calls.len(), 2, "{r:?}");
    assert!(!format!("{calls:?}").contains("\"c\""), "{calls:?}");
    let slips = r.slips.expect("the break is told");
    assert!(
        slips.contains("the parser broke")
            && slips.contains("The other 2 calls of this answer ran"),
        "{slips}"
    );
}
