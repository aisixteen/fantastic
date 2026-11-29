//! THE CALL GRAMMAR, as the kernel reads a model's text: envelopes, the tags that
//! can wrap one, and the code that is not markup. A port of `ai_core/grammar.py`
//! (the harness never links the product, so it carries its own reader).
//!
//! Offsets are BYTE offsets throughout; a blanked span keeps its bytes' length, so a
//! position in the masked text is a position in the answer.

use regex::Regex;
use std::sync::OnceLock;

/// `<call`, built apart so this file never types the opener literally.
pub const OPEN: &str = concat!("<", "call");
/// The call closer.
pub const CLOSE: &str = concat!("</", "call", ">");
/// A verbatim document opener.
pub const BYTES_OPEN: &str = concat!("<", "bytes", ">");
/// A verbatim document closer.
pub const BYTES_CLOSE: &str = concat!("</", "bytes", ">");
/// A thought opener.
pub const THINK_OPEN: &str = concat!("<", "think", ">");
/// A thought closer.
pub const THINK_CLOSE: &str = concat!("</", "think", ">");

fn tag_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(
            r#"<(/?)([A-Za-z_][\w.\-]*)((?:\s+[\w:.\-]+\s*=\s*(?:"[^"<>\n]*"|'[^'<>\n]*'|[^\s"'<>=`]+))*\s*)(/?)>"#,
        )
        .expect("the tag regex")
    })
}

/// Does `rest` (the text right after the opener) open a call: whitespace, then
/// `name`. `None` while it is too short to tell (a stream still arriving).
#[must_use]
pub fn opens_call(rest: &str) -> Option<bool> {
    let first = rest.chars().next()?;
    if !first.is_whitespace() {
        return Some(false);
    }
    let head = rest.trim_start();
    if head.starts_with("name") {
        return Some(true);
    }
    if head.is_empty() || "name".starts_with(head) {
        return None;
    }
    Some(false)
}

/// The index of the closer of a call whose body starts at `start`: it skips a
/// closer inside a `<bytes>` value and pairs a nested `<call name…>` with its own
/// closer. `None` when the envelope is unterminated.
#[must_use]
pub fn find_close(text: &str, start: usize) -> Option<usize> {
    let mut i = start;
    let mut depth = 1usize;
    loop {
        let found = [(0u8, CLOSE), (1, BYTES_OPEN), (2, OPEN)]
            .iter()
            .filter_map(|(k, pat)| text[i..].find(pat).map(|p| (i + p, *k)))
            .min();
        let (pos, kind) = found?;
        match kind {
            0 => {
                depth -= 1;
                if depth == 0 {
                    return Some(pos);
                }
                i = pos + CLOSE.len();
            }
            1 => {
                let e = text[pos + BYTES_OPEN.len()..].find(BYTES_CLOSE)?;
                i = pos + BYTES_OPEN.len() + e + BYTES_CLOSE.len();
            }
            _ => {
                let after = pos + OPEN.len();
                if opens_call(&text[after..]) == Some(true) {
                    depth += 1;
                }
                i = after;
            }
        }
    }
}

/// `(start, body_start, end)` of every envelope in document order. The opener must
/// be followed by whitespace and a `name=`, so a mention in prose is stepped over.
/// `end` is `None` when the envelope is unterminated (the last thing in the text).
#[must_use]
pub fn envelopes(text: &str) -> Vec<(usize, usize, Option<usize>)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < text.len() {
        let Some(p) = text[i..].find(OPEN) else { return out };
        let pos = i + p;
        let after = pos + OPEN.len();
        let rest = &text[after..];
        let s = rest.trim_start();
        let spaced = rest.chars().next().is_some_and(char::is_whitespace);
        if !(spaced && s.starts_with("name") && s[4..].trim_start_matches(' ').starts_with('=')) {
            i = after;
            continue;
        }
        let end = find_close(text, after);
        out.push((pos, after, end));
        match end {
            None => return out,
            Some(e) => i = e + CLOSE.len(),
        }
    }
    out
}

/// A tag the model opened and has not closed yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenTag {
    /// Where the tag starts.
    pub start: usize,
    /// Where it ends.
    pub end: usize,
    /// Its name.
    pub name: String,
}

/// One envelope, with the tag it was written inside (the OUTERMOST still open).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Envelope {
    /// Where the opener starts.
    pub start: usize,
    /// Where the body starts.
    pub body: usize,
    /// Where the closer starts; `None` when unterminated.
    pub end: Option<usize>,
    /// The wrapper tag, when the call is not at the top level.
    pub wrapper: Option<OpenTag>,
}

/// Blank a string, keeping its newlines and its byte length.
fn blank(s: &str) -> String {
    s.chars().map(|c| if c == '\n' { "\n".to_string() } else { " ".repeat(c.len_utf8()) }).collect()
}

/// Blank the inside of every think region and keep its tags. An unclosed region
/// runs to the end of the text.
#[must_use]
pub fn blank_thinking(text: &str) -> String {
    let mut out = String::new();
    let mut at = 0;
    while let Some(off) = text[at..].find(THINK_OPEN) {
        let body = at + off + THINK_OPEN.len();
        out.push_str(&text[at..body]);
        let stop = text[body..].find(THINK_CLOSE).map_or(text.len(), |p| body + p);
        out.push_str(&blank(&text[body..stop]));
        at = stop;
        if at == text.len() {
            return out;
        }
        out.push_str(THINK_CLOSE);
        at += THINK_CLOSE.len();
    }
    out.push_str(&text[at..]);
    out
}

/// Split on newlines, each piece keeping its own; the last piece has none.
fn lines_with_ends(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

/// Blank every fenced block: a line of three or more backticks or tildes opens it, a
/// line of the same mark, at least as long, closes it. Unclosed, it runs to the end.
#[must_use]
pub fn blank_fences(text: &str) -> String {
    let mut out = String::new();
    let mut fence: Option<(char, usize)> = None;
    for line in lines_with_ends(text) {
        let t = line.trim_start_matches(' ');
        let mark = t.chars().next().filter(|c| *c == '`' || *c == '~');
        let run = mark.map_or(0, |m| t.chars().take_while(|c| *c == m).count());
        match fence {
            None => {
                if run >= 3 {
                    fence = mark.map(|m| (m, run));
                    out.push_str(&blank(line));
                } else {
                    out.push_str(line);
                }
            }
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

fn backticks_at(text: &str, at: usize) -> usize {
    text[at..].bytes().take_while(|b| *b == b'`').count()
}

/// The index just past the closing run of `length` backticks, searching from `from`;
/// `None` when a blank line comes first or the text ends.
fn closer(text: &str, from: usize, length: usize) -> Option<usize> {
    let mut i = from;
    loop {
        let p = i + text[i..].find('`')?;
        if text[i..p].contains("\n\n") {
            return None;
        }
        let run = backticks_at(text, p);
        if run == length {
            return Some(p + run);
        }
        i = p + run;
    }
}

/// Blank every code span: a run of backticks through the next run of the SAME
/// length, with no blank line between.
#[must_use]
pub fn blank_spans(text: &str) -> String {
    let mut out = String::new();
    let mut last = 0;
    let mut i = 0;
    while let Some(off) = text[i..].find('`') {
        let start = i + off;
        let run = backticks_at(text, start);
        match closer(text, start + run, run) {
            None => i = start + run,
            Some(end) => {
                out.push_str(&text[last..start]);
                out.push_str(&blank(&text[start..end]));
                last = end;
                i = end;
            }
        }
    }
    out.push_str(&text[last..]);
    out
}

/// The text with every code fence and code span blanked, for the tag walk only.
#[must_use]
pub fn code_masked(text: &str) -> String {
    blank_spans(&blank_fences(&blank_thinking(text)))
}

/// Walk the tags of `text[start..end]`: an open tag is pushed, a close pops the most
/// recent open tag of its name and whatever opened after it, a stray close does
/// nothing, a self-closing tag is not opened.
pub fn track(text: &str, start: usize, end: usize, open_tags: &mut Vec<OpenTag>) {
    for m in tag_re().captures_iter(&text[start..end]) {
        let whole = m.get(0).expect("the whole match");
        let name = m.get(2).map_or("", |g| g.as_str());
        if m.get(1).is_some_and(|g| !g.as_str().is_empty()) {
            if let Some(i) = open_tags.iter().rposition(|t| t.name == name) {
                open_tags.truncate(i);
            }
        } else if m.get(4).is_none_or(|g| g.as_str().is_empty()) {
            open_tags.push(OpenTag { start: start + whole.start(), end: start + whole.end(), name: name.to_string() });
        }
    }
}

fn blank_envelopes(text: &str, spans: &[(usize, usize, Option<usize>)]) -> String {
    let mut out = String::new();
    let mut at = 0;
    for (start, _, end) in spans {
        let stop = end.map_or(text.len(), |e| e + CLOSE.len());
        out.push_str(&text[at..*start]);
        out.push_str(&blank(&text[*start..stop]));
        at = stop;
    }
    out.push_str(&text[at..]);
    out
}

/// Every envelope in document order, each with the tag it sits inside. A tag closed
/// before the call wraps nothing.
#[must_use]
pub fn envelopes_in(text: &str) -> Vec<Envelope> {
    let spans = envelopes(text);
    let masked = code_masked(&blank_envelopes(text, &spans));
    let mut out = Vec::new();
    let mut open_tags: Vec<OpenTag> = Vec::new();
    let mut at = 0;
    for (start, body, end) in spans {
        track(&masked, at, start, &mut open_tags);
        out.push(Envelope { start, body, end, wrapper: open_tags.first().cloned() });
        at = end.map_or(text.len(), |e| e + CLOSE.len());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(body: &str) -> String {
        format!("{OPEN} name=\"send\">{body}{CLOSE}")
    }

    #[test]
    fn an_opener_is_a_call_only_with_a_name() {
        assert_eq!(opens_call(" name=\"x\">"), Some(true));
        assert_eq!(opens_call("er>"), Some(false));
        assert_eq!(opens_call(" na"), None);
        assert_eq!(opens_call(" soon"), Some(false));
        assert_eq!(opens_call(""), None);
    }

    #[test]
    fn a_closer_inside_bytes_does_not_close() {
        let t = format!("{OPEN} name=\"send\"><payload>{BYTES_OPEN}a {CLOSE} b{BYTES_CLOSE}</payload>{CLOSE} tail");
        let e = envelopes(&t);
        assert_eq!(e.len(), 1);
        assert_eq!(&t[e[0].2.unwrap()..], format!("{CLOSE} tail"));
        let open = format!("{OPEN} name=\"send\"><x>1</x>");
        assert_eq!(envelopes(&open), vec![(0, OPEN.len(), None)]);
    }

    #[test]
    fn prose_mentions_are_stepped_over() {
        let t = format!("a {OPEN} soon, then {}", call("<x>1</x>"));
        assert_eq!(envelopes(&t).len(), 1);
    }

    #[test]
    fn a_call_inside_a_wrapper_tag_knows_it() {
        let t = format!("<tool_call>{}</tool_call>", call("<x>1</x>"));
        let e = envelopes_in(&t);
        assert_eq!(e[0].wrapper.as_ref().map(|w| w.name.as_str()), Some("tool_call"));
        let top = envelopes_in(&call("<x>1</x>"));
        assert!(top[0].wrapper.is_none());
        // a tag closed before the call wraps nothing
        let t = format!("<b>x</b> {}", call("<x>1</x>"));
        assert!(envelopes_in(&t)[0].wrapper.is_none());
    }

    #[test]
    fn code_is_not_markup() {
        let t = format!("`<tool_call>` then {}", call("<x>1</x>"));
        assert!(envelopes_in(&t)[0].wrapper.is_none());
        let fenced = format!("```\n<tool_call>\n```\n{}", call("<x>1</x>"));
        assert!(envelopes_in(&fenced)[0].wrapper.is_none());
        let thought = format!("{THINK_OPEN}`<a>{THINK_CLOSE} {}", call("<x>1</x>"));
        assert!(envelopes_in(&thought)[0].wrapper.is_none());
        assert_eq!(blank("é\n"), "  \n");
    }
}
