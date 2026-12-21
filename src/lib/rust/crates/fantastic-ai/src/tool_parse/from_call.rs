//! OUR CALL AS THE ROUTER'S CALL (#854): a [`Call`] (`{name, arguments: {routing,
//! payload}}`, pure JSON) read into the flat [`ToolCall`] the router, the folds and the
//! projection work on — or refused, by name, with the fault the model is told.
//!
//! The call is read in the grammar it was written in ([`Grammar`]): the [`ToolCall`] holds
//! the ids ([`super::TOOLS`], [`ROUTING`], `payload`), whatever the set spells them.
//!
//! A `send`'s `routing` is lifted flat (`target_id`, `to`, `re`, `reply_to`, `title`,
//! `timeout`, `retries`, `id`) beside its `payload`; every other tool's arguments stay
//! as they are. Values keep the JSON type the model wrote.

use serde_json::{Map, Value};

use super::{ToolCall, ROUTING};
use crate::dialect::Call;
use crate::grammar::Grammar;
use crate::model_format::fill;
use crate::model_format::texts::{
    FAULT_ARGS_SHAPE, FAULT_NOT_A_TOOL, FAULT_NO_TARGET, FAULT_PAYLOAD, FAULT_ROUTING,
    FAULT_ROUTING_KEY, FAULT_SEND_ARGS, FAULT_STOP_REASON,
};

/// A refusal's text with the key names of `g` filled in (`{routing}`, `{payload}`, `{type}`,
/// `{target_id}`, `{to}`) and `extra`: the texts spell no key of their own (#1159).
pub(crate) fn keyed(g: &Grammar, text: &str, extra: &[(&str, &str)]) -> String {
    let mut values: Vec<(&str, &str)> = extra.to_vec();
    values.extend([
        ("routing", g.key("routing")),
        ("payload", g.key("payload")),
        ("type", "type"),
        ("target_id", g.route("target_id")),
        ("to", g.route("to")),
    ]);
    fill(text, &values)
}

/// `call`, written in the grammar `g`, as the router's call, or the fault that refuses it.
pub fn tool_call(g: &Grammar, call: &Call) -> Result<ToolCall, String> {
    let written = call.name.as_str();
    let Some(name) = g.tool_id(written) else {
        return Err(keyed(
            g,
            FAULT_NOT_A_TOOL,
            &[("name", written), ("tools", &g.tools().join(", "))],
        ));
    };
    let Value::Object(args) = &call.arguments else {
        return Err(keyed(g, FAULT_ARGS_SHAPE, &[]));
    };
    if name != "send" {
        if name == "stop" && !has_text(args.get("reason")) {
            return Err(keyed(g, FAULT_STOP_REASON, &[]));
        }
        return Ok(ToolCall::new(name, args.clone()));
    }
    send(g, args)
}

/// A send's arguments, `routing` flat in [`ROUTING`] order, then `payload`, under their ids.
fn send(g: &Grammar, args: &Map<String, Value>) -> Result<ToolCall, String> {
    let (routing_key, payload_key) = (g.key("routing"), g.key("payload"));
    if let Some(k) = args.keys().find(|k| *k != routing_key && *k != payload_key) {
        return Err(keyed(g, FAULT_SEND_ARGS, &[("key", k.as_str())]));
    }
    // a form that marks no types writes an empty object as an empty text
    let object = |key: &str| match args.get(key) {
        Some(Value::String(s)) if s.is_empty() => Some(Value::Object(Map::new())),
        given => given.cloned(),
    };
    let Some(Value::Object(written)) = object(routing_key) else {
        return Err(keyed(g, FAULT_ROUTING, &[]));
    };
    if let Some(k) = written.keys().find(|k| g.route_id(k).is_none()) {
        return Err(keyed(
            g,
            FAULT_ROUTING_KEY,
            &[
                ("key", k.as_str()),
                ("fields", g.routes().join(", ").as_str()),
            ],
        ));
    }
    // the routing under its ids
    let routing: Map<String, Value> = written
        .iter()
        .filter_map(|(k, v)| g.route_id(k).map(|id| (id.to_string(), v.clone())))
        .collect();
    let payload = match object(payload_key) {
        None => Map::new(),
        Some(Value::Object(p)) => p,
        Some(_) => return Err(keyed(g, FAULT_PAYLOAD, &[])),
    };
    let target = match routing.get("target_id") {
        Some(Value::String(s)) => {
            (!s.trim().is_empty()).then(|| Value::String(s.trim().to_string()))
        }
        Some(Value::Null) | None => None,
        // a target of any other shape reaches the router, which answers with its own refusal
        Some(other) => Some(other.clone()),
    };
    let to = normalize_to(routing.get("to").cloned());
    if target.is_none() && !to.as_ref().is_some_and(given) {
        return Err(keyed(g, FAULT_NO_TARGET, &[]));
    }
    let mut out = Map::new();
    if let Some(t) = target {
        out.insert("target_id".to_string(), t);
    }
    if let Some(list) = to.filter(given) {
        out.insert("to".to_string(), list);
    }
    for key in &ROUTING[2..] {
        if let Some(v) = routing.get(*key) {
            out.insert((*key).to_string(), v.clone());
        }
    }
    out.insert("payload".to_string(), Value::Object(payload));
    Ok(ToolCall::new("send", out))
}

/// A value that is text with more than spaces in it.
fn has_text(v: Option<&Value>) -> bool {
    v.and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty())
}

/// Does a `to` name anyone: a non-empty text or list, or any other value.
fn given(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        _ => true,
    }
}

/// `to` as the router reads it: a non-blank string becomes a one-element list; a list
/// keeps its non-blank members as text; every other value is kept raw, and the router
/// answers it with its own no-target reply the model can read.
fn normalize_to(raw: Option<Value>) -> Option<Value> {
    match raw {
        Some(Value::String(s)) => {
            let t = fantastic_bundle::py_strip(&s);
            if t.is_empty() {
                Some(Value::String(s))
            } else {
                Some(Value::Array(vec![Value::String(t.to_string())]))
            }
        }
        Some(Value::Array(items)) => Some(Value::Array(
            items
                .iter()
                .map(|v| fantastic_bundle::py_strip(&crate::helpers::shown(v)).to_string())
                .filter(|s| !s.is_empty())
                .map(Value::String)
                .collect(),
        )),
        other => other,
    }
}
