//! Our own form `json`: a call is a pure JSON object of the text itself. It is also the form
//! every call is STORED in, whatever the chat's dialect ([`split`] reads a stored text).

use super::{markup, Call, Dialect, Reader, DEFAULT_ID, FORM_JSON};
use crate::grammar::Grammar;
use serde_json::{Map, Value};

/// Whether a value starting at `json` that does not parse was written as one of our calls:
/// it names one of our tools first, or opens with its `arguments`.
fn ours(g: &Grammar, json: &str) -> bool {
    match g.named(json) {
        Some(n) => g.tool_id(n).is_some(),
        None => json.strip_prefix('{').is_some_and(|r| {
            r.trim_start().strip_prefix('"').is_some_and(|k| {
                k.strip_prefix(g.key("arguments"))
                    .is_some_and(|q| q.starts_with('"'))
            })
        }),
    }
}

/// What a whole top-level JSON value is as a call: an object whose FIRST key is `name` or
/// `arguments`, naming one of our tools, or any name with `arguments` (a wrong tool is a
/// call attempt: the router names the fault). Anything else is prose.
pub(super) fn call_body(g: &Grammar, v: &Value) -> Option<Body> {
    let obj = v.as_object()?;
    let first = obj.keys().next()?;
    let (name_key, args_key) = (g.key("name"), g.key("arguments"));
    if first != name_key && first != args_key {
        return None;
    }
    let args = obj.get(args_key);
    match obj.get(name_key).and_then(Value::as_str) {
        Some(n) if args.is_some() => Some(Body::Call(Call {
            name: n.to_string(),
            arguments: args.cloned().expect("checked"),
        })),
        // one of our tools with no arguments is a call written wrong, not one with `{}` (no fallback)
        Some(n) if g.tool_id(n).is_some() => Some(Body::Bad(
            crate::model_format::texts::FAULT_NO_ARGUMENTS.to_string(),
        )),
        Some(_) => None,
        None if args.is_some() => Some(Body::Bad(
            crate::model_format::texts::FAULT_NO_TOOL.to_string(),
        )),
        None => None,
    }
}

/// Why a call whose JSON does not parse is not read.
pub(super) fn not_json(e: &serde_json::Error) -> String {
    format!("{}{e}", crate::model_format::texts::FAULT_NOT_JSON)
}

/// The byte offset in `json` a parse error points at (its line and column).
fn error_at(json: &str, e: &serde_json::Error) -> usize {
    let mut at = 0usize;
    for (n, line) in json.split_inclusive('\n').enumerate() {
        if n + 1 == e.line() {
            at += e.column().min(line.len());
            break;
        }
        at += line.len();
    }
    let mut at = at.clamp(1, json.len());
    while !json.is_char_boundary(at) {
        at += 1;
    }
    at
}

/// Our own pure-JSON form, written in the grammar `g`.
pub fn json_dialect(g: &'static Grammar) -> Dialect {
    Dialect {
        id: DEFAULT_ID,
        grammar: g,
        form: FORM_JSON,
        rows_are_its_text: true,
        holds: super::Holds::Json,
        value: Box::new(Value::to_string),
        value_in: Box::new(super::object_in),
        reader: Reader::Json,
        reply: Box::new(|v| Ok(crate::tool_parse::render_reply(v))),
        calls: Box::new(move |calls| {
            Ok(calls
                .iter()
                .map(|c| render_one(g, c))
                .collect::<Vec<_>>()
                .join("\n"))
        }),
    }
}

/// The first place at or after `from` where a call-shaped value starts (code not
/// considered): for readers that skip a call's JSON, and for defang.
pub(crate) fn next_call(g: &Grammar, text: &str, from: usize) -> Option<usize> {
    walk(g, text, from, true).first().map(|f| f.start)
}

/// One call as our form writes it: its JSON object, nothing around it.
pub fn render_one(g: &Grammar, c: &Call) -> String {
    let mut m = Map::new();
    m.insert(g.key("name").to_string(), Value::String(c.name.clone()));
    m.insert(g.key("arguments").to_string(), c.arguments.clone());
    Value::Object(m).to_string()
}

/// What a stretch of text that opened as our form holds.
#[derive(Debug, Clone, PartialEq)]
pub enum Body {
    /// A call, whole.
    Call(Call),
    /// A call written wrong: why.
    Bad(String),
    /// A call cut off: the text ended inside its JSON.
    Open,
}

/// One place in a text where our form was written.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    /// Byte index of the call's `{`.
    pub start: usize,
    /// Byte index just past its closing `}` (or the end of the text, when cut).
    pub end: usize,
    /// What it holds.
    pub body: Body,
}

/// Every call-shaped TOP-LEVEL JSON value in `text`, code included, in order: the raw
/// walk. A value nested inside another (`[{"name":…}]`, a record holding a call) is never
/// a call. `first`: stop at the first one.
fn walk(g: &Grammar, text: &str, from: usize, first: bool) -> Vec<Found> {
    let mut out = Vec::new();
    let mut i = from;
    while let Some(off) = text.get(i..).and_then(|r| r.find(['{', '['])) {
        let start = i + off;
        let json = &text[start..];
        let mut de = serde_json::Deserializer::from_str(json).into_iter::<Value>();
        match de.next() {
            Some(Ok(v)) => {
                let end = start + de.byte_offset();
                if let Some(body) = call_body(g, &v) {
                    out.push(Found { start, end, body });
                }
                // whatever it holds is inside it
                i = end;
            }
            Some(Err(e)) if ours(g, json) => {
                if e.is_eof() {
                    out.push(Found {
                        start,
                        end: text.len(),
                        body: Body::Open,
                    });
                    break;
                }
                // the block shown back runs to the end of its line (no fill: it is judged on the text as written)
                let end = text[start..]
                    .find('\n')
                    .map_or(text.len(), |p| start + p)
                    .max(start + error_at(json, &e));
                out.push(Found {
                    start,
                    end,
                    body: Body::Bad(not_json(&e)),
                });
                i = end;
            }
            Some(Err(e)) if e.is_eof() => break,
            _ => i = start + 1,
        }
        if first && !out.is_empty() {
            break;
        }
    }
    out
}

/// Every call of ours in `text`, in order. A call is a top-level JSON object naming one
/// of our tools; it ends at its closing brace. One written inside code (a fence, a
/// backtick span) or inside thinking is a mention, not a call — whatever the form — and
/// text before a stray `</think>` is thinking too: only the answer holds calls.
pub fn scan(g: &Grammar, text: &str) -> Vec<Found> {
    let found = walk(g, text, markup::stray_end(g, text), false);
    if found.is_empty() {
        return found;
    }
    // each whole call filled with a mark, so a backtick inside its JSON opens no code span,
    // then code and thinking blanked: a mark that survives is a call outside code. A broken
    // or cut one is judged on the text as written (its fill would swallow a closing backtick).
    let mut fill = String::with_capacity(text.len());
    let mut at = 0usize;
    for f in found.iter().filter(|f| matches!(f.body, Body::Call(_))) {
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
    // a broken or cut call is judged on the same mask, its own text unfilled: a backtick
    // inside an earlier whole call cannot hide it
    let masked = markup::code_masked(g, &fill);
    found
        .into_iter()
        .filter(|f| match f.body {
            Body::Call(_) => masked.as_bytes().get(f.start) == Some(&b'x'),
            _ => masked.as_bytes().get(f.start) == Some(&b'{'),
        })
        .collect()
}

/// A piece of a stored text.
#[derive(Debug, Clone, PartialEq)]
pub enum Seg<'a> {
    /// Prose, thinking, and anything that opened as a call and was not one, as written.
    Text(&'a str),
    /// A run of whole calls with only white space between them, and the text they were
    /// written as.
    Calls(Vec<Call>, &'a str),
}

/// A stored text as prose and runs of our calls, in order.
pub fn split<'a>(g: &Grammar, text: &'a str) -> Vec<Seg<'a>> {
    let mut out = Vec::new();
    let mut at = 0usize;
    // the open run: (first start, last end, calls)
    let mut run: Option<(usize, usize, Vec<Call>)> = None;
    let flush =
        |out: &mut Vec<Seg<'a>>, run: &mut Option<(usize, usize, Vec<Call>)>, at: &mut usize| {
            if let Some((s, e, calls)) = run.take() {
                if *at < s {
                    out.push(Seg::Text(&text[*at..s]));
                }
                out.push(Seg::Calls(calls, &text[s..e]));
                *at = e;
            }
        };
    // only calls at the top level: one inside a tag (a native `<tool_call>{…}`) is not ours
    for s in markup::scan(g, text) {
        if s.wrapper.is_some() {
            continue;
        }
        let f = s.found;
        let Body::Call(c) = f.body else { continue };
        match run.as_mut() {
            Some((_, e, calls)) if text[*e..f.start].trim().is_empty() => {
                calls.push(c);
                *e = f.end;
            }
            _ => {
                flush(&mut out, &mut run, &mut at);
                run = Some((f.start, f.end, vec![c]));
            }
        }
    }
    flush(&mut out, &mut run, &mut at);
    if at < text.len() {
        out.push(Seg::Text(&text[at..]));
    }
    out
}
