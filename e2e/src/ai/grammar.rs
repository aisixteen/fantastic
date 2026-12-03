//! THE CALL FORM, as the kernel reads a model's text: `{json}`, pure JSON
//! (`{"name": …, "arguments": {"routing": …, "payload": …}}`), and the thinking that is
//! not an answer. A reader of its own: the harness never links the product (a copy of
//! the dialect layer's default form, `fantastic-ai-core/src/dialect`).
//!
//! Offsets are BYTE offsets throughout; a blanked span keeps its bytes' length, so a
//! position in the masked text is a position in the answer.

use serde_json::{json, Value};

/// A thought opener.
pub const THINK_OPEN: &str = concat!("<", "think", ">");
/// A thought closer.
pub const THINK_CLOSE: &str = concat!("</", "think", ">");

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

/// Blank every fenced block (a line of three or more backticks or tildes opens it, the
/// same mark at least as long closes it; unclosed, it runs to the end) and every
/// backtick span (closed by a run of the same length before a blank line).
fn blank_code(text: &str) -> String {
    let mut fenced = String::with_capacity(text.len());
    let mut fence: Option<(char, usize)> = None;
    for line in text.split_inclusive('\n') {
        let t = line.trim_start_matches(' ');
        let mark = t.chars().next().filter(|c| *c == '`' || *c == '~');
        let run = mark.map_or(0, |m| t.chars().take_while(|c| *c == m).count());
        match fence {
            None if run >= 3 => {
                fence = mark.map(|m| (m, run));
                fenced.push_str(&blank(line));
            }
            None => fenced.push_str(line),
            Some((m, n)) => {
                fenced.push_str(&blank(line));
                if mark == Some(m) && run >= n && t[run..].trim().is_empty() {
                    fence = None;
                }
            }
        }
    }
    let t = fenced;
    let ticks = |at: usize| t[at..].bytes().take_while(|b| *b == b'`').count();
    let (mut out, mut last, mut i) = (String::with_capacity(t.len()), 0usize, 0usize);
    while let Some(off) = t[i..].find('`') {
        let start = i + off;
        let run = ticks(start);
        let mut j = start + run;
        let mut close = None;
        while let Some(o) = t[j..].find('`') {
            let p = j + o;
            if t[j..p].contains("\n\n") {
                break;
            }
            let r = ticks(p);
            if r == run {
                close = Some(p + r);
                break;
            }
            j = p + r;
        }
        match close {
            Some(end) => {
                out.push_str(&t[last..start]);
                out.push_str(&blank(&t[start..end]));
                last = end;
                i = end;
            }
            None => i = start + run,
        }
    }
    out.push_str(&t[last..]);
    out
}

/// The tools a call may name.
pub const TOOLS: [&str; 6] = ["send", "done", "inquiry_answer", "keep", "line_summary", "stop"];

/// One place where a call is written.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    /// Where its `{` is.
    pub start: usize,
    /// Just past its closing `}` (or the end of the text when the call is cut off).
    pub end: usize,
    /// `false` when the text ended inside the call's JSON.
    pub closed: bool,
    /// The call's JSON, or the fault.
    pub json: Result<Value, String>,
}

fn anchor() -> &'static regex::Regex {
    static R: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    R.get_or_init(|| regex::Regex::new(r#"\{\s*"(?:name|arguments)"\s*:"#).expect("anchor"))
}

fn ours(json: &str) -> bool {
    static R: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let r = R.get_or_init(|| regex::Regex::new(r#"^\{\s*"name"\s*:\s*"([^"\\]*)""#).expect("name"));
    match r.captures(json).and_then(|c| c.get(1)) {
        Some(n) => TOOLS.contains(&n.as_str()),
        None => json.trim_start_matches('{').trim_start().starts_with("\"arguments\""),
    }
}

/// Every call in `text`, in order: a JSON object naming one of our tools, ending at its
/// closing brace. One written inside code (a fence, a backtick span) or inside thinking
/// is a mention, not a call.
#[must_use]
pub fn scan(text: &str) -> Vec<Found> {
    let mut raw = Vec::new();
    let mut i = 0;
    while let Some(m) = anchor().find(&text[i..]) {
        let start = i + m.start();
        let json = &text[start..];
        let mut de = serde_json::Deserializer::from_str(json).into_iter::<Value>();
        match de.next() {
            Some(Ok(v)) => {
                let end = start + de.byte_offset();
                match v.get("name").and_then(Value::as_str) {
                    Some(n) if v.get("arguments").is_some() || TOOLS.contains(&n) => raw.push(Found { start, end, closed: true, json: Ok(v) }),
                    None if v.get("arguments").is_some() => {
                        raw.push(Found { start, end, closed: true, json: Err("a call names no tool".into()) });
                    }
                    _ => {}
                }
                i = end;
            }
            Some(Err(e)) if e.is_eof() && ours(json) => {
                raw.push(Found { start, end: text.len(), closed: false, json: Err("cut".into()) });
                break;
            }
            Some(Err(e)) if ours(json) => {
                let end = text[start..].find('\n').map_or(text.len(), |p| start + p);
                raw.push(Found { start, end, closed: true, json: Err(format!("a call is not JSON: {e}")) });
                i = end.max(start + 1);
            }
            _ => i = start + 1,
        }
    }
    let mut fill = String::with_capacity(text.len());
    let mut at = 0;
    for f in &raw {
        fill.push_str(&text[at..f.start]);
        fill.extend(text[f.start..f.end].chars().flat_map(|c| if c == '\n' { vec!['\n'] } else { vec!['x'; c.len_utf8()] }));
        at = f.end;
    }
    fill.push_str(&text[at..]);
    let masked = blank_code(&blank_thinking(&fill));
    raw.into_iter().filter(|f| masked.as_bytes().get(f.start) == Some(&b'x')).collect()
}

/// One call as our form writes it: its JSON object.
#[must_use]
pub fn render(name: &str, arguments: &Value) -> String {
    json!({"name": name, "arguments": arguments}).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_ends_at_its_json_and_a_brace_inside_a_string_does_not_end_it() {
        let t = format!("{} tail", render("send", &json!({"payload": {"bytes": "a } b {\"name\":\"done\"}"}})));
        let f = scan(&t);
        assert_eq!(f.len(), 1);
        assert!(f[0].closed);
        assert_eq!(&t[f[0].end..], " tail");
    }

    #[test]
    fn code_thinking_cut_calls_and_other_objects() {
        let done = render("done", &json!({}));
        assert!(scan(&format!("```\n{done}\n```")).is_empty(), "a call in a fence is a mention");
        assert!(scan(&format!("use `{done}` to end")).is_empty(), "a call in backticks is a mention");
        assert!(scan(&format!("<think>{done}</think>")).is_empty(), "a call in thinking is thinking");
        assert!(scan(r#"{"name":"Bob","age":3}"#).is_empty(), "an object naming no tool is prose");
        assert_eq!(scan(&format!("ok {done}")).len(), 1);
        let cut = r#"{"name":"send","arguments":{"routing""#;
        assert!(!scan(cut)[0].closed);
    }
}
