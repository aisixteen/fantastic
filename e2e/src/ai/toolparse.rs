//! TOOL-CALL READING, as the kernel reads a model's text: the harness never links the
//! product, and a test's own reader of "what the model called" must agree with the
//! dispatcher, so it carries the same shape and is checked against the same cases.
//!
//! A call is PURE JSON in our form, `{json}`:
//!
//! ```text
//! {"name":"send","arguments":{"routing":{"target_id":"notes"},
//!   "payload":{"type":"write","path":"a.txt","bytes":"file text, escaped"}}}
//! ```
//!
//! File text rides INSIDE the JSON as an escaped string. A value keeps the JSON type it
//! was written with. Nothing is repaired: a call that does not parse is a [`Malformed`]
//! with its fault named.

use super::grammar::{self, Found};
use serde_json::{json, Map, Value};

/// The tools; any other `name` is refused with the shape.
pub const TOOLS: [&str; 6] = [
    "send",
    "done",
    "inquiry_answer",
    "keep",
    "line_summary",
    "stop",
];
/// Call-level fields of a `send`: they ride in `routing`; everything else is the payload.
pub const ROUTING: [&str; 8] = [
    "target_id",
    "to",
    "re",
    "reply_to",
    "title",
    "timeout",
    "retries",
    "id",
];

/// A call-shaped block that does not parse: the fault, named for the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Malformed(pub String);

impl std::fmt::Display for Malformed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// One parsed call.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    /// The tool: `send`, `done`, `inquiry_answer`, ….
    pub name: String,
    /// A `send`: `target_id`/`to`/`re`/… and `payload`, flat; other tools: the arguments.
    pub arguments: Value,
}

fn mal<T>(s: impl Into<String>) -> Result<T, Malformed> {
    Err(Malformed(s.into()))
}

fn nonblank(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// `to` as the kernel reads it: a non-blank text is a one-element list, a list keeps its
/// non-blank members as text.
fn recipients(to: Value) -> Option<Vec<Value>> {
    let text = |v: &Value| match v {
        Value::String(s) => s.trim().to_string(),
        other => other.to_string(),
    };
    let list: Vec<Value> = match to {
        Value::Array(a) => a
            .iter()
            .map(text)
            .filter(|s| !s.is_empty())
            .map(Value::String)
            .collect(),
        Value::Null => vec![],
        other => Some(text(&other))
            .filter(|s| !s.is_empty())
            .map(Value::String)
            .into_iter()
            .collect(),
    };
    (!list.is_empty()).then_some(list)
}

/// A call's JSON as the harness's [`Call`]: a `send`'s `routing` lifted flat beside its
/// `payload`.
///
/// # Errors
/// [`Malformed`], with the fault named.
pub fn call_of(v: &Value) -> Result<Call, Malformed> {
    let Some(name) = v.get("name").and_then(Value::as_str) else {
        return mal("a call names no tool: it is {\"name\": …, \"arguments\": …}");
    };
    if !TOOLS.contains(&name) {
        return mal(format!(
            "`{name}` is not a tool — the tools are {}. A VERB goes in `payload.type` of a `send`",
            TOOLS.join(", ")
        ));
    }
    let args = match v.get("arguments") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(m)) => m.clone(),
        Some(_) => return mal("`arguments` is an object"),
    };
    if name != "send" {
        return Ok(Call {
            name: name.to_string(),
            arguments: Value::Object(args),
        });
    }
    if let Some(k) = args.keys().find(|k| *k != "routing" && *k != "payload") {
        return mal(format!(
            "`{k}` beside `routing` — every argument of the verb goes inside `payload`"
        ));
    }
    let Some(Value::Object(routing)) = args.get("routing") else {
        return mal("a send holds `routing` (an object such as {\"target_id\": \"agent id\"})");
    };
    if let Some(k) = routing.keys().find(|k| !ROUTING.contains(&k.as_str())) {
        return mal(format!(
            "`{k}` is not a routing field — the routing fields are {}; an argument of the verb goes inside `payload`",
            ROUTING.join(", ")
        ));
    }
    let payload = match args.get("payload") {
        None => Value::Object(Map::new()),
        Some(p @ Value::Object(_)) => p.clone(),
        Some(_) => {
            return mal("`payload` holds the message as an object (`{\"type\": \"verb\", …}`)")
        }
    };
    let target = nonblank(routing.get("target_id"));
    let to = routing.get("to").cloned().and_then(recipients);
    if target.is_none() && to.is_none() {
        return mal(
            "a send names its target in `routing`: `target_id`, or several recipients as `to`",
        );
    }
    let mut out = Map::new();
    if let Some(t) = target {
        out.insert("target_id".into(), Value::String(t));
    }
    if let Some(to) = to {
        out.insert("to".into(), Value::Array(to));
    }
    for key in &ROUTING[2..] {
        if let Some(v) = routing.get(*key) {
            out.insert((*key).to_string(), v.clone());
        }
    }
    out.insert("payload".into(), payload);
    Ok(Call {
        name: "send".into(),
        arguments: Value::Object(out),
    })
}

/// `(call | fault, closed)` of every place the call form is written, in document order.
fn read(text: &str) -> Vec<(Result<Call, Malformed>, bool)> {
    grammar::scan(text)
        .into_iter()
        .filter_map(|Found { closed, json, .. }| match json {
            Ok(v) => Some((call_of(&v), closed)),
            // a call cut off is not a fault: the cut marker says so
            Err(_) if !closed => None,
            Err(why) => Some((Err(Malformed(why)), closed)),
        })
        .collect()
}

/// Every finalized call in a complete string. A call with no closer is NOT a call: the
/// model stopped before it closed, so nothing is dispatched.
#[must_use]
pub fn extract_tool_calls(text: &str) -> Vec<Call> {
    read(text)
        .into_iter()
        .filter_map(|(c, done)| c.ok().filter(|_| done))
        .collect()
}

/// The faults of the closed calls that were written and did not parse, in order.
#[must_use]
pub fn malformed_faults(text: &str) -> Vec<String> {
    read(text)
        .into_iter()
        .filter(|(_, done)| *done)
        .filter_map(|(c, _)| c.err().map(|m| m.0))
        .collect()
}

/// `{name, arguments}` (the flat [`Call`]) as our form's text: what a signature
/// compares, and what anything that shows a call prints.
#[must_use]
pub fn render_call(name: &str, arguments: &Value) -> String {
    if name != "send" {
        return grammar::render(name, arguments);
    }
    let args = arguments.as_object().cloned().unwrap_or_default();
    let routing: Map<String, Value> = ROUTING
        .iter()
        .filter_map(|k| args.get(*k).map(|v| ((*k).to_string(), v.clone())))
        .collect();
    let payload = args.get("payload").cloned().unwrap_or_else(|| json!({}));
    grammar::render("send", &json!({"routing": routing, "payload": payload}))
}

/// A `send` to `target` carrying `payload`, as a scripted model writes it.
#[must_use]
pub fn send_text(target: &str, payload: &Value) -> String {
    grammar::render(
        "send",
        &json!({"routing": {"target_id": target}, "payload": payload}),
    )
}

/// A `send` with its whole `routing` object (`target_id`, `reply_to`, `title`, …).
#[must_use]
pub fn send_routed(routing: &Value, payload: &Value) -> String {
    grammar::render("send", &json!({"routing": routing, "payload": payload}))
}

/// The `done` call.
#[must_use]
pub fn done_text() -> String {
    grammar::render("done", &json!({}))
}

#[cfg(test)]
mod tests {
    //! Cases the kernel's own reader holds (`fantastic-ai/src/dialect`,
    //! `tool_parse/from_call.rs`): what the dispatcher reads, this reads.
    use super::*;

    fn one(text: &str) -> Call {
        let c = extract_tool_calls(text);
        assert_eq!(c.len(), 1, "{c:?}");
        c.into_iter().next().unwrap()
    }

    fn refused(text: &str, needles: &[&str]) -> String {
        assert!(extract_tool_calls(text).is_empty());
        let bad = malformed_faults(text);
        assert_eq!(bad.len(), 1, "{bad:?}");
        for n in needles {
            assert!(bad[0].contains(n), "{n} not in {}", bad[0]);
        }
        bad[0].clone()
    }

    fn raw(name: &str, arguments: &Value) -> String {
        grammar::render(name, arguments)
    }

    #[test]
    fn a_send_lifts_its_routing_names_and_keeps_the_payload_whole() {
        let c = one(&send_routed(
            &json!({"target_id": "kernel_state", "title": "t"}),
            &json!({"type": "reflect", "title": "x"}),
        ));
        assert_eq!(
            c.arguments,
            json!({"target_id": "kernel_state", "title": "t", "payload": {"type": "reflect", "title": "x"}})
        );
    }

    #[test]
    fn file_text_is_an_escaped_string_inside_the_json() {
        let body = "a \"q\" } {\"name\":\"done\"} <b>\nline2".to_string();
        let c = one(&send_text("f", &json!({"type": "write", "bytes": body})));
        assert_eq!(c.arguments["payload"]["bytes"], body);
    }

    #[test]
    fn values_keep_the_json_type_written() {
        let c = one(&send_text(
            "notes",
            &json!({"type": "patch", "edits": [{"path": "hello.py", "hunks": 2}], "ids": [12, 15], "checkpoint": true}),
        ));
        assert_eq!(
            c.arguments["payload"]["edits"],
            json!([{"path": "hello.py", "hunks": 2}])
        );
        assert_eq!(c.arguments["payload"]["ids"], json!([12, 15]));
        assert_eq!(c.arguments["payload"]["checkpoint"], json!(true));
    }

    #[test]
    fn recipients_are_their_text() {
        let c = one(&send_routed(
            &json!({"to": "42"}),
            &json!({"type": "reflect"}),
        ));
        assert_eq!(c.arguments["to"], json!(["42"]));
        assert!(c.arguments.get("target_id").is_none());
        refused(
            &send_routed(&json!({"to": []}), &json!({"type": "reflect"})),
            &["a send names its target"],
        );
    }

    #[test]
    fn done_is_a_control_call() {
        let c = one(&done_text());
        assert_eq!((c.name.as_str(), c.arguments), ("done", json!({})));
    }

    #[test]
    fn a_cut_call_a_mention_and_a_thought_are_not_calls_and_not_faults() {
        let cut =
            "{\"name\":\"send\",\"arguments\":{\"routing\":{\"target_id\":\"notes\"".to_string();
        assert!(extract_tool_calls(&cut).is_empty() && malformed_faults(&cut).is_empty());
        let text = format!(
            "I will emit `{}` soon. {}",
            done_text(),
            send_text("n", &json!({"type": "reflect"}))
        );
        assert_eq!(
            (
                extract_tool_calls(&text).len(),
                malformed_faults(&text).len()
            ),
            (1, 0)
        );
        // a call inside a think is not extracted; the one after it is
        let t = format!(
            "{}first {}{}then\n{}\n",
            grammar::think_open(),
            send_text("a", &json!({"type": "write"})),
            grammar::think_close(),
            send_text("a", &json!({"type": "patch"}))
        );
        let verbs: Vec<String> = extract_tool_calls(&t)
            .iter()
            .map(|c| c.arguments["payload"]["type"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(verbs, ["patch"]);
    }

    #[test]
    fn nothing_is_repaired_and_the_fault_is_named() {
        refused("{\"name\":\"send\", not json}", &["not JSON"]);
        refused(
            &raw("write", &json!({"x": 1})),
            &["`write` is not a tool", "the tools are send, done"],
        );
        refused(
            &raw("send", &json!({"payload": {"type": "reflect"}})),
            &["a send holds `routing`"],
        );
        refused(
            &raw(
                "send",
                &json!({"routing": {"reply_to": "self"}, "payload": {"type": "reflect"}}),
            ),
            &["a send names its target"],
        );
        refused(
            &raw("send", &json!({"routing": {"oops": 1}, "payload": {}})),
            &["not a routing field"],
        );
        refused(
            &raw("send", &json!({"routing": {"target_id": "n"}, "extra": 1})),
            &["beside `routing`"],
        );
        // two broken calls are two faults, in order
        let two = format!(
            "{}\n{}",
            raw(
                "send",
                &json!({"routing": {"reply_to": "self"}, "payload": {}})
            ),
            raw("nope", &json!({}))
        );
        let faults = malformed_faults(&two);
        assert_eq!(faults.len(), 2);
        assert!(
            faults[0].contains("names its target") && faults[1].contains("`nope` is not a tool")
        );
    }

    #[test]
    fn a_call_renders_to_a_stable_signature() {
        let c = one(&send_text(
            "notes",
            &json!({"type": "read", "path": "a.txt"}),
        ));
        assert_eq!(
            render_call(&c.name, &c.arguments),
            "{\"name\":\"send\",\"arguments\":{\"routing\":{\"target_id\":\"notes\"},\"payload\":{\"type\":\"read\",\"path\":\"a.txt\"}}}"
        );
    }
}
