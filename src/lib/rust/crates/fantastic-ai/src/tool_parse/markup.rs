//! The tags of an answer's prose: which tag a call was written inside (a WRAPPER such as
//! `<tool_call>`, which the router refuses, #188), and the tags still open at its end.
//! Code spans and fences are code, not markup.
//!
//! Positions are BYTE offsets; every mask keeps each byte where it was.

use regex::Regex;
use std::sync::OnceLock;

use crate::dialect::{self, Body, Found};
use crate::grammar::Grammar;

/// A tag the model opened and has not closed yet: its byte span and its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenTag {
    /// Byte index of the `<`.
    pub start: usize,
    /// Byte index just past the `>`.
    pub end: usize,
    /// The tag's name, as written.
    pub name: String,
}

/// A tag: a name, then nothing, or attributes written `name="…"`, `name='…'` or
/// `name=value`. Prose such as `a<b and c>d` has bare words where an attribute
/// would be, so it is not a tag.
fn tag_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(
            r#"<(/?)([A-Za-z_][\w.\-]*)((?:\s+[\w:.\-]+\s*=\s*(?:"[^"<>\n]*"|'[^'<>\n]*'|[^\s"'<>=`]+))*\s*)(/?)>"#,
        )
        .expect("tag")
    })
}

/// The answer with every code fence and code span blanked, for the tag walk only
/// (#188): `Vec<String>` in backticks, or a fenced `<div>`, is code, not markup, so
/// it opens no wrapper. Every byte keeps its offset (each char becomes spaces, a
/// newline stays), so positions in the masked text are positions in the answer. A
/// span needs its closing backticks of the same run length before a blank line; an
/// unmatched backtick is a plain character.
pub fn code_masked(g: &Grammar, text: &str) -> String {
    blank_spans(&blank_fences(&blank_thinking(g, text)))
}

/// Blanks the inside of every think region (the grammar's markers) and keeps its tags, so
/// a backtick in thinking cannot open a code span that runs across its closer and hides it.
/// The region stays an open tag, so a call inside thinking is still wrapped
/// in raw content (folds, projection), as route never dispatches it. An unclosed
/// region runs to the end of the text.
fn blank_thinking(g: &Grammar, text: &str) -> String {
    let (open, close) = (g.think_open(), g.think_close());
    let mut out = String::with_capacity(text.len());
    let mut at = 0usize;
    while let Some(off) = text[at..].find(open) {
        let body = at + off + open.len();
        out.push_str(&text[at..body]);
        let stop = text[body..].find(close).map_or(text.len(), |e| body + e);
        out.push_str(&blank(&text[body..stop]));
        at = stop;
        if at == text.len() {
            break;
        }
        out.push_str(close);
        at += close.len();
    }
    out.push_str(&text[at..]);
    out
}

/// Blanks a string, keeping its newlines and its byte length.
fn blank(s: &str) -> String {
    s.chars()
        .flat_map(|c| {
            if c == '\n' {
                vec![c]
            } else {
                vec![' '; c.len_utf8()]
            }
        })
        .collect()
}

/// Blanks every fenced block: a line of three or more backticks or tildes opens it,
/// and a line of the same mark, at least as long, closes it. Unclosed, it runs to
/// the end of the text.
fn blank_fences(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut fence: Option<(char, usize)> = None;
    for line in text.split_inclusive('\n') {
        let t = line.trim_start_matches(' ');
        let mark = t.chars().next().filter(|c| *c == '`' || *c == '~');
        let run = mark.map_or(0, |m| t.chars().take_while(|c| *c == m).count());
        match fence {
            None if run >= 3 => {
                fence = mark.map(|m| (m, run));
                out.push_str(&blank(line));
            }
            None => out.push_str(line),
            Some((m, n)) => {
                out.push_str(&blank(line));
                if mark == Some(m) && run >= n && t[run..].trim().is_empty() {
                    fence = None;
                }
            }
        }
    }
    out
}

/// Blanks every code span: a run of backticks, through the next run of the SAME
/// length, with no blank line between.
fn blank_spans(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0usize;
    let mut i = 0usize;
    while let Some(off) = text[i..].find('`') {
        let start = i + off;
        let run = backticks_at(text, start);
        match closer(text, start + run, run) {
            Some(end) => {
                out.push_str(&text[last..start]);
                out.push_str(&blank(&text[start..end]));
                last = end;
                i = end;
            }
            None => i = start + run,
        }
    }
    out.push_str(&text[last..]);
    out
}

/// The number of backticks in the run at `at`.
fn backticks_at(text: &str, at: usize) -> usize {
    text[at..].bytes().take_while(|b| *b == b'`').count()
}

/// The byte index just past the closing run of `len` backticks, searching from
/// `from`; `None` when a blank line comes first or the text ends.
fn closer(text: &str, from: usize, len: usize) -> Option<usize> {
    let mut i = from;
    while let Some(off) = text[i..].find('`') {
        let p = i + off;
        if text[i..p].contains("\n\n") {
            return None;
        }
        let run = backticks_at(text, p);
        if run == len {
            return Some(p + run);
        }
        i = p + run;
    }
    None
}

/// Whether the tag `<name>` is one of the active form's own markers (its call blocks and
/// reasoning tags). Any other tag is prose.
fn is_marker(g: &Grammar, name: &str) -> bool {
    dialect::wrapper_openers(g).into_iter().any(|o| {
        o.strip_prefix('<')
            .and_then(|r| r.strip_suffix('>'))
            .is_some_and(|n| n == name)
    })
}

/// Walks the tags of `text[from..to]`: an open tag is pushed; a close pops the most
/// recent open tag of its name, and whatever opened after it. A close with no open
/// tag of its name is stray and does nothing. A self-closing tag is not opened.
fn track(g: &Grammar, text: &str, from: usize, to: usize, open: &mut Vec<OpenTag>) {
    for c in tag_re().captures_iter(&text[from..to]) {
        let whole = c.get(0).expect("match");
        let name = c.get(2).map_or("", |m| m.as_str());
        if !is_marker(g, name) {
            continue;
        }
        if !c.get(1).map_or("", |g| g.as_str()).is_empty() {
            if let Some(i) = open.iter().rposition(|t| t.name == name) {
                open.truncate(i);
            }
        } else if c.get(4).map_or("", |g| g.as_str()).is_empty() {
            open.push(OpenTag {
                start: from + whole.start(),
                end: from + whole.end(),
                name: name.to_string(),
            });
        }
    }
}

/// One place our form was written, with the tag it was written inside, if any.
#[derive(Debug, Clone, PartialEq)]
pub struct Scanned {
    /// The call, or the fault, and where.
    pub found: Found,
    /// The OUTERMOST tag still open when it starts (`<tool_call>` in `<tool_call>{…}`).
    /// `None` for a call at the top level.
    pub wrapper: Option<OpenTag>,
}

impl Scanned {
    /// Whether it is a whole call at the top level: the router dispatches it.
    #[must_use]
    pub fn dispatchable(&self) -> bool {
        self.wrapper.is_none() && matches!(self.found.body, Body::Call(_))
    }
}

/// Every call-shaped stretch of `text` in document order ([`dialect::scan`]), each with the
/// tag it sits inside.
///
/// A call inside a wrapper is NOT dispatched. A wrapper is a marker of the active form the model put around
/// the call (`<tool_call>`, `<function_calls>`); any other tag is prose; the call is refused and
/// reported by [`crate::call_check`] until it is written at the top level. A tag closed
/// before the call (`<b>x</b> {"name":…}`) wraps nothing.
pub fn scan(g: &Grammar, text: &str) -> Vec<Scanned> {
    let found = dialect::scan(g, text);
    let masked = code_masked(g, &blank_found(text, &found));
    let mut out = Vec::new();
    let mut open: Vec<OpenTag> = Vec::new();
    let mut at = 0usize;
    for f in found {
        track(g, &masked, at, f.start, &mut open);
        at = f.end;
        // a native call marker still open before it wraps it too (`<|tool_call>`,
        // `<|content_invoke_tool_json|>`, `<｜tool▁calls▁begin｜>`: no tag by the tag rule)
        let wrapper = open
            .first()
            .cloned()
            .or_else(|| native_open(g, &masked[..f.start]));
        out.push(Scanned { found: f, wrapper });
    }
    out
}

/// The first native call block of `text` outside code, thinking and our own calls (a
/// call's argument may hold the markup as its text) (#971): its opener and its byte span,
/// to its closer or, unclosed, to the end of the text. One test for both sides of the
/// one-form rule: an answer of our form holding one is re-asked
/// ([`crate::model_format::read`]), and a context of our form holding one is refused
/// ([`crate::model_format::pass::mixed_forms`]).
pub(crate) fn native_block<'g>(g: &'g Grammar, text: &str) -> Option<(&'g str, usize, usize)> {
    let masked = code_masked(g, &blank_found(text, &dialect::scan(g, text)));
    let (opener, closer, start) = dialect::native_blocks(g)
        .into_iter()
        .filter_map(|(o, c)| masked.find(o).map(|at| (o, c, at)))
        .min_by_key(|(_, _, at)| *at)?;
    let body = start + opener.len();
    let end = masked[body..]
        .find(closer)
        .map_or(text.len(), |r| body + r + closer.len());
    Some((opener, start, end))
}

/// The OUTERMOST wrapper marker still open at the end of `before` (its calls already
/// blanked): a tag of the form's markers, or a native call marker.
pub(crate) fn open_wrapper(g: &Grammar, before: &str) -> Option<OpenTag> {
    let masked = code_masked(g, before);
    let mut open = Vec::new();
    track(g, &masked, 0, masked.len(), &mut open);
    open.into_iter().next().or_else(|| native_open(g, &masked))
}

/// The earliest native call marker opened in `before` and not closed after it.
fn native_open(g: &Grammar, before: &str) -> Option<OpenTag> {
    dialect::native_blocks(g)
        .into_iter()
        .filter_map(|(o, c)| {
            let at = before.rfind(o)?;
            before[at + o.len()..].find(c).is_none().then(|| OpenTag {
                start: at,
                end: at + o.len(),
                name: o.to_string(),
            })
        })
        .min_by_key(|t| t.start)
}

/// `text` with every call blanked, its newlines kept. Code is masked over the prose
/// only: a backtick inside a call's argument must not open a code span that runs on past
/// the call and hides a wrapper after it.
pub fn blank_found(text: &str, found: &[Found]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0usize;
    for f in found {
        out.push_str(&text[at..f.start]);
        out.push_str(&blank(&text[f.start..f.end]));
        at = f.end;
    }
    out.push_str(&text[at..]);
    out
}

/// The tags still open at the end of `text`, outermost first, code excluded (see
/// [`code_masked`]). Meant for a text with no call in it.
pub fn open_tags(g: &Grammar, text: &str) -> Vec<OpenTag> {
    let masked = code_masked(g, text);
    let mut open = Vec::new();
    track(g, &masked, 0, masked.len(), &mut open);
    open
}
