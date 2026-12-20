//! THE CALL FORM, as the kernel reads a model's text: `{json}`, pure JSON
//! (`{"name": …, "arguments": {"routing": …, "payload": …}}`), and the thinking that is
//! not an answer. A reader of its own: the harness never links the product (a copy of
//! the dialect layer's default form, `fantastic-ai/src/dialect`).
//!
//! Offsets are BYTE offsets throughout; a blanked span keeps its bytes' length, so a
//! position in the masked text is a position in the answer.

use serde_json::{json, Value};

/// The product's call grammar, as shipped (`fantastic-ai/src/res/grammar.json`): the
/// harness reads its thought tags from the same resource file the product loads, and
/// still never links the product (#760).
pub(super) const SHIPPED_GRAMMAR: &str =
    include_str!("../../../src/lib/rust/crates/fantastic-ai/src/res/grammar.json");

/// The thought tags of [`SHIPPED_GRAMMAR`]: `think.open`, `think.close`.
fn think_tags() -> &'static (String, String) {
    static T: std::sync::OnceLock<(String, String)> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        let g: Value = serde_json::from_str(SHIPPED_GRAMMAR).expect("the shipped grammar is JSON");
        let tag = |k: &str| match g["think"][k].as_str() {
            Some(t) if !t.is_empty() => t.to_string(),
            _ => panic!("the shipped grammar has no think.{k}"),
        };
        (tag("open"), tag("close"))
    })
}

/// A thought opener.
#[must_use]
pub fn think_open() -> &'static str {
    &think_tags().0
}

/// A thought closer.
#[must_use]
pub fn think_close() -> &'static str {
    &think_tags().1
}

/// Blank a string, keeping its newlines and its byte length.
fn blank(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c == '\n' {
                "\n".to_string()
            } else {
                " ".repeat(c.len_utf8())
            }
        })
        .collect()
}

/// Blank the inside of every think region and keep its tags. An unclosed region
/// runs to the end of the text.
#[must_use]
pub fn blank_thinking(text: &str) -> String {
    let mut out = String::new();
    let mut at = 0;
    while let Some(off) = text[at..].find(think_open()) {
        let body = at + off + think_open().len();
        out.push_str(&text[at..body]);
        let stop = text[body..]
            .find(think_close())
            .map_or(text.len(), |p| body + p);
        out.push_str(&blank(&text[body..stop]));
        at = stop;
        if at == text.len() {
            return out;
        }
        out.push_str(think_close());
        at += think_close().len();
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
pub const TOOLS: [&str; 6] = [
    "send",
    "done",
    "inquiry_answer",
    "keep",
    "line_summary",
    "stop",
];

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

fn named() -> &'static regex::Regex {
    static R: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    R.get_or_init(|| regex::Regex::new(r#"^\{\s*"name"\s*:\s*"([^"\\]*)""#).expect("name"))
}

/// Whether a value starting at `json` that does not parse was written as one of our calls.
fn ours(json: &str) -> bool {
    match named().captures(json).and_then(|c| c.get(1)) {
        Some(n) => TOOLS.contains(&n.as_str()),
        None => json
            .strip_prefix('{')
            .is_some_and(|r| r.trim_start().starts_with("\"arguments\"")),
    }
}

/// Whether a whole top-level JSON value is a call: an object whose FIRST key is `name` or
/// `arguments`, naming one of our tools, or any name with `arguments`.
fn is_call(v: &Value) -> bool {
    let Some(obj) = v.as_object() else {
        return false;
    };
    let Some(first) = obj.keys().next() else {
        return false;
    };
    if first != "name" && first != "arguments" {
        return false;
    }
    let args = obj.contains_key("arguments");
    match obj.get("name").and_then(Value::as_str) {
        Some(n) => args || TOOLS.contains(&n),
        None => args,
    }
}

/// Where the answer may start: past the LAST stray think closer (one no opener opened). A
/// closer inside a call's JSON or a native call block (a file's text) is no closer.
fn stray_end(text: &str) -> usize {
    let (mut i, mut start) = (0usize, 0usize);
    loop {
        let open = text[i..].find(think_open()).map(|r| i + r);
        let close = text[i..].find(think_close()).map(|r| i + r);
        let marker = open.into_iter().chain(close).min();
        // a native block or a call before the next marker is skipped whole
        let native = native()
            .iter()
            .filter_map(|(o, c)| {
                text[i..]
                    .find(o.as_str())
                    .map(|r| (i + r, o.len(), c.as_str()))
            })
            .min_by_key(|(k, _, _)| *k);
        if let Some((k, olen, c)) = native.filter(|(k, _, _)| marker.is_some_and(|m| *k < m)) {
            match text[k + olen..].find(c) {
                Some(r) => {
                    i = k + olen + r + c.len();
                    continue;
                }
                None => return start,
            }
        }
        if let Some(k) = text[i..]
            .find('{')
            .map(|r| i + r)
            .filter(|k| marker.is_some_and(|m| *k < m))
        {
            let mut de = serde_json::Deserializer::from_str(&text[k..]).into_iter::<Value>();
            match de.next() {
                Some(Ok(_)) => i = k + de.byte_offset(),
                Some(Err(e)) if e.is_eof() => return start,
                _ => i = k + 1,
            }
            continue;
        }
        match (open, close) {
            (Some(o), Some(c)) if o < c => match text[o + think_open().len()..].find(think_close())
            {
                Some(r) => i = o + think_open().len() + r + think_close().len(),
                None => return start,
            },
            (_, Some(c)) => {
                start = c + think_close().len();
                i = start;
            }
            _ => return start,
        }
    }
}

/// The product's native call markers (`fantastic-ai/src/res/dialect.json`): a call
/// written after one still open is wrapped, not ours.
const DIALECT: &str =
    include_str!("../../../src/lib/rust/crates/fantastic-ai/src/res/dialect.json");

/// The native call markers of [`DIALECT`]: (opener, closer).
fn native() -> &'static Vec<(String, String)> {
    static T: std::sync::OnceLock<Vec<(String, String)>> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        let d: Value = serde_json::from_str(DIALECT).expect("the dialect table is JSON");
        d["native"]
            .as_array()
            .expect("the dialect table has native markers")
            .iter()
            .map(|p| {
                (
                    p[0].as_str().expect("opener").to_string(),
                    p[1].as_str().expect("closer").to_string(),
                )
            })
            .collect()
    })
}

/// Whether a tag or native marker opened in `before` is still open (the call after it is
/// wrapped): a `<name …>` with no `</name>` after it, or a native marker unclosed.
fn wrapped(before: &str) -> bool {
    static TAG: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    // the kernel's tag rule: a name, then nothing or `name="…"`/`name='…'`/`name=value` attributes
    let tag = TAG.get_or_init(|| {
        regex::Regex::new(r#"<(/?)([A-Za-z_][\w.\-]*)(?:(?:\s+[\w:.\-]+\s*=\s*(?:"[^"<>\n]*"|'[^'<>\n]*'|[^\s"'<>=`]+))*\s*)(/?)>"#).expect("tag")
    });
    let mut open: Vec<String> = Vec::new();
    for c in tag.captures_iter(before) {
        let name = c[2].to_string();
        if !c[1].is_empty() {
            if let Some(i) = open.iter().rposition(|t| *t == name) {
                open.truncate(i);
            }
        } else if c[3].is_empty() {
            open.push(name);
        }
    }
    !open.is_empty()
        || native().iter().any(|(o, c)| {
            before
                .rfind(o.as_str())
                .is_some_and(|at| !before[at + o.len()..].contains(c.as_str()))
        })
}

/// Every call in `text`, in order: a top-level JSON object naming one of our tools,
/// ending at its closing brace. One inside code (a fence, a backtick span), inside
/// thinking, before a stray think closer, inside a tag or a native marker, or nested in
/// another JSON value is not a call.
#[must_use]
pub fn scan(text: &str) -> Vec<Found> {
    let mut raw = Vec::new();
    let mut i = stray_end(text);
    while let Some(off) = text.get(i..).and_then(|r| r.find(['{', '['])) {
        let start = i + off;
        let json = &text[start..];
        let mut de = serde_json::Deserializer::from_str(json).into_iter::<Value>();
        match de.next() {
            Some(Ok(v)) => {
                let end = start + de.byte_offset();
                if is_call(&v) {
                    let json = if v.get("name").is_none() {
                        Err("a call names no tool".to_string())
                    } else if v.get("arguments").is_none() {
                        Err("a call carries its arguments".to_string())
                    } else {
                        Ok(v)
                    };
                    raw.push(Found {
                        start,
                        end,
                        closed: true,
                        json,
                    });
                }
                i = end;
            }
            Some(Err(e)) if ours(json) => {
                if e.is_eof() {
                    raw.push(Found {
                        start,
                        end: text.len(),
                        closed: false,
                        json: Err("cut".into()),
                    });
                    break;
                }
                // the block runs to the end of its line, at least to the error
                let mut at = 0usize;
                for (n, line) in json.split_inclusive('\n').enumerate() {
                    if n + 1 == e.line() {
                        at += e.column().min(line.len());
                        break;
                    }
                    at += line.len();
                }
                let line_end = text[start..].find('\n').map_or(text.len(), |p| start + p);
                let mut end = line_end.max(start + at.max(1)).min(text.len());
                while !text.is_char_boundary(end) {
                    end += 1;
                }
                raw.push(Found {
                    start,
                    end,
                    closed: true,
                    json: Err(format!("a call is not JSON: {e}")),
                });
                i = end;
            }
            Some(Err(e)) if e.is_eof() => break,
            _ => i = start + 1,
        }
    }
    let mut fill = String::with_capacity(text.len());
    let mut at = 0;
    for f in raw.iter().filter(|f| f.closed && f.json.is_ok()) {
        fill.push_str(&text[at..f.start]);
        fill.extend(text[f.start..f.end].chars().flat_map(|c| {
            if c == '\n' {
                vec!['\n']
            } else {
                vec!['x'; c.len_utf8()]
            }
        }));
        at = f.end;
    }
    fill.push_str(&text[at..]);
    let calls = blank_code(&blank_thinking(&fill));
    raw.into_iter()
        .filter(|f| {
            let outside = if f.closed && f.json.is_ok() {
                calls.as_bytes().get(f.start) == Some(&b'x')
            } else {
                calls.as_bytes().get(f.start) == Some(&b'{')
            };
            outside && !wrapped(&calls[..f.start])
        })
        .collect()
}

/// One call as our form writes it: its JSON object.
#[must_use]
pub fn render(name: &str, arguments: &Value) -> String {
    json!({"name": name, "arguments": arguments}).to_string()
}

/// The XML tags of [`SHIPPED_GRAMMAR`] `xml`: `call_open`, `name_close`, `call_close`,
/// `argument_open`, `argument_close`.
fn xml_tags() -> &'static std::collections::HashMap<String, String> {
    static T: std::sync::OnceLock<std::collections::HashMap<String, String>> =
        std::sync::OnceLock::new();
    T.get_or_init(|| {
        let g: Value = serde_json::from_str(SHIPPED_GRAMMAR).expect("the shipped grammar is JSON");
        g["xml"]
            .as_object()
            .expect("the shipped grammar has xml tags")
            .iter()
            .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
            .collect()
    })
}

/// The opening of one call in our `xml` form: its tag, the tool's name and the name's end.
#[must_use]
pub fn xml_open(name: &str) -> String {
    let t = xml_tags();
    format!("{}{name}{}", t["call_open"], t["name_close"])
}

/// The closing of one call in our `xml` form.
#[must_use]
pub fn xml_close() -> &'static str {
    &xml_tags()["call_close"]
}

/// One call as our `xml` form writes it: the tool's name, then one block per argument
/// (a string as written, anything else as its JSON), the tags from the shipped grammar.
#[must_use]
pub fn render_xml(name: &str, arguments: &Value) -> String {
    let t = xml_tags();
    let mut out = format!("{}{name}{}\n", t["call_open"], t["name_close"]);
    for (k, v) in arguments.as_object().into_iter().flatten() {
        let body = v.as_str().map_or_else(|| v.to_string(), str::to_string);
        out.push_str(&format!(
            "{}{k}{}{body}{}\n",
            t["argument_open"], t["name_close"], t["argument_close"]
        ));
    }
    out.push_str(&t["call_close"]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_ends_at_its_json_and_a_brace_inside_a_string_does_not_end_it() {
        let t = format!(
            "{} tail",
            render(
                "send",
                &json!({"payload": {"bytes": "a } b {\"name\":\"done\"}"}})
            )
        );
        let f = scan(&t);
        assert_eq!(f.len(), 1);
        assert!(f[0].closed);
        assert_eq!(&t[f[0].end..], " tail");
    }

    #[test]
    fn code_thinking_cut_calls_and_other_objects() {
        let done = render("done", &json!({}));
        assert!(
            scan(&format!("```\n{done}\n```")).is_empty(),
            "a call in a fence is a mention"
        );
        assert!(
            scan(&format!("use `{done}` to end")).is_empty(),
            "a call in backticks is a mention"
        );
        assert!(
            scan(&format!("{}{done}{}", think_open(), think_close())).is_empty(),
            "a call in thinking is thinking"
        );
        assert!(
            scan(r#"{"name":"Bob","age":3}"#).is_empty(),
            "an object naming no tool is prose"
        );
        assert_eq!(scan(&format!("ok {done}")).len(), 1);
        let cut = r#"{"name":"send","arguments":{"routing""#;
        assert!(!scan(cut)[0].closed);
    }

    #[test]
    fn the_think_tags_are_the_shipped_grammar_s() {
        let g: Value = serde_json::from_str(SHIPPED_GRAMMAR).unwrap();
        assert_eq!(think_open(), g["think"]["open"]);
        assert_eq!(think_close(), g["think"]["close"]);
        let t = format!("{}x{}y", think_open(), think_close());
        assert_eq!(
            blank_thinking(&t),
            format!("{} {}y", think_open(), think_close())
        );
    }
}
