//! THE CALL, AS THE INTERNAL GRAMMAR (#854): what the crate-read types ([`super::native`])
//! do with a call a `tool-parser` parser read: its JSON arguments as the internal call
//! text, or the report that refuses it.

use serde_json::{Map, Value};

use super::fill;
use crate::tool_parse::grammar::{envelopes, parse_call, ROUTING};
use crate::tool_parse::{extract_tool_calls, render_call, CLOSE};

/// The call could not be read: `{error}`.
pub(crate) const REPORT_OTHER: &str = include_str!("res/native/report_other.txt");
/// A key beside `routing` and `payload` in a send: `{key}`.
const REPORT_SEND_ARGS: &str = include_str!("res/native/report_send_args.txt");
/// A send with no `routing` object.
pub(crate) const REPORT_ROUTING: &str = include_str!("res/native/report_routing.txt");
/// A key that is not a routing field: `{key}`, `{fields}`.
pub(crate) const REPORT_ROUTING_KEY: &str = include_str!("res/native/report_routing_key.txt");
/// A `payload` that is not an object.
const REPORT_PAYLOAD: &str = include_str!("res/native/report_payload.txt");
/// A send that names no target.
const REPORT_NO_TARGET: &str = include_str!("res/native/report_no_target.txt");
/// The internal form's discard for `reply_to`: the word `null`
/// (`<reply_to>null</reply_to>`, as the default type's how-to spells it).
const REPLY_TO_NULL: &str = "null";

/// The internal call text of `name` with `internal` arguments, after it has been read
/// back: the text must read as this one call, and a value holding the form's own tags
/// (`</call>` outside a body) would not.
pub(crate) fn internal_text(name: &str, internal: &Map<String, Value>) -> Result<String, String> {
    let text = render_call(name, internal);
    let back = extract_tool_calls(&text);
    if back.len() == 1 && back[0].name == name && envelopes(&text).len() == 1 {
        return Ok(text);
    }
    let block = &text[crate::tool_parse::OPEN.len()..text.len() - CLOSE.len()];
    let error = match parse_call(block) {
        Err(m) => m.0,
        // it parses alone but not inside the text: a value closes the call early
        Ok(_) => crate::tool_parse::defang(&text),
    };
    Err(fill(REPORT_OTHER, &[("error", error.as_str())]))
}

/// A send's JSON arguments as the internal send arguments: routing flat in [`ROUTING`]
/// order, then `payload` (a `bytes` string in it is the body, as JSON decoded it).
pub(crate) fn send_args(args: &Map<String, Value>) -> Result<Map<String, Value>, String> {
    if let Some(k) = args.keys().find(|k| *k != "routing" && *k != "payload") {
        return Err(fill(REPORT_SEND_ARGS, &[("key", k.as_str())]));
    }
    let Some(Value::Object(routing)) = args.get("routing") else {
        return Err(REPORT_ROUTING.to_string());
    };
    if let Some(k) = routing.keys().find(|k| !ROUTING.contains(&k.as_str())) {
        return Err(fill(
            REPORT_ROUTING_KEY,
            &[("key", k.as_str()), ("fields", ROUTING.join(", ").as_str())],
        ));
    }
    let mut payload = match args.get("payload") {
        None => Map::new(),
        Some(Value::Object(p)) => p.clone(),
        Some(_) => return Err(REPORT_PAYLOAD.to_string()),
    };
    let body = match payload.shift_remove("bytes") {
        None => None,
        Some(Value::String(b)) => Some(b),
        Some(_) => return Err(REPORT_PAYLOAD.to_string()),
    };
    let named = |v: Option<&Value>| match v.map(text_of) {
        Some(Value::String(s)) => !s.trim().is_empty(),
        Some(Value::Array(items)) => items
            .iter()
            .any(|x| x.as_str().is_some_and(|s| !s.trim().is_empty())),
        _ => false,
    };
    if !named(routing.get("target_id")) && !named(routing.get("to")) {
        return Err(REPORT_NO_TARGET.to_string());
    }
    let mut out = Map::new();
    for key in ROUTING {
        if let Some(v) = routing.get(key) {
            let v = match v {
                Value::Null if key == "reply_to" => Value::String(REPLY_TO_NULL.to_string()),
                _ => text_of(v),
            };
            out.insert(key.to_string(), v);
        }
    }
    let mut p: Map<String, Value> = payload
        .iter()
        .map(|(k, v)| (k.clone(), text_of(v)))
        .collect();
    if let Some(b) = body {
        p.insert("bytes".to_string(), Value::String(b));
    }
    out.insert("payload".to_string(), Value::Object(p));
    Ok(out)
}

/// A JSON value with every leaf as text: a number as its literal, `true` and `false` as
/// those words. `null` stays null: the internal form writes it as an empty tag, the
/// notation's null, which the router reads as null where the schema allows it. The
/// internal form types nothing else.
pub(crate) fn text_of(v: &Value) -> Value {
    match v {
        Value::Null => Value::Null,
        Value::Bool(b) => Value::String(if *b { "true" } else { "false" }.to_string()),
        Value::Number(n) => Value::String(n.to_string()),
        Value::String(s) => Value::String(s.clone()),
        Value::Array(items) => Value::Array(items.iter().map(text_of).collect()),
        Value::Object(m) => Value::Object(m.iter().map(|(k, x)| (k.clone(), text_of(x))).collect()),
    }
}
