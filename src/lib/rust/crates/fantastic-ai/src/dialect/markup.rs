//! The tags of an answer's prose: which tag a call was written inside (a WRAPPER such as
//! `<tool_call>`, which the router refuses, #188), and the tags still open at its end.
//! Code spans and fences are code, not markup.
//!
//! Positions are BYTE offsets; every mask keeps each byte where it was.

use regex::Regex;
use std::sync::OnceLock;

use super::native::{native_blocks, wrapper_openers};
use super::{next_call, Body, Found};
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
    wrapper_openers(g).into_iter().any(|o| {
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

/// Every call-shaped stretch of `text` in document order ([`super::scan`]), each with the
/// tag it sits inside.
///
/// A call inside a wrapper is NOT dispatched. A wrapper is a marker of the active form the model put around
/// the call (`<tool_call>`, `<function_calls>`); any other tag is prose; the call is refused and
/// reported by [`crate::call_check`] until it is written at the top level. A tag closed
/// before the call (`<b>x</b> {"name":…}`) wraps nothing.
pub fn scan(g: &Grammar, text: &str) -> Vec<Scanned> {
    let found = super::scan(g, text);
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

/// The earliest native call marker opened in `before` and not closed after it.
fn native_open(g: &Grammar, before: &str) -> Option<OpenTag> {
    native_blocks(g)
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

/// Where the code fence that opens at `at` ends: a line of three or more backticks or
/// tildes (white space before them only) to past the line that closes it, or the end of the
/// text. `None` when none opens there.
pub(super) fn fence_end(text: &str, at: usize) -> Option<usize> {
    let line = text[..at].rfind('\n').map_or(0, |i| i + 1);
    if !text[line..at].chars().all(|c| c == ' ') {
        return None;
    }
    let mark = text[at..].chars().next()?;
    let run = text[at..].chars().take_while(|c| *c == mark).count();
    if run < 3 {
        return None;
    }
    let mut end = at + text[at..].find('\n').map_or(text.len() - at, |i| i + 1);
    for line in text[end..].split_inclusive('\n') {
        end += line.len();
        let t = line.trim_start_matches(' ');
        let n = t.chars().take_while(|c| *c == mark).count();
        if n >= run && t[n..].trim().is_empty() {
            return Some(end);
        }
    }
    Some(text.len())
}

/// Where the code span whose backticks start at `at` ends: past the next run of as many, no
/// blank line between. A call block in `marks` (where it opens, its opener, its closer) is
/// stepped over whole, as a backtick in a call's value closes nothing; an opener written
/// again before its closer, or never closed, is a mention.
pub(super) fn span_end<'m>(
    text: &str,
    at: usize,
    marks: impl Iterator<Item = (usize, &'m str, &'m str)>,
) -> Option<usize> {
    let run = backticks_at(text, at);
    let mut marks = marks.peekable();
    let mut i = at + run;
    loop {
        let p = i + text[i..].find('`')?;
        while marks.next_if(|(m, _, _)| *m < i).is_some() {}
        if let Some((m, open, close)) = marks.next_if(|(m, _, _)| *m < p) {
            let body = m + open.len();
            let block = text[body..].find(close).map(|c| body + c);
            if let Some(c) = block.filter(|c| !text[body..*c].contains(open)) {
                let end = c + close.len();
                if text[i..end].contains("\n\n") {
                    return None;
                }
                i = end;
            }
            continue;
        }
        if text[i..p].contains("\n\n") {
            return None;
        }
        let n = backticks_at(text, p);
        i = p + n;
        if n == run {
            return Some(i);
        }
    }
}

/// Where the call whose `{` is at `at` ends for a reader looking for think markers: past
/// its JSON, or past the brace when it is no JSON; `None` when the text ends inside it.
fn call_json_end(text: &str, at: usize) -> Option<usize> {
    let mut de = serde_json::Deserializer::from_str(&text[at..]).into_iter::<serde_json::Value>();
    match de.next() {
        Some(Ok(_)) => Some(at + de.byte_offset()),
        Some(Err(e)) if e.is_eof() => None,
        _ => Some(at + 1),
    }
}

/// `text` with every call from `from` on blanked, as a mark in a call's value is no mark of
/// the prose. An opener written again before its closer, or never closed, is a mention.
fn calls_blanked(g: &Grammar, text: &str, from: usize) -> String {
    let mut out = String::with_capacity(text.len());
    let (mut at, mut i) = (0usize, from);
    loop {
        let native = native_blocks(g)
            .into_iter()
            .filter_map(|(o, c)| text[i..].find(o).map(|r| (i + r, Some((o, c)))));
        let ours = next_call(g, text, i).map(|k| (k, None));
        let Some((k, marks)) = native.chain(ours).min_by_key(|(k, _)| *k) else {
            break;
        };
        let end = match marks {
            Some((open, close)) => {
                let body = k + open.len();
                text[body..]
                    .find(close)
                    .map(|c| body + c)
                    .filter(|c| !text[body..*c].contains(open))
                    .map(|c| c + close.len())
            }
            None => call_json_end(text, k),
        };
        i = end.unwrap_or(k + marks.map_or(1, |(open, _)| open.len()));
        if end.is_some() {
            out.push_str(&text[at..k]);
            out.push_str(&blank(&text[k..i]));
            at = i;
        }
    }
    out.push_str(&text[at..]);
    out
}

/// Where the fence that opens at `at` ends, when a line of its mark closes it.
fn closed_fence(text: &str, at: usize) -> Option<usize> {
    let end = fence_end(text, at)?;
    let mark = text[at..].chars().next()?;
    let run = text[at..].chars().take_while(|c| *c == mark).count();
    let (_, last) = text[at..end].trim_end().rsplit_once('\n')?;
    let last = last.trim_start_matches(' ');
    (last.len() >= run && last.chars().all(|c| c == mark)).then_some(end)
}

/// Whether every fence that opens in `text` from `from`, the start of a line, closes.
fn fences_pair(text: &str, from: usize) -> bool {
    let mut i = from;
    while i < text.len() {
        let mark = i + text[i..].len() - text[i..].trim_start_matches(' ').len();
        let opens = text[mark..].starts_with(['`', '~']) && fence_end(text, mark).is_some();
        i = match closed_fence(text, mark).filter(|_| opens) {
            Some(end) => end,
            None if opens => return false,
            None => text[i..].find('\n').map_or(text.len(), |n| i + n + 1),
        };
    }
    true
}

/// Where the code that shows the think closer at `at` ends: a fence, or a span on one line,
/// opened at or after `from`. `None` when it stands in none. A thought cut early may leave a
/// fence or a backtick open, which then meets the answer's own: a mark is left over after
/// it, or a fence opens inside it, and the closer is a real one.
fn code_over(g: &Grammar, text: &str, from: usize, at: usize) -> Option<usize> {
    text[from..at].find(['`', '~'])?;
    let text = &calls_blanked(g, text, at);
    let mut i = from;
    while let Some(open) = text[i..at].find(['`', '~']).map(|o| i + o) {
        let mark = text[open..].chars().next()?;
        let run = text[open..].chars().take_while(|c| *c == mark).count();
        let body = open + run;
        if let Some(end) = closed_fence(text, open) {
            if end > at {
                let opens = |line: &str| {
                    let t = line.trim_start_matches(' ');
                    let n = t.chars().take_while(|c| *c == mark).count();
                    n >= run && !t[n..].trim().is_empty()
                };
                let whole = !text[at..end].lines().skip(1).any(opens) && fences_pair(text, end);
                return whole.then_some(end);
            }
            i = end;
            continue;
        }
        let span =
            closer(text, body, run).filter(|end| mark == '`' && !text[body..*end].contains('\n'));
        if let Some(end) = span.filter(|end| *end > at) {
            let mut left = text[end..].lines().next().unwrap_or("");
            let mut pairs = true;
            while let Some(tick) = left.find('`') {
                let n = backticks_at(left, tick);
                pairs ^= n == run;
                left = &left[tick + n..];
            }
            return pairs.then_some(end);
        }
        i = span.unwrap_or(body);
    }
    None
}

/// Where the answer may start: just past the LAST stray `</think>` — a closer no
/// `<think>` opened, which ends a deliberation the provider did not mark as one (a
/// reasoning channel split early sends the rest of the thought, and its closer, as
/// content) — or 0 when there is none. One shown in code ([`code_over`]) is a mention.
pub(crate) fn stray_end(g: &Grammar, text: &str) -> usize {
    let (think_open, think_close) = (g.think_open(), g.think_close());
    let (mut i, mut start) = (0usize, 0usize);
    loop {
        let open = text[i..].find(think_open).map(|r| i + r);
        let close = text[i..].find(think_close).map(|r| i + r);
        // a call's JSON may hold a `</think>` (a file's text): it is not a closer
        let marker = open.into_iter().chain(close).min();
        // a native call block (a dialect's own markup) is skipped whole the same way
        let native = native_blocks(g)
            .into_iter()
            .filter_map(|(o, c)| text[i..].find(o).map(|r| (i + r, o.len(), c)))
            .filter(|(k, _, _)| marker.is_none_or(|m| *k < m))
            .min_by_key(|(k, _, _)| *k);
        let ours = next_call(g, text, i).filter(|k| marker.is_none_or(|m| *k < m));
        if let Some((k, olen, closer)) = native.filter(|(k, _, _)| ours.is_none_or(|o| *k < o)) {
            match text[k + olen..].find(closer) {
                Some(r) => {
                    i = k + olen + r + closer.len();
                    continue;
                }
                None => return start,
            }
        }
        if let Some(k) = ours {
            match call_json_end(text, k) {
                Some(e) => {
                    i = e;
                    continue;
                }
                None => return start,
            }
        }
        match (open, close) {
            (Some(o), Some(c)) if o < c => {
                // a span: on past its own closer
                let a = o + think_open.len();
                match text[a..].find(think_close) {
                    Some(r) => i = a + r + think_close.len(),
                    None => return start,
                }
            }
            (_, Some(c)) => match code_over(g, text, i, c) {
                Some(end) => i = end,
                None => {
                    i = c + think_close.len();
                    start = i;
                }
            },
            _ => return start,
        }
    }
}
