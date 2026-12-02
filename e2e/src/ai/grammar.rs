//! THE CALL FORM, as the kernel reads a model's text: `<call>{json}</call>`, pure JSON
//! (`{"name": …, "arguments": {"routing": …, "payload": …}}`), and the thinking that is
//! not an answer. A reader of its own: the harness never links the product (a copy of
//! the dialect layer's default form, `fantastic-ai-core/src/dialect`).
//!
//! Offsets are BYTE offsets throughout; a blanked span keeps its bytes' length, so a
//! position in the masked text is a position in the answer.

use serde_json::{json, Value};

/// Our call opener.
pub const OPEN: &str = concat!("<", "call", ">");
/// The call closer.
pub const CLOSE: &str = concat!("</", "call", ">");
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

/// One place where the call form is written.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    /// Where the opener starts.
    pub start: usize,
    /// Just past the closer (or the end of the text when the call is cut off).
    pub end: usize,
    /// `false` when the text ended before the call's JSON or closer did.
    pub closed: bool,
    /// The call's JSON, or the fault.
    pub json: Result<Value, String>,
}

/// Every place our form is written in `text`, in order. The call ends at its JSON (a
/// file's text inside it may hold the closer). An opener not followed by `{` is a
/// mention in prose; an opener inside a think is thinking.
#[must_use]
pub fn scan(text: &str) -> Vec<Found> {
    let masked = blank_thinking(text);
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(p) = masked[i..].find(OPEN) {
        let start = i + p;
        let body_at = start + OPEN.len();
        let body = &text[body_at..];
        let lead = body.len() - body.trim_start().len();
        let json = &body[lead..];
        if json.is_empty() {
            out.push(Found { start, end: text.len(), closed: false, json: Err("cut".into()) });
            break;
        }
        if !json.starts_with('{') {
            i = body_at;
            continue;
        }
        let mut de = serde_json::Deserializer::from_str(json).into_iter::<Value>();
        match de.next() {
            Some(Ok(v)) => {
                let after = body_at + lead + de.byte_offset();
                let tail = &text[after..];
                let ws = tail.len() - tail.trim_start().len();
                if tail[ws..].starts_with(CLOSE) {
                    let end = after + ws + CLOSE.len();
                    out.push(Found { start, end, closed: true, json: Ok(v) });
                    i = end;
                } else if tail[ws..].is_empty() {
                    out.push(Found { start, end: text.len(), closed: false, json: Ok(v) });
                    break;
                } else {
                    let why = "a <call> is not closed after its JSON".to_string();
                    out.push(Found { start, end: after, closed: true, json: Err(why) });
                    i = after;
                }
            }
            Some(Err(e)) if e.is_eof() => {
                out.push(Found { start, end: text.len(), closed: false, json: Err("cut".into()) });
                break;
            }
            Some(Err(e)) => {
                let end = text[body_at..].find(CLOSE).map_or(text.len(), |p| body_at + p + CLOSE.len());
                out.push(Found { start, end, closed: true, json: Err(format!("a call is not JSON: {e}")) });
                i = end;
            }
            None => break,
        }
    }
    out
}

/// One call as our form writes it.
#[must_use]
pub fn render(name: &str, arguments: &Value) -> String {
    format!("{OPEN}{}{CLOSE}", json!({"name": name, "arguments": arguments}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_ends_at_its_json_and_a_closer_inside_a_string_does_not_close() {
        let t = format!("{OPEN}{{\"name\":\"x\",\"arguments\":{{\"bytes\":\"a {CLOSE} b\"}}}}{CLOSE} tail");
        let f = scan(&t);
        assert_eq!(f.len(), 1);
        assert!(f[0].closed);
        assert_eq!(&t[f[0].end..], " tail");
    }

    #[test]
    fn prose_mentions_cut_calls_and_thinking_are_not_calls() {
        let t = format!("a {OPEN} soon, then {}", render("done", &json!({})));
        assert_eq!(scan(&t).len(), 1);
        let cut = format!("{OPEN}{{\"name\":\"send\",\"arguments\":{{\"routing\"");
        assert!(!scan(&cut)[0].closed);
        let think = format!("{THINK_OPEN}{} {THINK_CLOSE}then", render("done", &json!({})));
        assert!(scan(&think).is_empty());
    }

    #[test]
    fn a_call_not_json_is_a_fault_named() {
        let t = format!("{OPEN}{{oops}}{CLOSE}");
        let f = scan(&t);
        assert!(f[0].closed && f[0].json.as_ref().unwrap_err().contains("not JSON"));
    }
}
