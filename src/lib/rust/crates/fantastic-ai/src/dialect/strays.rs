//! WHAT IS MEANT AS A CALL AND IS OF NO DIALECT: a JSON object that names a tool in
//! another shape (`{"tool": …}`, `"parameters"`), a `send`'s arguments with no call around
//! them, and the token-marked form (`<|open|>call tool="…"<|sep|>…`). Each is found with
//! the calls it holds, so the chat can show the call to write instead; none is run.

use super::parts::{Foreign, Part, Span, What};
use super::Call;
use crate::grammar::Grammar;
use regex::Regex;
use serde_json::{Map, Value};
use std::sync::OnceLock;

/// The keys other call shapes name a tool under; the grammar's own name key is read too.
const NAME_KEYS: [&str; 4] = ["name", "tool", "tool_name", "function"];
/// The keys other call shapes hold arguments under; the grammar's own arguments key is read too.
const ARGS_KEYS: [&str; 2] = ["arguments", "parameters"];

/// Adds to `parts` what of `text` is meant as a call and is of no dialect. `left` is `text`
/// with its call blocks, its thinking and its code blanked, `own` the calls that still stand
/// in it.
pub(super) fn add(g: &Grammar, text: &str, left: &str, own: &[Part], parts: &mut Vec<Part>) {
    let taken = |at: usize| own.iter().any(|p| at >= p.start && at < p.end);
    let mut found = shaped(g, left, &taken);
    found.extend(token_marked(text, left, &taken));
    found.extend(headless(g, text, left, &taken));
    parts.extend(found);
}

/// `key` first, then every entry of `others` that is not `key`.
fn keys<'k>(key: &'k str, others: &[&'k str]) -> Vec<&'k str> {
    std::iter::once(key)
        .chain(others.iter().copied().filter(|k| *k != key))
        .collect()
}

/// A JSON object opening with a name key and one of `g`'s tool names.
fn json_re(g: &Grammar) -> Regex {
    let quote = |v: Vec<&str>| {
        v.into_iter()
            .map(regex::escape)
            .collect::<Vec<_>>()
            .join("|")
    };
    // a named call, or `send`'s arguments written bare (`{"routing": …, "payload": …}`)
    Regex::new(&format!(
        r#"\{{\s*(?:"(?:{})"\s*:\s*"({})"|"{}"\s*:)"#,
        quote(keys(g.key("name"), &NAME_KEYS)),
        quote(g.tools()),
        regex::escape(g.key("routing"))
    ))
    .expect("json")
}

/// The JSON objects that name a tool in another shape.
fn shaped(g: &Grammar, left: &str, taken: &dyn Fn(usize) -> bool) -> Vec<Part> {
    if !left.contains('{') {
        return Vec::new();
    }
    let re = json_re(g);
    let (name_keys, args_keys) = (
        keys(g.key("name"), &NAME_KEYS),
        keys(g.key("arguments"), &ARGS_KEYS),
    );
    let mut out = Vec::new();
    let mut at = 0usize;
    while let Some(m) = re.find_at(left, at) {
        let mut de = serde_json::Deserializer::from_str(&left[m.start()..]).into_iter::<Value>();
        let parsed = de.next().and_then(Result::ok);
        let end = m.start() + de.byte_offset().max(m.len());
        at = end.max(m.end());
        if taken(m.start()) {
            continue;
        }
        let Some(Value::Object(obj)) = parsed else {
            continue;
        };
        let name = name_keys
            .iter()
            .find_map(|k| obj.get(*k).and_then(Value::as_str));
        // `send`'s arguments with no call around them: the call they are is `send`
        let bare = name.is_none()
            && obj.contains_key(g.key("routing"))
            && obj.contains_key(g.key("payload"));
        let Some(name) = name.or(bare.then_some(g.tool("send"))) else {
            continue;
        };
        let arguments = if bare {
            Value::Object(obj.clone())
        } else {
            args_keys
                .iter()
                .find_map(|k| obj.get(*k).cloned())
                .unwrap_or_else(|| Value::Object(Map::new()))
        };
        let call = Call {
            name: name.to_string(),
            arguments,
        };
        let how = if bare { Foreign::Bare } else { Foreign::Shape };
        out.push(Part::new(
            (m.start(), end),
            What::Foreign(how, vec![call]),
        ));
    }
    out
}

// ─── a model's own token-marked call form (`<|open|>call tool="…"<|sep|>…`) ─────────────

const OPEN: &str = "<|open|>";
const CLOSE: &str = "<|close|>";

/// The value of `attr="…"` in a token-marked opener's head.
fn attr<'a>(head: &'a str, attr: &str) -> Option<&'a str> {
    let at = head.find(&format!("{attr}=\""))? + attr.len() + 2;
    head[at..].split_once('"').map(|(v, _)| v)
}

/// One piece of a token-marked block: an opener's head, a closer's name, or text.
#[derive(Debug, PartialEq)]
enum Tok<'a> {
    Open(&'a str),
    Close(&'a str),
    Text(&'a str),
}

/// The pieces of a token-marked block. The markers are read loosely (`<|sep|>` and
/// `<|sep>` alike), as a model writes them: an opener's head runs to its separator, a
/// closer's name to the next marker.
fn tokens(s: &str) -> Vec<Tok<'_>> {
    static R: OnceLock<Regex> = OnceLock::new();
    let re = R.get_or_init(|| Regex::new(r"<\|(open|close|sep)\|?>").expect("marks"));
    let mut out = Vec::new();
    let marks: Vec<(usize, usize, &str)> = re
        .captures_iter(s)
        .map(|c| {
            let m = c.get(0).expect("whole");
            (m.start(), m.end(), c.get(1).expect("kind").as_str())
        })
        .collect();
    let mut at = 0usize;
    for (i, (start, end, kind)) in marks.iter().enumerate() {
        if *start < at {
            continue;
        }
        if *start > at {
            out.push(Tok::Text(&s[at..*start]));
        }
        let next = marks.get(i + 1).map_or(s.len(), |m| m.0);
        match *kind {
            "open" => out.push(Tok::Open(s[*end..next].trim())),
            "close" => out.push(Tok::Close(s[*end..next].trim())),
            _ => {
                at = *end;
                continue;
            }
        }
        at = next;
    }
    if at < s.len() {
        out.push(Tok::Text(&s[at..]));
    }
    out
}

/// The arguments from `t[i..]` up to the first closer no argument takes: `(arguments, i)`.
/// An `object` holds arguments again; it ends at `<|close|>object` (then its argument's
/// closer) or at its argument's own closer. A value is its text, read as JSON unless typed
/// `string`.
fn marked_args(t: &[Tok<'_>], mut i: usize) -> Option<(Map<String, Value>, usize)> {
    let mut out = Map::new();
    loop {
        while let Some(Tok::Text(x)) = t.get(i) {
            if !x.trim().is_empty() {
                return None;
            }
            i += 1;
        }
        let Some(Tok::Open(head)) = t.get(i) else {
            return Some((out, i));
        };
        let key = attr(head, "key")?.to_string();
        i += 1;
        let v = if attr(head, "type") == Some("object") {
            let (inner, j) = marked_args(t, i)?;
            i = j;
            if t.get(i) == Some(&Tok::Close("object")) {
                i += 1;
            }
            Value::Object(inner)
        } else {
            let raw = match t.get(i) {
                Some(Tok::Text(x)) => {
                    i += 1;
                    *x
                }
                _ => "",
            };
            match attr(head, "type") {
                Some("string") => Value::String(raw.to_string()),
                _ => serde_json::from_str(raw).unwrap_or_else(|_| Value::String(raw.to_string())),
            }
        };
        if t.get(i) != Some(&Tok::Close("argument")) {
            return None;
        }
        i += 1;
        out.insert(key, v);
    }
}

/// The calls written in the token-marked form; a block that does not read holds none.
fn token_marked(text: &str, left: &str, taken: &dyn Fn(usize) -> bool) -> Vec<Part> {
    let opener = format!("{OPEN}call ");
    let close = format!("{CLOSE}call");
    let mut out = Vec::new();
    let mut at = 0usize;
    while let Some(i) = left[at..].find(&opener).map(|i| i + at) {
        let end = text[i..].find(&close).map_or(text.len(), |e| {
            let after = i + e + close.len();
            // its separator, as loosely as the model writes it
            after
                + ["<|sep|>", "<|sep>"]
                    .iter()
                    .find(|s| text[after..].starts_with(**s))
                    .map_or(0, |s| s.len())
        });
        at = end;
        if taken(i) {
            continue;
        }
        let t = tokens(&text[i..end]);
        let call = match t.first() {
            Some(Tok::Open(head)) => attr(head, "tool").and_then(|name| {
                marked_args(&t, 1).map(|(args, _)| Call {
                    name: name.to_string(),
                    arguments: Value::Object(args),
                })
            }),
            _ => None,
        };
        out.push(Part::new(
            (i, end),
            What::Foreign(Foreign::Tokens, call.into_iter().collect()),
        ));
    }
    out
}

/// Parameters of our `xml` form written with no call opener before them: each run of them;
/// `send`'s two arguments are the whole call.
fn headless(g: &Grammar, text: &str, left: &str, taken: &dyn Fn(usize) -> bool) -> Vec<Part> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while let Some(i) = left[at..].find(g.argument_open()).map(|i| i + at) {
        let (args, end) = super::xml::bare(g, &text[i..]);
        let span: Span = (i, i + end.max(g.argument_open().len()));
        at = span.1;
        if taken(i) {
            continue;
        }
        let calls = (args.contains_key(g.key("routing")) && args.contains_key(g.key("payload")))
            .then(|| Call {
                name: g.tool("send").into(),
                arguments: Value::Object(args),
            })
            .into_iter()
            .collect();
        out.push(Part::new(span, What::Foreign(Foreign::Bare, calls)));
    }
    out
}
