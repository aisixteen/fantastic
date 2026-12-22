//! A family's form whose call is our own JSON object between two marks (`res/dialect.json`,
//! `framed`): the object is read and written as it is, so every value keeps its type. No
//! chat template writes it: a server that takes messages applies the template itself, and
//! what stands in a message is text.

use super::json::{call_body, not_json, render_one};
use super::model::escape_tags;
use super::parts::{Blocks, What};
use super::{native, unread, Body, Call, Dialect, Holds, Reader, FORM_BLOCK};
use crate::grammar::Grammar;
use crate::model_format::texts::FAULT_CUT;
use serde_json::Value;

/// The block `text` opens with: where it ends, and what it holds.
fn block(g: &Grammar, (open, close): (&str, &str), text: &str) -> (usize, What) {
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
            let rest = text[at..].trim_start();
            if let (true, None) = (rest.starts_with(close), &why) {
                return (text.len() - rest.len() + close.len(), What::Calls(calls));
            }
            // its closer still to come
            if close.starts_with(rest) {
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
            block: Box::new(move |text| vec![block(g, marks, text)]),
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
