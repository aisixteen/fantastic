//! THE END OF AN ANSWER (#947): the first `done`/`stop`, the first finished malformed
//! block, or the same call three times in a row ends it, in every call form; the live
//! reader reads only the stable prefix and drops the stream there.

use super::end::{end_of, settle, End, Live};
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

/// The text fed to a live reader one character at a time: where it ended, if it did.
fn live(model: &str, form: Option<&str>, text: &str) -> Option<usize> {
    let mut l = Live::new(model, form);
    let mut so_far = String::new();
    for ch in text.chars() {
        so_far.push(ch);
        if let Some(at) = l.end(&so_far) {
            return Some(at);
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
    assert_eq!(end_of(&t, of(XML_ID), true), None);
    let t = format!("{}{}", json_send("a").repeat(2), json_send("b"));
    assert_eq!(end_of(&t, of(DEFAULT_ID), true), None);
}

#[test]
fn a_finished_malformed_block_ends_the_answer_one_still_forming_does_not() {
    let bad = "<invoke name=\"send\">\nnot a parameter\n</invoke>\n\n";
    let t = format!("{}{bad}{}", xml_send("a"), xml_send("b").repeat(40));
    let at = live("claude-sonnet-5-5", Some(XML_ID), &t).expect("cut at the block after the bad one");
    assert_eq!(&t[..at], format!("{}{bad}", xml_send("a")).trim_end());
    assert_eq!(end_of(&t, of(XML_ID), false).map(|e| e.1), Some(End::Malformed));
    // a block still forming at the end is no fault
    let forming = format!("{}<invoke name=\"send\">\n<parameter name=\"routing\">{{\"target_id\"", xml_send("a"));
    assert_eq!(end_of(&forming, of(XML_ID), false), None);
    let forming = format!("{}{{\"name\":\"send\",\"arguments\":{{\"routing\"", json_send("a"));
    assert_eq!(end_of(&forming, of(DEFAULT_ID), false), None);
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
