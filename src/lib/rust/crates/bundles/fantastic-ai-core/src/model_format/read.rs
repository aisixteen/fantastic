//! THE ANSWER, READ ONCE (#854): a pass's finished raw text, read with the dialect's
//! `parse` ([`crate::dialect`]) into prose and calls of ours — no incremental call parsing
//! and no streaming reader: the live stream shows text only, and what runs is read here,
//! when the answer is whole.
//!
//! What comes out ([`Read`]):
//! - `text`, the answer as it is STORED: its prose and its calls in OUR form
//!   (`<call>{json}</call>`), thinking marked. For a model of our own form it is the raw
//!   answer, byte for byte; for a native dialect, its thinking, its prose, then its calls
//!   written in our form.
//! - `bad`, the report that re-asks the answer, when it holds a call that cannot run: a
//!   call that is not JSON, a call no tool is named by, a call [`from_call`] refuses, a
//!   wrapper around a call, a foreign call syntax ([`crate::call_check`]). The words are
//!   the router's (S10).
//! - `open`, the answer ended inside a call: the cut path, never re-asked.
//!
//! [`from_call`]: crate::tool_parse::from_call

use super::texts::HINT;
use super::Decl;
use crate::dialect::{self, Body, Dialect, DEFAULT_ID};
use crate::think::{THINK_CLOSE, THINK_OPEN};
use crate::tool_parse::from_call::tool_call;
use crate::tool_parse::{defang, markup};

/// One finished answer, read.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Read {
    /// The answer as stored: prose and our calls, thinking marked.
    pub(crate) text: String,
    /// The report that re-asks the answer.
    pub(crate) bad: Option<String>,
    /// The answer ended inside a call.
    pub(crate) open: bool,
}

/// The `call NOT dispatched` report of a call that is not JSON, or not closed: `fault`,
/// then `block`, WHOLE and defanged.
fn malformed(fault: &str, block: &str) -> String {
    format!(
        "call NOT dispatched: {fault}. Nothing ran. {HINT}\n\nyour block:\n{}",
        defang(fantastic_bundle::py_strip(block))
    )
}

/// Read the finished answer `raw` for a pass of `decl`.
pub(crate) fn read(raw: &str, decl: &Decl) -> Read {
    let d = decl.dialect;
    if d.id == DEFAULT_ID {
        ours(raw, d)
    } else {
        theirs(raw, d)
    }
}

/// An answer of our own form: stored as it is, its calls checked where they stand.
fn ours(raw: &str, d: &Dialect) -> Read {
    let scanned = markup::scan(raw);
    if scanned.last().is_some_and(|s| matches!(s.found.body, Body::Open)) {
        return Read { text: raw.to_string(), bad: None, open: true };
    }
    let mut blocks: Vec<String> = Vec::new();
    for s in scanned.iter().filter(|s| s.wrapper.is_none()) {
        match &s.found.body {
            Body::Bad(fault) => blocks.push(malformed(fault, &raw[s.found.start..s.found.end])),
            Body::Call(c) => {
                if let Err(fault) = tool_call(c) {
                    blocks.push(fault);
                }
            }
            Body::Open => {}
        }
    }
    blocks.extend(crate::call_check::check(&answer_of(raw), 0, d));
    Read { text: raw.to_string(), bad: (!blocks.is_empty()).then(|| blocks.join("\n\n")), open: false }
}

/// An answer of a model's own call form: read by its dialect's parser, stored in our form.
fn theirs(raw: &str, d: &Dialect) -> Read {
    let answer = crate::think::without_thinking(raw);
    let (prose, calls) = match (d.parse)(&answer) {
        Ok(read) => read,
        Err(fault) => {
            let text = stored(raw, &answer, &[]);
            return Read { text, bad: Some(malformed(&fault, &answer)), open: false };
        }
    };
    let (prose, own) = crate::call_check::other_form(d, &prose);
    let mut blocks: Vec<String> = own;
    for c in &calls {
        if let Err(fault) = tool_call(c) {
            blocks.push(fault);
        }
    }
    blocks.extend(crate::call_check::check(&prose, 0, d));
    Read {
        text: stored(raw, &prose, &calls),
        bad: (!blocks.is_empty()).then(|| blocks.join("\n\n")),
        open: false,
    }
}

/// The stored text of a native answer: its thinking marked, its prose, its calls in our
/// form one to a line.
fn stored(raw: &str, prose: &str, calls: &[dialect::Call]) -> String {
    let mut out = String::new();
    if let Some(t) = crate::think::thinking_fields(raw).get("thinking").and_then(serde_json::Value::as_str) {
        out.push_str(THINK_OPEN);
        out.push_str(t);
        out.push_str(THINK_CLOSE);
        out.push('\n');
    }
    out.push_str(prose.trim());
    for c in calls {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&dialect::render_one(c));
    }
    out
}

/// The ANSWER of a raw text of our own form: every `<think>…</think>` span dropped,
/// except a marker inside a call (a file's text may hold `<think>`, S15): a span opens
/// only outside every call, and one that never closes runs to the end. Text before a stray
/// `</think>` is thinking. Trimmed.
pub(crate) fn answer_of(raw: &str) -> String {
    let mut out = String::new();
    let mut at = crate::think::stray_end(raw);
    for f in dialect::scan(raw) {
        out.push_str(&unthought(&raw[at..f.start]));
        out.push_str(&raw[f.start..f.end]);
        at = f.end;
    }
    out.push_str(&unthought(&raw[at..]));
    fantastic_bundle::py_strip(&out).to_string()
}

/// `text` without its `<think>` spans (an unclosed one runs to the end).
fn unthought(text: &str) -> String {
    let mut out = String::new();
    let mut i = 0usize;
    while let Some(o) = text[i..].find(THINK_OPEN) {
        out.push_str(&text[i..i + o]);
        match text[i + o..].find(THINK_CLOSE) {
            Some(c) => i += o + c + THINK_CLOSE.len(),
            None => return out,
        }
    }
    out.push_str(&text[i..]);
    out
}
