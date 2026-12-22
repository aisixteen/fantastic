//! WHAT A STORED TEXT HOLDS BESIDE ITS PROSE (#1313): the calls and the replies, stored as
//! JSON in every chat, and the text a model reads of them: each in the dialect of its chat.
//!
//! A REPLY is a JSON object or list on one line, under its `[reply to …]` header (a line that
//! says whose fault an error is, or the call's deadline, may stand between), after the
//! words that open a job's end or the action an inquiry proposes, or after an agent's own
//! `[head]` on its line (`[bundles create done] {…}`). Its text is what
//! [`Dialect::write`] makes of the value; the lines around it stay as they are.

use serde_json::Value;

use super::{fill, texts};
use crate::dialect::{Dialect, Say};
use crate::grammar::Grammar;
use crate::route::header;

/// Whose text a stored text is: what in it is the kernel's, and so written for the model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Whose {
    /// The model's own answer, or a text of ours that shows a call: its calls.
    Calls,
    /// A row the chat wrote itself: its calls and its replies.
    Chat,
    /// Another sender's: the replies passed on in it; every other byte is the sender's.
    Other,
    /// A text put to a summary, its calls in words already: its replies, and a proposed
    /// action as the value it is, for no call stands in a summary's prompt.
    Told,
}

/// A reply found in a stored text.
struct Reply {
    /// Where its value stands.
    start: usize,
    end: usize,
    value: Value,
    /// The verb it answers, when a header names it.
    verb: Option<String>,
    /// It is no answer but a call to approve: the action an inquiry proposes.
    action: bool,
}

/// The verbs of a chat that give rows back, and the key that holds them.
const ROWS: [(&str, &str); 2] = [("recall", "messages"), ("rows", "rows")];

/// The JSON object or list `line` is, whole.
fn value_of(line: &str) -> Option<Value> {
    if !line.starts_with(['{', '[']) {
        return None;
    }
    serde_json::from_str::<Value>(line)
        .ok()
        .filter(|v| matches!(v, Value::Object(_) | Value::Array(_)))
}

/// Where the value starts in a line that opens with words of ours: a job's end, the action
/// an inquiry proposes.
/// (`true`).
fn after_words(line: &str) -> Option<(usize, bool)> {
    let action = crate::REFUSALS.text("verbs.proposed_action").trim_start();
    if line.starts_with(action) {
        return Some((action.len(), true));
    }
    crate::route::ended_job_id(line)?;
    line.find("] ").map(|at| (at + 2, false))
}

/// Where the object starts in a line an agent wrote as `[its head] {…}`: what it tells of an
/// outcome, a value like a reply's.
fn after_head(line: &str) -> Option<(usize, bool)> {
    let at = line.starts_with('[').then(|| line.find("] {"))??;
    Some((at + 2, false))
}

/// The call an `action` is: a `send` of its payload to its target.
fn action_call(g: &Grammar, action: &Value) -> Option<crate::dialect::Call> {
    Some(crate::dialect::Call {
        name: g.tool("send").to_string(),
        arguments: serde_json::json!({
            g.key("routing"): {"target_id": action.get("target")?},
            g.key("payload"): action.get("payload")?,
        }),
    })
}

/// Whether `line` is one the kernel writes between a reply's header and its value.
fn between(line: &str) -> bool {
    [
        texts::REPLY_FAULT_CALLER,
        texts::REPLY_FAULT_SYSTEM,
        crate::REFUSALS.text("route.deadline_line"),
    ]
    .iter()
    .any(|t| {
        t.trim_end()
            .split_once('{')
            .is_some_and(|(head, _)| line.starts_with(head))
    })
}

/// The replies of `text`, in order.
fn replies(g: &Grammar, text: &str) -> Vec<Reply> {
    let mut out = Vec::new();
    let mut headed: Option<String> = None;
    let mut at = 0usize;
    for line in text.split_inclusive('\n') {
        let start = at;
        at += line.len();
        let line = line.trim_end_matches(['\n', '\r']);
        if let Some(tag) = header::reply(g, line).filter(|t| t.end == line.len()) {
            headed = Some(tag.verb);
            continue;
        }
        let from = after_words(line).or_else(|| after_head(line));
        if headed.is_none() && from.is_none() {
            continue;
        }
        let (from, action) = from.unwrap_or((0, false));
        if let Some(value) = value_of(&line[from..]) {
            out.push(Reply {
                start: start + from,
                end: start + line.len(),
                value,
                verb: headed.take(),
                action,
            });
        } else if !between(line) {
            headed = None;
        }
    }
    out
}

/// The part of a row before what the kernel answered in it: past the first reply header or
/// job end a text holds values, and what a value holds (a file, a page) is nobody's call.
pub(crate) fn before_replies(text: &str) -> &str {
    let g = Grammar::shipped();
    let mut at = 0usize;
    for line in text.split_inclusive('\n') {
        let whole = line.trim_end_matches(['\n', '\r']);
        if header::reply(g, whole).is_some() || after_words(whole).is_some() {
            break;
        }
        at += line.len();
    }
    &text[..at]
}

/// `value`, a reply to `verb`, with the stored rows it gives back written for `d`.
fn with_rows(d: &Dialect, verb: Option<&str>, mut value: Value) -> Result<Value, String> {
    let key = ROWS.iter().find(|(v, _)| Some(*v) == verb).map(|(_, k)| *k);
    let rows = key
        .and_then(|k| value.get_mut(k))
        .and_then(Value::as_array_mut);
    for row in rows.into_iter().flatten() {
        if let Some(s) = row_text(d, row) {
            row["content"] = Value::String(s?);
        }
    }
    Ok(value)
}

/// The text of a stored `row` given back, as a chat of the dialect `d` reads it; `None` when
/// it holds no text.
pub(crate) fn row_text(d: &Dialect, row: &Value) -> Option<Result<String, String>> {
    let whose = match row.get("role").and_then(Value::as_str) {
        Some("user") => Whose::Other,
        _ => Whose::Calls,
    };
    let text = row.get("content")?.as_str()?;
    Some(written(d, text, whose))
}

/// `text` as a chat of the dialect `d` reads it.
pub(crate) fn written(d: &Dialect, text: &str, whose: Whose) -> Result<String, String> {
    if d.rows_are_its_text {
        return Ok(text.to_string());
    }
    let prose = |t: &str| match whose {
        Whose::Other | Whose::Told => d.write(Say::Text(t)),
        _ => d.render_text(t),
    };
    if whose == Whose::Calls {
        return prose(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut at = 0usize;
    for r in replies(Grammar::shipped(), text) {
        out.push_str(&prose(&text[at..r.start])?);
        at = r.end;
        if r.action && whose != Whose::Told {
            // on lines of its own, as a call stands
            if let Some(call) = action_call(Grammar::shipped(), &r.value) {
                out.truncate(out.trim_end().len());
                out.push('\n');
                out.push_str(&d.write(Say::Calls(&[call]))?);
            } else {
                out.push_str(&d.value(&r.value));
            }
            continue;
        }
        let value = with_rows(d, r.verb.as_deref(), r.value)?;
        out.push_str(&d.write(Say::Reply(&value))?);
    }
    out.push_str(&prose(&text[at..])?);
    Ok(out)
}

/// `value`, the reply to `verb`, as a chat of the dialect `d` reads it: what its size is
/// measured on.
pub(crate) fn reply(d: &Dialect, verb: &str, value: &Value) -> Result<String, String> {
    if d.rows_are_its_text || !matches!(value, Value::Object(_) | Value::Array(_)) {
        return Ok(crate::tool_parse::render_reply(value));
    }
    d.write(Say::Reply(&with_rows(d, Some(verb), value.clone())?))
}

/// The first line of a JSON body, cut anywhere, as words: its texts decoded, a name before
/// its value, no JSON. A line that is no JSON stays.
pub(crate) fn outline(line: &str) -> String {
    if !line.starts_with(['{', '[']) {
        return line.to_string();
    }
    let mut out = String::new();
    let mut at = 0usize;
    while let Some(c) = line[at..].chars().next() {
        if c == '"' {
            let rest = &line[at + 1..];
            let mut esc = false;
            let end = rest.char_indices().find_map(|(i, c)| {
                let shut = c == '"' && !esc;
                esc = c == '\\' && !esc;
                shut.then_some(i)
            });
            let raw = &rest[..end.unwrap_or(rest.len())];
            // a text cut inside an escape loses it
            let text = (0..=raw.len().min(12))
                .filter_map(|n| raw.get(..raw.len() - n))
                .find_map(|r| serde_json::from_str::<String>(&format!("\"{r}\"")).ok())
                .unwrap_or_default();
            out.push_str(&text.split_whitespace().collect::<Vec<_>>().join(" "));
            at += 1 + end.map_or(rest.len(), |e| e + 1);
            continue;
        }
        match c {
            '{' | '}' | '[' | ']' => {}
            ':' | ',' => {
                out.push(c);
                out.push(' ');
            }
            c => out.push(c),
        }
        at += c.len_utf8();
    }
    out.trim_end_matches([' ', ',', ':']).to_string()
}

/// How to get a reply's body again: the call that produced it, its long texts cut; a call
/// shown cut is said to be, for it is not the one to send.
pub(crate) fn resend(target: &str, payload: &Value) -> String {
    /// How much of a text the call shows.
    const TEXT: usize = 200;
    fn cut(v: &Value) -> Value {
        match v {
            Value::String(s) if s.chars().count() > TEXT => {
                Value::String(s.chars().take(TEXT).chain(['\u{2026}']).collect())
            }
            Value::Array(a) => Value::Array(a.iter().map(cut).collect()),
            Value::Object(m) => Value::Object(m.iter().map(|(k, v)| (k.clone(), cut(v))).collect()),
            other => other.clone(),
        }
    }
    let shown = cut(payload);
    let text = if shown == *payload {
        crate::REFUSALS.text("route.resend")
    } else {
        crate::REFUSALS.text("route.resend_cut")
    };
    let mut payload = shown;
    if let Some(p) = payload.as_object_mut() {
        p.shift_remove("client_id");
        p.shift_remove("_call_stack");
    }
    let g = Grammar::shipped();
    let call = crate::dialect::Call {
        name: g.tool("send").to_string(),
        arguments: serde_json::json!({
            g.key("routing"): {"target_id": target},
            g.key("payload"): payload,
        }),
    };
    fill(text, &[("call", &crate::dialect::render_one(g, &call))])
}
