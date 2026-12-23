//! WHAT IS MEANT AS A CALL AND IS OF NO DIALECT: a JSON object that names a tool in
//! another shape (`{"tool": …}`, `"parameters"`), and a `send`'s arguments with no call
//! around them. Each is found with the calls it holds, so the chat can show the call to
//! write instead; none is run. The end of a call that no call before it opened is told too.

use super::parts::{Foreign, Part, Span, What};
use super::Call;
use crate::grammar::Grammar;
use fantastic_kernel::typing::object_from_text;
use regex::Regex;
use serde_json::{Map, Value};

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
    found.extend(headless(g, text, left, &taken));
    parts.extend(found);
}

/// The ends of a call that no call before them opened: those of `closers` that still stand in
/// `left` and do not end a marker `around` a call. Those with only white space between them
/// are one.
pub(super) fn closers(closers: &[&str], left: &str, around: &dyn Fn(usize) -> bool) -> Vec<Part> {
    let mut found: Vec<Span> = closers
        .iter()
        .flat_map(|c| left.match_indices(c).map(|(at, t)| (at, at + t.len())))
        .filter(|(at, _)| !around(*at))
        .collect();
    found.sort_unstable();
    let mut runs: Vec<Span> = Vec::new();
    for (at, end) in found {
        match runs.last_mut() {
            Some((_, last)) if at < *last || left[*last..at].trim().is_empty() => {
                *last = end.max(*last);
            }
            _ => runs.push((at, end)),
        }
    }
    runs.into_iter()
        .map(|span| Part::new(span, What::Foreign(Foreign::Closer, Vec::new())))
        .collect()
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
    // a named call, or `send`'s arguments written bare (`{"routing": …, "type": …}`)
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
        // an object that says where a call goes and holds more is `send`'s arguments with no
        // call around them, whatever that more is
        let bare = obj.len() > 1 && aimed(g, &obj);
        let name = name_keys
            .iter()
            .find_map(|k| obj.get(*k).and_then(Value::as_str));
        let Some(name) = bare.then_some(g.tool("send")).or(name) else {
            continue;
        };
        let arguments = if bare {
            // the tool's own name beside them is no argument
            let named = |k: &String, v: &Value| {
                name_keys.contains(&k.as_str()) && v.as_str() == Some(g.tool("send"))
            };
            let args = obj.iter().filter(|(k, v)| !named(k, v));
            Value::Object(args.map(|(k, v)| (k.clone(), v.clone())).collect())
        } else {
            args_keys
                .iter()
                .find_map(|k| obj.get(*k).cloned())
                .unwrap_or_else(|| Value::Object(Map::new()))
        };
        // arguments with no verb are no call to write again
        let calls = (!bare || send_args(g, &obj)).then(|| Call {
            name: name.to_string(),
            arguments,
        });
        let how = if bare { Foreign::Bare } else { Foreign::Shape };
        out.push(Part::new(
            (m.start(), end),
            What::Foreign(how, calls.into_iter().collect()),
        ));
    }
    out
}

/// Whether `args` say where a call goes: a `routing` with a verb beside it, or one that names
/// a target (as an object or as its JSON text). Any other `routing` is a word of the prose.
fn aimed(g: &Grammar, args: &Map<String, Value>) -> bool {
    let mut routing = args.get(g.key("routing")).cloned().unwrap_or_default();
    object_from_text(&mut routing);
    send_args(g, args) || routing.get(g.route("target_id")).is_some()
}

/// Whether `args` are those of a `send`: where it goes, and the verb.
fn send_args(g: &Grammar, args: &Map<String, Value>) -> bool {
    args.contains_key(g.key("routing")) && args.contains_key("type")
}

/// Parameters of our `xml` form written with no call opener before them: each run of them;
/// `send`'s own are the whole call.
fn headless(g: &Grammar, text: &str, left: &str, taken: &dyn Fn(usize) -> bool) -> Vec<Part> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while let Some(i) = left[at..].find(g.argument_open()).map(|i| i + at) {
        let (args, end) = super::xml::bare(&super::xml::Tags::of(g), &text[i..]);
        let span: Span = (i, i + end.max(g.argument_open().len()));
        at = span.1;
        if taken(i) {
            continue;
        }
        let calls = send_args(g, &args)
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
