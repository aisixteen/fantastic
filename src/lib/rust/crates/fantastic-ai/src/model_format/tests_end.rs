//! THE END OF AN ANSWER (#947): the first `done`/`stop`, the first finished malformed
//! block, or the same call three times in a row ends it, in every call form; the live
//! reader reads only the stable prefix and drops the stream there.

use crate::grammar::Grammar;
use super::end::{end_of, settle, End};
use crate::stream_watch::{Watch, Why};
use super::of;
use crate::dialect::{DEFAULT_ID, XML_ID};

fn xml(name: &str, params: &[(&str, &str)]) -> String {
    let mut s = format!("<invoke name=\"{name}\">\n");
    for (k, v) in params {
        s.push_str(&format!("<parameter name=\"{k}\">{v}</parameter>\n"));
    }
    s + "</invoke>\n\n"
}

fn xml_send(target: &str) -> String {
    xml("send", &[("routing", &format!("{{\"target_id\":\"{target}\"}}")), ("payload", "{\"type\":\"reflect\"}")])
}

fn json_send(target: &str) -> String {
    format!("{{\"name\":\"send\",\"arguments\":{{\"routing\":{{\"target_id\":\"{target}\"}},\"payload\":{{\"type\":\"reflect\"}}}}}}\n")
}

const JSON_DONE: &str = "{\"name\":\"done\",\"arguments\":{}}\n";

/// The text fed to the stream watch one character at a time: where it ended, if it did.
fn live(model: &str, form: Option<&str>, text: &str) -> Option<usize> {
    let mut w = Watch::new(model, form, None, None);
    for ch in text.chars() {
        if w.token(&ch.to_string()) == Some(Why::End) {
            return Some(w.into_text().len());
        }
    }
    None
}

#[test]
fn the_first_done_or_stop_ends_the_answer() {
    let done = xml("done", &[]);
    let stop = xml("stop", &[("reason", "\"x\"")]);
    // the runaway of #947: three sends, a done, a stray stop, then done on and on
    let runaway = format!("{}{}{}{done}{stop}{}", xml_send("a"), xml_send("b"), xml_send("c"), done.repeat(200));
    let head = format!("{}{}{}{done}", xml_send("a"), xml_send("b"), xml_send("c"));
    let at = live("claude-sonnet-5-5", Some(XML_ID), &runaway).expect("cut live");
    assert_eq!(&runaway[..at], head.trim_end(), "nothing after the first done is read");
    assert!(at < head.len() + 64, "the stream is dropped at once");
    let (kept, rep) = settle(&runaway, of(XML_ID));
    assert_eq!((kept, rep), (head.trim_end(), None), "the settle cuts the same way");
    // a stop first ends it as well
    let t = format!("{}{stop}{}", xml_send("a"), xml_send("b"));
    assert_eq!(settle(&t, of(XML_ID)).0, format!("{}{stop}", xml_send("a")).trim_end());
    // our JSON form
    let t = format!("{}{JSON_DONE}{}", json_send("a"), JSON_DONE.repeat(50));
    assert_eq!(&t[..live("claude-sonnet-5-5", None, &t).expect("cut")], format!("{}{JSON_DONE}", json_send("a")).trim_end());
    // a native dialect (hermes, qwen3)
    let call = |c: &str| format!("<tool_call>\n{}</tool_call>\n", c);
    let t = format!("{}{}{}", call(&json_send("a")), call(JSON_DONE), call(JSON_DONE).repeat(30));
    let at = live("qwen3-8b", None, &t).expect("cut native");
    assert_eq!(&t[..at], format!("{}{}", call(&json_send("a")), call(JSON_DONE)).trim_end());
}

#[test]
fn the_same_call_three_times_in_a_row_ends_the_answer() {
    let loop_ = xml_send("a").repeat(100);
    let at = live("claude-sonnet-5-5", Some(XML_ID), &loop_).expect("cut");
    assert_eq!(&loop_[..at], xml_send("a").repeat(3).trim_end());
    assert_eq!(settle(&loop_, of(XML_ID)), (xml_send("a").repeat(3).trim_end(), Some("send".to_string())));
    // three sends, not one call thrice: no end
    let t = format!("{}{}{}{}", xml_send("a"), xml_send("b"), xml_send("a"), xml_send("a"));
    assert_eq!(end_of(&t, of(XML_ID)), None);
    let t = format!("{}{}", json_send("a").repeat(2), json_send("b"));
    assert_eq!(end_of(&t, of(DEFAULT_ID)), None);
}

#[test]
fn a_finished_malformed_block_ends_the_answer_one_still_forming_does_not() {
    let bad = "<invoke name=\"send\">\nnot a parameter\n</invoke>\n\n";
    let t = format!("{}{bad}{}", xml_send("a"), xml_send("b").repeat(40));
    let at = live("claude-sonnet-5-5", Some(XML_ID), &t).expect("cut at the block after the bad one");
    assert_eq!(&t[..at], format!("{}{bad}", xml_send("a")).trim_end());
    assert_eq!(end_of(&t, of(XML_ID)).map(|e| e.1), Some(End::Malformed));
    // a block still forming at the end is no fault
    let forming = format!("{}<invoke name=\"send\">\n<parameter name=\"routing\">{{\"target_id\"", xml_send("a"));
    assert_eq!(end_of(&forming, of(XML_ID)), None);
    let forming = format!("{}{{\"name\":\"send\",\"arguments\":{{\"routing\"", json_send("a"));
    assert_eq!(end_of(&forming, of(DEFAULT_ID)), None);
}

#[test]
fn prose_after_one_done_and_long_answers_read_on() {
    let t = format!("{}{}That is all.", xml_send("a"), xml("done", &[]));
    assert_eq!(live("claude-sonnet-5-5", Some(XML_ID), &t), None, "the held tail is never read live");
    assert_eq!(settle(&t, of(XML_ID)).0, format!("{}{}", xml_send("a"), xml("done", &[])).trim_end());
    // a long multi-line payload with no end in it: never cut, and multibyte text is safe
    let file = "é line of a file, with words\n".repeat(400);
    let t = format!("Writing it.\n{}", file);
    assert_eq!(live("claude-sonnet-5-5", Some(XML_ID), &t), None);
}

// ─── A CLOSED BAD BLOCK followed by loose text (no later block opens) ────────────────

/// What a looping answer wrote after its one block: argument lines and closers, never a
/// new opener.
const LOOSE: &str = "<parameter name=\"bundles\">ids</parameter>\n</invoke>\n\n<parameter name=\"detail\">distilled</parameter>\n</invoke>\n\n";

/// `calls` in dialect `id`'s own form, as its renderer writes them.
fn rendered(id: &str, calls: &[(&str, serde_json::Value)]) -> String {
    let calls: Vec<crate::dialect::Call> =
        calls.iter().map(|(n, a)| crate::dialect::Call { name: n.to_string(), arguments: a.clone() }).collect();
    (crate::dialect::by_id(id).render)(&calls).expect("renders") + "\n"
}

fn nope(id: &str) -> String {
    rendered(id, &[("nope", serde_json::json!({}))])
}

fn send(id: &str) -> String {
    rendered(id, &[("send", serde_json::json!({"routing": {"target_id": "a"}, "payload": {"type": "reflect"}}))])
}

/// The forms whose call block closes in the text: every one but those whose block ends
/// with the message itself (inkling's `<|end_message|>` is the turn's end, never streamed),
/// where the stream's own end is the block's end.
fn closing_forms() -> Vec<&'static str> {
    let ids: Vec<&'static str> = crate::dialect::ids()
        .into_iter()
        .filter(|id| *id == DEFAULT_ID || crate::dialect::closes_block(Grammar::shipped(), &nope(id)))
        .collect();
    let skipped: Vec<_> = crate::dialect::ids().into_iter().filter(|id| !ids.contains(id)).collect();
    assert_eq!(skipped, ["inkling"], "only a form whose block ends with its message has no closer");
    ids
}

/// `block` with its end taken off: still forming.
fn unclosed(id: &str, block: &str) -> String {
    let b = block.trim_end();
    if id == DEFAULT_ID {
        return b.strip_suffix('}').expect("a JSON call ends with }").to_string();
    }
    let (_, close) = crate::dialect::native_blocks(Grammar::shipped())
        .into_iter()
        .filter(|(_, c)| b.ends_with(c))
        .max_by_key(|(_, c)| c.len())
        .expect("a native block ends with its closer");
    b[..b.len() - close.len()].to_string()
}

/// The looping answer of #947 (a block naming no tool, then the same loose argument lines
/// over and over) ends live right after the block's `</invoke>`, as malformed.
#[test]
fn a_closed_block_that_names_no_tool_ends_the_answer_though_no_block_follows() {
    let block = xml("reflect", &[("tier", "oneliners"), ("tree", "none")]);
    let t = format!("I'll start by checking what I'm allowed to call.\n\n\n{block}{}", LOOSE.repeat(150));
    let head = format!("I'll start by checking what I'm allowed to call.\n\n\n{block}");
    let at = live("claude-sonnet-5-5", Some(XML_ID), &t).expect("cut live");
    assert_eq!(&t[..at], head.trim_end(), "the block is kept whole, nothing after it");
    assert!(at < head.len() + 300, "dropped within one read of the block's end, not at the stream's end");
    assert_eq!(end_of(&t, of(XML_ID)), Some((head.trim_end().len(), End::Malformed)));
    // the settle (a whole answer) cuts it the same way, and it reads bad: nothing runs
    assert_eq!(settle(&t, of(XML_ID)), (head.trim_end(), None));
    assert!(super::read::read_at(head.trim_end(), of(XML_ID), false).bad.is_some(), "and it reads bad: nothing runs");
}

/// The same rule in every call form: a closed block that cannot run, then text that opens
/// no block, ends the answer at the block's end.
#[test]
fn every_form_ends_at_a_closed_bad_block_followed_by_loose_text() {
    for id in closing_forms() {
        let block = nope(id);
        let t = format!("Checking.\n{block}{}", LOOSE.repeat(20));
        let head = format!("Checking.\n{block}");
        assert_eq!(
            end_of(&t, of(id)),
            Some((head.trim_end().len(), End::Malformed)),
            "{id}: {t}"
        );
        // prose instead of loose markup ends it the same way
        let t = format!("Checking.\n{block}{}", "and then some more words\n".repeat(40));
        assert_eq!(end_of(&t, of(id)).map(|e| e.1), Some(End::Malformed), "{id}");
    }
}

/// Live, in our JSON form and a native one: the stream is dropped soon after the block.
#[test]
fn the_live_reader_drops_the_stream_after_a_closed_bad_block() {
    for (model, form, id) in [("claude-sonnet-5-5", None, DEFAULT_ID), ("qwen3-8b", None, "qwen3"), ("gemma-4-e2b", None, "gemma4")] {
        let block = nope(id);
        let t = format!("Checking.\n{block}{}", "more words on and on\n".repeat(400));
        let at = live(model, form, &t).unwrap_or_else(|| panic!("{id}: cut live"));
        assert_eq!(&t[..at], format!("Checking.\n{block}").trim_end(), "{id}");
    }
}

/// A block still forming is never ended by this rule, however long it grows: a long value
/// keeps its block open in every form.
#[test]
fn a_block_without_its_end_is_still_forming_in_every_form() {
    for id in closing_forms() {
        let open = unclosed(id, &nope(id));
        let t = format!("Checking.\n{open}\n{}", "a long value line\n".repeat(60));
        assert_eq!(end_of(&t, of(id)), None, "{id}: {t}");
    }
    let open = unclosed(XML_ID, &xml("send", &[("routing", "{\"target_id\":\"a\"}")]));
    let t = format!("{open}\n<parameter name=\"payload\">{{\"type\":\"write\",\"bytes\":\"\n{}", "é a line of a file\n".repeat(300));
    assert_eq!(live("claude-sonnet-5-5", Some(XML_ID), &t), None);
}

/// A closed block that CAN run, then loose text: nothing ends (the rule is about blocks
/// that cannot run); a good block before a bad one is kept and the cut falls after the bad.
#[test]
fn a_good_closed_block_followed_by_text_reads_on() {
    for id in crate::dialect::ids() {
        let t = format!("Checking.\n{}{}", send(id), "and then some more words\n".repeat(40));
        assert_eq!(end_of(&t, of(id)), None, "{id}: {t}");
    }
    for id in closing_forms() {
        let t = format!("{}{}{}", send(id), nope(id), "more words\n".repeat(40));
        assert_eq!(end_of(&t, of(id)), Some((format!("{}{}", send(id), nope(id)).trim_end().len(), End::Malformed)), "{id}");
    }
    // a done before the bad block still ends the answer at the done
    let t = format!("{}{}{}{}", xml_send("a"), xml("done", &[]), xml("reflect", &[("tier", "x")]), LOOSE.repeat(10));
    assert_eq!(end_of(&t, of(XML_ID)).map(|e| e.1), Some(End::Terminal));
}

/// A good call inside a wrapper tag, read in our JSON form: the wrapper is the settle's
/// to judge, the call itself can run, so the answer is not ended at it.
#[test]
fn a_good_call_in_a_wrapper_does_not_end_our_form() {
    let t = format!("<tool_call>\n{}</tool_call>\n<tool_call>\n", json_send("a"));
    assert_eq!(end_of(&t, of(DEFAULT_ID)), None);
}

// ─── THE SAME CUT, streamed or whole (#1252) ─────────────────────────────────────────

/// A good call, a bad block, a good call, in our form and the XML one (each written by its
/// own renderer): the live reader drops the stream after the bad block, and the settle of
/// the whole answer cuts it there too, so only the first call runs either way.
#[test]
fn a_bad_block_cuts_the_whole_answer_where_it_cuts_the_stream() {
    for id in [DEFAULT_ID, XML_ID] {
        let head = format!("{}{}", send(id), nope(id));
        let t = format!("{head}{}", send(id).repeat(40));
        let kept = settle(&t, of(id)).0;
        assert_eq!(kept, head.trim_end(), "{id}: the settle cuts after the bad block");
        let form = (id == XML_ID).then_some(XML_ID);
        let at = live("claude-sonnet-5-5", form, &t).unwrap_or_else(|| panic!("{id}: cut live"));
        assert_eq!(&t[..at], kept, "{id}: the stream is cut at the same place");
        let r = super::read::read_at(kept, of(id), false);
        assert_eq!(crate::tool_parse::calls_of(Grammar::shipped(), &r.text).len(), 1, "{id}: {r:?}");
        assert!(r.slips.is_some(), "{id}: the bad block is told: {r:?}");
    }
}
