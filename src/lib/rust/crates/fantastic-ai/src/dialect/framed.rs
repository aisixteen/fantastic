//! A family's form whose call is our own JSON object between two marks (`res/dialect.json`,
//! `framed`): the object is read and written as it is, so every value keeps its type. No
//! chat template writes it: a server that takes messages applies the template itself, and
//! what stands in a message is text.

use super::json::{call_body, not_json, render_one};
use super::model::escape_tags;
use super::parts::{Blocks, What};
use super::{native, unread, Body, Call, Dialect, Holds, Reader, FORM_BLOCK};
use crate::grammar::Grammar;
use crate::model_format::fill;
use crate::model_format::texts::{FAULT_CUT, FAULT_STRAY_CLOSER};
use serde_json::Value;

/// The block `text` opens with: where each piece of it ends, and what it holds. A whole call
/// is read by its own end: what stands between it and the closer is told, and the call runs.
fn block(g: &Grammar, marks: (&str, &str), text: &str) -> Vec<(usize, What)> {
    let (open, close) = marks;
    if let Some((call, at, until)) = whole(g, marks, text) {
        let (until, end) = until;
        let over = text[at..until].trim();
        if over.is_empty() {
            return vec![(end, What::Calls(vec![call]))];
        }
        let why = fill(FAULT_STRAY_CLOSER, &[("tag", over)]);
        return vec![
            (at, What::Calls(vec![call])),
            (end, What::Fault(why, Vec::new())),
        ];
    }
    vec![unreadable(g, (open, close), text)]
}

/// The call `text` opens with, when its object is whole and the block's closer follows it
/// before another block or object opens, or in the closer's place one word that is none: (the
/// call, where its object ends, (where the closer starts, where the block ends)).
fn whole(
    g: &Grammar,
    (open, close): (&str, &str),
    text: &str,
) -> Option<(Call, usize, (usize, usize))> {
    let mut de = serde_json::Deserializer::from_str(&text[open.len()..]).into_iter::<Value>();
    let Some(Body::Call(call)) = call_body(g, &de.next()?.ok()?) else {
        return None;
    };
    let at = open.len() + de.byte_offset();
    let ends = |over: &str| !over.contains(open) && !over.contains('{');
    if let Some(n) = text[at..].find(close).filter(|n| ends(&text[at..at + n])) {
        return Some((call, at, (at + n, at + n + close.len())));
    }
    // on the call's own line any word, below it only one that opens as a mark or a bracket
    let below = text[at..].len() - text[at..].trim_start().len();
    let line = text[at + below..].lines().next().unwrap_or_default();
    let word = line.trim();
    let one = !word.is_empty()
        && !word.contains(char::is_whitespace)
        && ends(word)
        && (!text[at..at + below].contains('\n') || word.starts_with(['<', '>', '}', ']', ')']));
    let end = at + below + line.trim_end().len();
    // the closer itself still to come is no other word
    (one && !close.starts_with(word)).then_some((call, at, (end, end)))
}

/// A block no whole call and closer were read of: where it ends, and what it is.
fn unreadable(g: &Grammar, (open, close): (&str, &str), text: &str) -> (usize, What) {
    let body = open.len();
    let json = &text[body..];
    let cut = |calls| (text.len(), What::Open(FAULT_CUT.to_string(), calls));
    // where a block that does not read ends: at its closer, else where the next one opens
    let broken = |from: usize, why: String, calls: Vec<Call>| {
        let end = text[from..]
            .find(close)
            .map(|c| from + c + close.len())
            .into_iter()
            .chain(text[from..].find(open).map(|o| from + o))
            .min();
        match end {
            Some(end) => (end, What::Fault(why, calls)),
            None => (text.len(), What::Open(why, calls)),
        }
    };
    let mut de = serde_json::Deserializer::from_str(json).into_iter::<Value>();
    match de.next() {
        None => cut(Vec::new()),
        Some(Ok(v)) => {
            let at = body + de.byte_offset();
            let (why, calls) = match call_body(g, &v) {
                Some(Body::Call(c)) => (None, vec![c]),
                Some(Body::Bad(why)) => (Some(why), Vec::new()),
                _ => (Some(unread()), Vec::new()),
            };
            // its closer still to come
            if close.starts_with(text[at..].trim_start()) {
                return cut(calls);
            }
            broken(at, why.unwrap_or_else(unread), calls)
        }
        Some(Err(e)) if e.is_eof() && !json.contains(close) => cut(Vec::new()),
        Some(Err(e)) => broken(body, not_json(&e), Vec::new()),
    }
}

/// The dialect `id`, written in the grammar `g`.
pub(super) fn framed_dialect(id: &'static str, g: &'static Grammar) -> Dialect {
    let marks = native::framed(id);
    let tags = [marks.0.to_string(), marks.1.to_string()];
    let written = tags.clone();
    Dialect {
        id,
        grammar: g,
        form: FORM_BLOCK,
        rows_are_its_text: false,
        holds: Holds::Json,
        reader: Reader::Blocks(Blocks {
            openers: vec![marks.0],
            closers: vec![marks.1],
            ahead: String::new(),
            block: Box::new(move |text| block(g, marks, text)),
        }),
        calls: Box::new(move |calls| {
            Ok(calls
                .iter()
                .map(|c| {
                    let json = escape_tags(&render_one(g, c), &written);
                    format!("{}{json}{}", marks.0, marks.1)
                })
                .collect::<Vec<_>>()
                .join("\n"))
        }),
        reply: Box::new(move |v| {
            Ok(match v {
                Value::String(s) => s.clone(),
                v => escape_tags(&v.to_string(), &tags),
            })
        }),
        value: Box::new(Value::to_string),
        value_in: Box::new(super::object_in),
    }
}
