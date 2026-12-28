//! THE END OF AN ANSWER (#947): the first `stop`, or the same call or the same
//! malformed block three times in a row ends it, in every call form; a malformed block
//! alone ends nothing (#1252); the live reader reads only the stable prefix and drops the
//! stream there.

use super::end::{end_of, settle, End, REPEATS};
use super::of;
use crate::dialect::written::{closer, opener, NATIVE_ID};
use crate::dialect::{DEFAULT_ID, XML_ID};
use crate::grammar::Grammar;
use crate::stream_watch::{Watch, Why};

/// The opening of a block of the `xml` form naming `name`, as the shipped grammar writes it.
fn open_of(name: &str) -> String {
    let g = Grammar::shipped();
    format!("{}{name}{}\n", g.call_open(), g.name_close())
}

/// The opening of one argument of that form.
fn param_open(k: &str) -> String {
    let g = Grammar::shipped();
    format!("{}{k}{}", g.argument_open(), g.name_close())
}

/// One argument line of that form.
fn param(k: &str, v: &str) -> String {
    let g = Grammar::shipped();
    format!(
        "{}{k}{}{v}{}\n",
        g.argument_open(),
        g.name_close(),
        g.argument_close()
    )
}

fn xml(name: &str, params: &[(&str, &str)]) -> String {
    let mut s = open_of(name);
    for (k, v) in params {
        s.push_str(&param(k, v));
    }
    s + Grammar::shipped().call_close() + "\n\n"
}

fn xml_send(target: &str) -> String {
    crate::dialect::written::send(XML_ID, target, serde_json::json!({"type": "reflect"})) + "\n\n"
}

fn json_send(target: &str) -> String {
    format!("{{\"name\":\"send\",\"arguments\":{{\"routing\":{{\"target_id\":\"{target}\"}},\"type\":\"reflect\"}}}}\n")
}

const JSON_DONE: &str = "{\"name\":\"stop\",\"arguments\":{\"reason\":\"finished\"}}\n";

/// The text fed to the stream watch one character at a time: where it ended, if it did.
fn live(model: &str, form: Option<&str>, text: &str) -> Option<usize> {
    live_why(model, form, text, None)
        .filter(|(why, _)| *why == Why::End)
        .map(|(_, at)| at)
}

/// [`live`] with the chat's repeat check `repeat`: why the stream was dropped, and where.
fn live_why(
    model: &str,
    form: Option<&str>,
    text: &str,
    repeat: Option<crate::repeat_check::Config>,
) -> Option<(Why, usize)> {
    let mut w = Watch::new(model, form, None, repeat);
    for ch in text.chars() {
        if let Some(why) = w.token(&ch.to_string()) {
            return Some((why, w.into_text().len()));
        }
    }
    None
}

#[test]
fn the_first_stop_ends_the_answer() {
    let done = xml("stop", &[("reason", "finished")]);
    let stop = xml("stop", &[("reason", "x")]);
    // the runaway of #947: three sends, a done, a stray stop, then stop on and on
    let runaway = format!(
        "{}{}{}{done}{stop}{}",
        xml_send("a"),
        xml_send("b"),
        xml_send("c"),
        done.repeat(200)
    );
    let head = format!("{}{}{}{done}", xml_send("a"), xml_send("b"), xml_send("c"));
    let at = live("claude-sonnet-5-5", Some(XML_ID), &runaway).expect("cut live");
    assert_eq!(
        &runaway[..at],
        head.trim_end(),
        "nothing after the first done is read"
    );
    assert!(at < head.len() + 64, "the stream is dropped at once");
    let (kept, rep) = settle(&runaway, of(XML_ID));
    assert_eq!(
        (kept, rep),
        (head.trim_end(), None),
        "the settle cuts the same way"
    );
    // a stop first ends it as well
    let t = format!("{}{stop}{}", xml_send("a"), xml_send("b"));
    assert_eq!(
        settle(&t, of(XML_ID)).0,
        format!("{}{stop}", xml_send("a")).trim_end()
    );
    // our JSON form
    let t = format!("{}{JSON_DONE}{}", json_send("a"), JSON_DONE.repeat(50));
    assert_eq!(
        &t[..live("claude-sonnet-5-5", None, &t).expect("cut")],
        format!("{}{JSON_DONE}", json_send("a")).trim_end()
    );
    // a native dialect (hermes, qwen3)
    let call = |c: &str| format!("{}\n{}{}\n", opener(NATIVE_ID), c, closer(NATIVE_ID));
    let t = format!(
        "{}{}{}",
        call(&json_send("a")),
        call(JSON_DONE),
        call(JSON_DONE).repeat(30)
    );
    let at = live("qwen3-8b", None, &t).expect("cut native");
    assert_eq!(
        &t[..at],
        format!("{}{}", call(&json_send("a")), call(JSON_DONE)).trim_end()
    );
}

#[test]
fn the_same_call_three_times_ends_the_answer() {
    let loop_ = xml_send("a").repeat(100);
    let at = live("claude-sonnet-5-5", Some(XML_ID), &loop_).expect("cut");
    assert_eq!(&loop_[..at], xml_send("a").repeat(3).trim_end());
    assert_eq!(
        settle(&loop_, of(XML_ID)),
        (xml_send("a").repeat(3).trim_end(), Some("send".to_string()))
    );
    // with other calls between, at its third time
    let round: String = (0..5).map(|n| xml_send(&format!("r{n}"))).collect();
    let t = round.repeat(9);
    let kept = format!("{round}{round}{}", xml_send("r0"));
    let at = live("claude-sonnet-5-5", Some(XML_ID), &t).expect("cut");
    assert_eq!(&t[..at], kept.trim_end());
    assert_eq!(
        settle(&t, of(XML_ID)),
        (kept.trim_end(), Some("send".to_string()))
    );
    // many sends, none of them a third time: no end
    let t = round.repeat(2);
    assert_eq!(end_of(&t, of(XML_ID)), None);
    let t = format!("{}{}", json_send("a").repeat(2), json_send("b"));
    assert_eq!(end_of(&t, of(DEFAULT_ID)), None);
}

/// A finished malformed block ends nothing (#1252): the stream reads on past it to the
/// calls after it. A block still forming at the end is no fault either.
#[test]
fn a_finished_malformed_block_reads_on_one_still_forming_is_no_fault() {
    let bad = nope(XML_ID);
    let after: String = (0..40).map(|n| send_to(XML_ID, &format!("b{n}"))).collect();
    let t = format!("{}{bad}{after}", xml_send("a"));
    assert_eq!(
        live("claude-sonnet-5-5", Some(XML_ID), &t),
        None,
        "the stream reads past the bad block"
    );
    assert_eq!(end_of(&t, of(XML_ID)), None);
    // a block still forming at the end is no fault
    let forming = format!(
        "{}{}{}{{\"target_id\"",
        xml_send("a"),
        open_of("send"),
        param_open("routing")
    );
    assert_eq!(end_of(&forming, of(XML_ID)), None);
    let forming = format!(
        "{}{{\"name\":\"send\",\"arguments\":{{\"routing\"",
        json_send("a")
    );
    assert_eq!(end_of(&forming, of(DEFAULT_ID)), None);
}

#[test]
fn prose_after_one_stop_and_long_answers_read_on() {
    let t = format!("{}{}That is all.", xml_send("a"), xml("stop", &[("reason", "finished")]));
    assert_eq!(
        live("claude-sonnet-5-5", Some(XML_ID), &t),
        None,
        "the held tail is never read live"
    );
    assert_eq!(
        settle(&t, of(XML_ID)).0,
        format!("{}{}", xml_send("a"), xml("stop", &[("reason", "finished")])).trim_end()
    );
    // a long multi-line payload with no end in it: never cut, and multibyte text is safe
    let file = "é line of a file, with words\n".repeat(400);
    let t = format!("Writing it.\n{}", file);
    assert_eq!(live("claude-sonnet-5-5", Some(XML_ID), &t), None);
}

// ─── A CLOSED BAD BLOCK followed by loose text (no later block opens) ────────────────

/// What a looping answer wrote after its one block: argument lines and closers, never a
/// new opener.
fn loose() -> String {
    let close = Grammar::shipped().call_close();
    format!(
        "{}{close}\n\n{}{close}\n\n",
        param("bundles", "ids"),
        param("detail", "distilled")
    )
}

/// `calls` in dialect `id`'s own form, as its renderer writes them.
fn rendered(id: &str, calls: &[(&str, serde_json::Value)]) -> String {
    let calls: Vec<crate::dialect::Call> = calls
        .iter()
        .map(|(n, a)| crate::dialect::Call {
            name: n.to_string(),
            arguments: a.clone(),
        })
        .collect();
    crate::dialect::written::calls_in(crate::dialect::by_id(id), &calls).expect("renders") + "\n"
}

fn nope(id: &str) -> String {
    rendered(id, &[("nope", serde_json::json!({}))])
}

fn send(id: &str) -> String {
    send_to(id, "a")
}

fn send_to(id: &str, target: &str) -> String {
    rendered(
        id,
        &[(
            "send",
            serde_json::json!({"routing": {"target_id": target}, "type": "reflect"}),
        )],
    )
}

fn done(id: &str) -> String {
    rendered(id, &[("stop", serde_json::json!({"reason": "finished"}))])
}

/// The forms whose call block closes in the text: every one but those whose block ends
/// with the message itself (inkling's `<|end_message|>` is the turn's end, never streamed),
/// where the stream's own end is the block's end.
fn closing_forms() -> Vec<&'static str> {
    let ids: Vec<&'static str> = crate::dialect::ids()
        .into_iter()
        .filter(|id| {
            *id == DEFAULT_ID
                || crate::dialect::markup_of(Grammar::shipped())
                    .iter()
                    .any(|(_, close)| nope(id).trim_end().ends_with(close))
        })
        .collect();
    let skipped: Vec<_> = crate::dialect::ids()
        .into_iter()
        .filter(|id| !ids.contains(id))
        .collect();
    assert_eq!(
        skipped,
        ["inkling"],
        "only a form whose block ends with its message has no closer"
    );
    ids
}

/// `block` with its end taken off: still forming.
fn unclosed(id: &str, block: &str) -> String {
    let b = block.trim_end();
    if id == DEFAULT_ID {
        return b
            .strip_suffix('}')
            .expect("a JSON call ends with }")
            .to_string();
    }
    let (_, close) = crate::dialect::markup_of(Grammar::shipped())
        .into_iter()
        .filter(|(_, c)| b.ends_with(c))
        .max_by_key(|(_, c)| c.len())
        .expect("a native block ends with its closer");
    b[..b.len() - close.len()].to_string()
}

/// The looping answer of #947 (a block naming no tool, then the same loose argument lines
/// over and over): the block alone ends nothing now (#1252), so the stream reads on and the
/// settle keeps it all; the read tells the block and runs nothing. The loop itself is the
/// chat's repeat check's, when its record sets one: that drops the stream.
#[test]
fn a_closed_block_that_names_no_tool_ends_nothing_by_itself() {
    let block = xml("reflect", &[("tier", "oneliners"), ("tree", "none")]);
    let t = format!(
        "I'll start by checking what I'm allowed to call.\n\n\n{block}{}",
        loose().repeat(150)
    );
    assert_eq!(
        live("claude-sonnet-5-5", Some(XML_ID), &t),
        None,
        "the stream reads past the block"
    );
    assert_eq!(end_of(&t, of(XML_ID)), None);
    assert_eq!(
        settle(&t, of(XML_ID)),
        (t.as_str(), None),
        "the settle cuts nothing either"
    );
    let r = super::read::read_at(&t, of(XML_ID), false);
    assert!(
        r.bad.is_some() && r.slips.is_none(),
        "it reads bad: nothing runs, it is re-asked: {r:?}"
    );
    let cfg = crate::repeat_check::Config::default();
    let (why, at) = live_why("claude-sonnet-5-5", Some(XML_ID), &t, Some(cfg))
        .expect("the repeat check drops the loop");
    assert_eq!(why, Why::Repeat);
    assert!(
        at < t.len() / 4,
        "dropped early in the loop: {at} of {}",
        t.len()
    );
}

/// The same in every call form: a closed block that cannot run, then text that opens no
/// block, ends nothing.
#[test]
fn every_form_reads_on_past_a_closed_bad_block_followed_by_loose_text() {
    for id in closing_forms() {
        let block = nope(id);
        let t = format!("Checking.\n{block}{}", loose().repeat(20));
        assert_eq!(end_of(&t, of(id)), None, "{id}: {t}");
        let t = format!(
            "Checking.\n{block}{}",
            "and then some more words\n".repeat(40)
        );
        assert_eq!(end_of(&t, of(id)), None, "{id}");
    }
}

/// Live, in our JSON form and two native ones: the stream reads on after a closed bad
/// block, to the good call after it, and is dropped only at the `stop`.
#[test]
fn the_live_reader_reads_on_past_a_closed_bad_block() {
    for (model, id) in [
        ("claude-sonnet-5-5", DEFAULT_ID),
        ("qwen3-8b", "qwen3"),
        ("gemma-4-e2b", "gemma4"),
    ] {
        let head = format!("Checking.\n{}{}{}", nope(id), send_to(id, "c"), done(id));
        let t = format!("{head}{}", "more words on and on\n".repeat(400));
        let at = live(model, None, &t).unwrap_or_else(|| panic!("{id}: cut live"));
        assert_eq!(
            &t[..at],
            settle(&t, of(id)).0,
            "{id}: cut where the settle cuts"
        );
        assert!(
            head.starts_with(&t[..at]) && at > head.len() - done(id).len(),
            "{id}: cut at the done: {}",
            &t[..at]
        );
    }
}

/// THE SAME BAD BLOCK THREE TIMES IN A ROW ends the answer at its third end, in every form
/// (the call-repeat rule, for a block that reads no call): a model looping on one broken
/// block is cut, streamed or whole, and the read tells the blocks.
#[test]
fn the_same_bad_block_three_times_in_a_row_ends_the_answer_in_every_form() {
    for id in closing_forms() {
        let head = format!("Checking.\n{}{}", send(id), nope(id).repeat(REPEATS));
        let t = format!("{head}{}", nope(id).repeat(40));
        assert_eq!(
            end_of(&t, of(id)),
            Some((head.trim_end().len(), End::Malformed)),
            "{id}: {t}"
        );
        assert_eq!(settle(&t, of(id)), (head.trim_end(), None), "{id}");
        // two in a row, a good call, two more: no row of three
        let t = format!(
            "{}{}{}",
            nope(id).repeat(REPEATS - 1),
            send(id),
            nope(id).repeat(REPEATS - 1)
        );
        assert_eq!(end_of(&t, of(id)), None, "{id}: {t}");
        // three different bad blocks: no row either
        let other = |n: &str| rendered(id, &[(n, serde_json::json!({}))]);
        let t = format!("{}{}{}", other("nope_a"), other("nope_b"), other("nope_c"));
        assert_eq!(end_of(&t, of(id)), None, "{id}: {t}");
    }
    for (model, form, id) in [
        ("claude-sonnet-5-5", None, DEFAULT_ID),
        ("claude-sonnet-5-5", Some(XML_ID), XML_ID),
        ("qwen3-8b", None, "qwen3"),
    ] {
        let head = format!("Checking.\n{}{}", send(id), nope(id).repeat(REPEATS));
        let t = format!("{head}{}", nope(id).repeat(40));
        let at = live(model, form, &t).unwrap_or_else(|| panic!("{id}: cut live"));
        assert_eq!(&t[..at], head.trim_end(), "{id}: cut where the settle cuts");
        let r = super::read::read_at(&t[..at], of(id), false);
        assert_eq!(
            crate::tool_parse::calls_of(Grammar::shipped(), &r.text).len(),
            1,
            "{id}: {r:?}"
        );
        assert!(r.slips.is_some(), "{id}: the bad blocks are told: {r:?}");
    }
}

/// An answer of bad blocks only, all different: it ends where its stream does, and the
/// read re-asks it whole (nothing ran).
#[test]
fn an_answer_of_bad_blocks_only_ends_with_its_stream_and_is_reasked() {
    for id in closing_forms() {
        let other = |n: &str| rendered(id, &[(n, serde_json::json!({}))]);
        let t = format!(
            "Checking.\n{}{}{}",
            other("nope_a"),
            other("nope_b"),
            other("nope_c")
        );
        assert_eq!(settle(&t, of(id)), (t.as_str(), None), "{id}");
        let r = super::read::read_at(&t, of(id), false);
        assert!(r.bad.is_some() && r.slips.is_none(), "{id}: {r:?}");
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
    let open = unclosed(
        XML_ID,
        &xml("send", &[("routing", "{\"target_id\":\"a\"}")]),
    );
    let t = format!(
        "{open}\n{}\n{}",
        param_open("bytes"),
        "é a line of a file\n".repeat(300)
    );
    assert_eq!(live("claude-sonnet-5-5", Some(XML_ID), &t), None);
}

/// A closed block that CAN run, then loose text: nothing ends; a good block and a bad one
/// then text: nothing ends either (#1252).
#[test]
fn a_good_closed_block_followed_by_text_reads_on() {
    for id in crate::dialect::ids() {
        let t = format!(
            "Checking.\n{}{}",
            send(id),
            "and then some more words\n".repeat(40)
        );
        assert_eq!(end_of(&t, of(id)), None, "{id}: {t}");
    }
    for id in closing_forms() {
        let t = format!("{}{}{}", send(id), nope(id), "more words\n".repeat(40));
        assert_eq!(end_of(&t, of(id)), None, "{id}");
    }
    // a done before the bad block still ends the answer at the done
    let t = format!(
        "{}{}{}{}",
        xml_send("a"),
        xml("stop", &[("reason", "finished")]),
        xml("reflect", &[("tier", "x")]),
        loose().repeat(10)
    );
    assert_eq!(end_of(&t, of(XML_ID)).map(|e| e.1), Some(End::Terminal));
}

/// A good call inside a wrapper tag, read in our JSON form: the wrapper is the settle's
/// to judge, the call itself can run, so the answer is not ended at it.
#[test]
fn a_good_call_in_a_wrapper_does_not_end_our_form() {
    let (o, c) = (opener(NATIVE_ID), closer(NATIVE_ID));
    let t = format!("{o}\n{}{c}\n{o}\n", json_send("a"));
    assert_eq!(end_of(&t, of(DEFAULT_ID)), None);
}

// ─── THE SAME CUT, streamed or whole (#1252) ─────────────────────────────────────────

/// A good call, a bad block, a good call, then a `stop` and more text, in every form (each
/// written by its own renderer): the live reader reads past the bad block and drops the
/// stream at the `stop`, the settle of the whole answer cuts it there too, and the read
/// runs both good calls and the `stop` and tells the bad block. With no `stop`, neither
/// cuts anything.
#[test]
fn the_stream_and_the_whole_read_run_the_same_calls_around_a_bad_block() {
    for id in closing_forms() {
        let head = format!(
            "{}{}{}{}",
            send_to(id, "a"),
            nope(id),
            send_to(id, "c"),
            done(id)
        );
        let t = format!("{head}{}", send_to(id, "z").repeat(40));
        let kept = settle(&t, of(id)).0;
        assert!(
            head.starts_with(kept) && kept.len() > head.len() - done(id).len(),
            "{id}: the settle cuts at the done: {kept}"
        );
        let r = super::read::read_at(kept, of(id), false);
        let calls = crate::tool_parse::calls_of(Grammar::shipped(), &r.text);
        assert_eq!(
            calls.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            ["send", "send", "stop"],
            "{id}: {r:?}"
        );
        assert!(
            format!("{:?}", calls[1]).contains("\"c\""),
            "{id}: {calls:?}"
        );
        assert!(
            r.slips
                .as_ref()
                .is_some_and(|s| s.contains("The other 3 calls of this answer ran")),
            "{id}: the bad block is told: {r:?}"
        );
        // no done: nothing is cut
        let t = format!("{}{}{}", send_to(id, "a"), nope(id), send_to(id, "c"));
        assert_eq!(settle(&t, of(id)), (t.as_str(), None), "{id}");
    }
    // live, the stream is dropped where the settle cuts
    for (model, form, id) in [
        ("claude-sonnet-5-5", None, DEFAULT_ID),
        ("claude-sonnet-5-5", Some(XML_ID), XML_ID),
        ("qwen3-8b", None, "qwen3"),
        ("gemma-4-e2b", None, "gemma4"),
    ] {
        let head = format!(
            "{}{}{}{}",
            send_to(id, "a"),
            nope(id),
            send_to(id, "c"),
            done(id)
        );
        let t = format!("{head}{}", send_to(id, "z").repeat(40));
        let at = live(model, form, &t).unwrap_or_else(|| panic!("{id}: cut live"));
        assert_eq!(
            &t[..at],
            settle(&t, of(id)).0,
            "{id}: the stream is cut at the same place"
        );
    }
}
