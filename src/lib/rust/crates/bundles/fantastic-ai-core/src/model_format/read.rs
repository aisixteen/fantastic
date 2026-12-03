//! THE ANSWER, READ ONCE (#854): a pass's finished raw text, read with the dialect's
//! `parse` ([`crate::dialect`]) into prose and calls of ours — no incremental call parsing
//! and no streaming reader: the live stream shows text only, and what runs is read here,
//! when the answer is whole.
//!
//! What comes out ([`Read`]):
//! - `text`, the answer as it is STORED: its prose and its calls in OUR form
//!   (`{json}`), thinking marked. For a model of our own form it is the raw
//!   answer, byte for byte; for a native dialect, its thinking, its prose, then its calls
//!   written in our form.
//! - `bad`, the report that re-asks the answer, when it holds a call that cannot run: a
//!   call that is not JSON, a call no tool is named by, a call [`from_call`] refuses, a
//!   wrapper around a call, a foreign call syntax ([`crate::call_check`]). The words are
//!   the router's (S10).
//! - `open`, the answer of our own form ended inside a call: the cut path, never re-asked;
//!   nothing of the pass is dispatched.
//! - `cut`, a native answer the provider stopped at its output bound with a tool marker of
//!   the dialect after its last whole call: the whole calls are dispatched, the cut one is
//!   named as not sent in the stored text.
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
    /// The answer of our own form ended inside a call.
    pub(crate) open: bool,
    /// A native answer cut at the output bound inside a call: its whole calls go out.
    pub(crate) cut: bool,
}

/// The `call NOT dispatched` report of a call that is not JSON, or not closed: `fault`,
/// then `block`, WHOLE and defanged.
fn malformed(fault: &str, block: &str) -> String {
    crate::model_format::texts::REPORT_NOT_DISPATCHED
        .replace("{fault}", fault)
        .replace("{hint}", HINT)
        .replace("{block}", &defang(fantastic_bundle::py_strip(block)))
}

/// Read the finished answer `raw` for a pass of `decl`.
#[cfg(test)]
pub(crate) fn read(raw: &str, decl: &Decl) -> Read {
    read_at(raw, decl, false)
}

/// Whether a provider's stop reason says the output stopped AT its bound (`max_tokens`
/// is how every backend reports an OpenAI-style `length`).
pub(crate) fn at_bound(stop_reason: Option<&str>) -> bool {
    matches!(stop_reason, Some("max_tokens" | "length"))
}

/// [`read`], knowing whether the provider stopped the answer at its output bound
/// (`bound`, [`at_bound`]): only then can a native call left half written be a CUT.
pub(crate) fn read_at(raw: &str, decl: &Decl, bound: bool) -> Read {
    let d = decl.dialect;
    if d.id == DEFAULT_ID {
        ours(raw, d)
    } else {
        theirs(raw, d, bound)
    }
}

/// An answer of our own form: stored as it is, its calls checked where they stand.
fn ours(raw: &str, d: &Dialect) -> Read {
    let scanned = markup::scan(raw);
    if scanned.last().is_some_and(|s| matches!(s.found.body, Body::Open)) {
        return Read { text: raw.to_string(), bad: None, open: true, cut: false };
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
    Read { text: raw.to_string(), bad: (!blocks.is_empty()).then(|| blocks.join("\n\n")), open: false, cut: false }
}

/// Stand-ins for `<` and `[` inside code (fences, backtick spans) and thinking: a native
/// call written there is shown, not run — the code mask, whatever the form (owner,
/// 2026-12-03). Private-use characters, put back once the answer is read.
const GUARD_LT: char = '\u{E000}';
const GUARD_SQ: char = '\u{E001}';

/// `raw` with every `<` and `[` inside code or thinking replaced by its stand-in. A native
/// call block is no code of the prose (DeepSeek writes a fenced JSON inside its block): it
/// is filled first, so only code OUTSIDE call blocks is masked — and a block opened inside
/// prose code is masked with it.
fn guarded(raw: &str) -> String {
    let mut fill = raw.to_string();
    for (open, close) in dialect::NATIVE_BLOCKS {
        let mut at = 0usize;
        while let Some(o) = fill[at..].find(open).map(|r| at + r) {
            let end = fill[o + open.len()..].find(close).map_or(fill.len(), |r| o + open.len() + r + close.len());
            let filled: String = fill[o..end].chars().flat_map(|c| if c == '\n' { vec!['\n'] } else { vec!['x'; c.len_utf8()] }).collect();
            fill.replace_range(o..end, &filled);
            at = end;
        }
    }
    let masked = crate::tool_parse::markup::code_masked(&fill);
    let mb = masked.as_bytes();
    raw.char_indices()
        .map(|(i, c)| match c {
            '<' if mb[i] == b' ' => GUARD_LT,
            '[' if mb[i] == b' ' => GUARD_SQ,
            c => c,
        })
        .collect()
}

/// The stand-ins put back.
fn unguarded(s: &str) -> String {
    s.replace(GUARD_LT, "<").replace(GUARD_SQ, "[")
}

/// An answer of a model's own call form: read by its dialect's parser, stored in our form.
/// Code and thinking are guarded first, so no call block inside them is read.
fn theirs(raw: &str, d: &Dialect, bound: bool) -> Read {
    let mut r = theirs_guarded(&guarded(raw), d, bound);
    r.text = unguarded(&r.text);
    r.bad = r.bad.map(|b| unguarded(&b));
    r
}

/// The prose of a native answer closed where it leaves a fence or a thought open, so the
/// calls stored after it read back as calls.
fn closed_prose(prose: &str) -> String {
    let mut out = prose.trim_end().to_string();
    let fences = out.lines().filter(|l| l.trim_start().starts_with("```")).count();
    if fences % 2 == 1 {
        out.push_str("\n```");
    }
    if out.rfind(THINK_OPEN).is_some_and(|o| out.rfind(THINK_CLOSE).is_none_or(|c| c < o)) {
        out.push_str(THINK_CLOSE);
    }
    out
}

fn theirs_guarded(raw: &str, d: &Dialect, bound: bool) -> Read {
    // the thinking split reads only what stands before the first call block: a native
    // call's text may hold a think marker (a file's text), which is no closer
    let (head, tail) = call_split(raw, d);
    let answer = format!("{}{tail}", crate::think::without_thinking(head));
    let parsed = (d.parse)(&answer);
    // THE CUT (owner, 2026-12-03): the provider stopped at its output bound AND a tool
    // marker of the dialect stands after the last call it could read
    let cut = if bound { cut_of(&answer, d, &parsed) } else { None };
    let (prose, calls, tail) = match (cut, parsed) {
        (Some((prose, calls, tail)), _) => (prose, calls, Some(tail)),
        (None, Ok((prose, calls))) => (prose, calls, None),
        (None, Err(fault)) => {
            let text = stored(head, &answer, &[]);
            return Read { text, bad: Some(malformed(&fault, &answer)), open: false, cut: false };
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
    let prose = closed_prose(&prose);
    let mut text = stored(head, &prose, &calls);
    // the stored text must give back the calls dispatch will run
    let back = markup::scan(&unguarded(&text)).into_iter().filter(|s| s.wrapper.is_none() && matches!(s.found.body, Body::Call(_))).count();
    if back != calls.len() {
        blocks.push(crate::model_format::texts::FAULT_STORED_CALLS.to_string());
    }
    if let Some(tail) = &tail {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&crate::stream_parts::unsent_line(tail));
    }
    Read { text, bad: (!blocks.is_empty()).then(|| blocks.join("\n\n")), open: false, cut: tail.is_some() }
}

/// A cut answer of a native dialect: (the prose before the cut call, the whole calls
/// before it, the cut call's text from its start), when a call block of the dialect stands
/// after the last call the parser read: the text before the LAST block start reads to the
/// calls the whole text does (a format that skips a broken call reads the same count), and
/// the last block gave none.
fn cut_of(answer: &str, d: &Dialect, parsed: &Result<(String, Vec<dialect::Call>), String>) -> Option<(String, Vec<dialect::Call>, String)> {
    let at = *(d.starts)(answer).last()?;
    let (prose, calls) = (d.parse)(&answer[..at]).ok().filter(|(prose, _)| !(d.marker)(prose))?;
    match parsed {
        Ok((_, all)) if all.len() != calls.len() => None,
        _ => Some((prose, calls, answer[at..].to_string())),
    }
}

/// `raw` split just past the end of the first tool marker of `d` that stands outside a
/// thought: (the text up to it, the rest, the call block). No marker, or one inside a
/// thought: all of it, and nothing.
fn call_split<'a>(raw: &'a str, d: &Dialect) -> (&'a str, &'a str) {
    if !(d.marker)(raw) {
        return (raw, "");
    }
    // the smallest prefix that holds a marker: where that marker ends
    let ends: Vec<usize> = raw.char_indices().map(|(i, c)| i + c.len_utf8()).collect();
    let (mut lo, mut hi) = (0usize, ends.len() - 1);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if (d.marker)(&raw[..ends[mid]]) {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    let at = ends[lo];
    let head = &raw[..at];
    let seen = &head[crate::think::stray_end(head)..];
    let in_thought = seen.rfind(THINK_OPEN).is_some_and(|o| seen.rfind(THINK_CLOSE).is_none_or(|c| c < o));
    if in_thought {
        (raw, "")
    } else {
        (head, &raw[at..])
    }
}

/// The stored text of a native answer: its thinking marked, its prose, its calls in our
/// form one to a line.
fn stored(thought: &str, prose: &str, calls: &[dialect::Call]) -> String {
    let mut out = String::new();
    if let Some(t) = crate::think::thinking_fields(thought).get("thinking").and_then(serde_json::Value::as_str) {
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
