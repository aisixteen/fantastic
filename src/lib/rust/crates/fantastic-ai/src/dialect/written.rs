//! TESTS: calls written through a dialect, so no test spells out the literal text of a call
//! form. What a dialect does not recognise is shown by writing it in another dialect.

use super::{by_id, Call, Dialect, Say, What};
use crate::grammar::Grammar;
use serde_json::Value;

/// `calls` written in the dialect `d`.
pub(crate) fn calls_in(d: &Dialect, calls: &[Call]) -> Result<String, String> {
    d.write(Say::Calls(calls))
}

/// A dialect named `id` that writes calls as `calls` does and reads none.
pub(crate) fn writer(
    id: &'static str,
    calls: impl Fn(&[Call]) -> Result<String, String> + Send + Sync + 'static,
) -> &'static Dialect {
    Box::leak(Box::new(Dialect {
        id,
        calls: Box::new(calls),
        reader: super::Reader::Blocks(super::parts::Blocks {
            openers: Vec::new(),
            closers: Vec::new(),
            ahead: String::new(),
            block: Box::new(|_| Vec::new()),
        }),
        ..super::xml::xml_dialect(crate::grammar::Grammar::shipped())
    }))
}

/// Where the call blocks of `text` start in the dialect `d`.
pub(crate) fn starts_in(d: &Dialect, text: &str) -> Vec<usize> {
    d.read(text)
        .iter()
        .filter(|p| matches!(p.what, What::Calls(_) | What::Fault(..) | What::Open(..)))
        .map(|p| p.start)
        .collect()
}

/// The arguments `v` as the dialect `id` says them: each as text where its form does not
/// mark its type ([`super::Holds`]).
pub(crate) fn said(id: &str, v: &Value) -> Value {
    use super::Holds;
    let d = by_id(id);
    // a value inside a form that marks no scalar; elements do not mark what is empty either
    fn texts(v: &Value, empties: bool) -> Value {
        match v {
            Value::Object(m) if empties || !m.is_empty() => m
                .iter()
                .map(|(k, v)| (k.clone(), texts(v, empties)))
                .collect(),
            Value::Array(a) if empties || !a.is_empty() => {
                a.iter().map(|v| texts(v, empties)).collect()
            }
            Value::Object(_) | Value::Array(_) => Value::String(String::new()),
            Value::Null | Value::String(_) => v.clone(),
            other => Value::String(other.to_string()),
        }
    }
    let Value::Object(m) = v else {
        return v.clone();
    };
    // a `send`'s verb and arguments stand in one JSON object there, their types marked
    if d.holds == Holds::Texts && m.contains_key(d.grammar.key("routing")) {
        return v.clone();
    }
    m.iter()
        .map(|(k, v)| {
            let said = match (d.holds, v) {
                (Holds::Json, _) => v.clone(),
                (Holds::Texts, Value::String(_)) => v.clone(),
                (Holds::Texts, v) => Value::String(v.to_string()),
                (holds, v) => texts(v, holds == Holds::Notation),
            };
            (k.clone(), said)
        })
        .collect()
}

/// `calls` as the dialect `id` says them ([`said`]).
pub(crate) fn calls_said(id: &str, calls: &[Call]) -> Vec<Call> {
    calls
        .iter()
        .map(|c| Call {
            name: c.name.clone(),
            arguments: said(id, &c.arguments),
        })
        .collect()
}

/// `text` read by the dialect `d`: its text and thinking, and its calls; the first call
/// that does not read is its fault.
pub(crate) fn read_in(d: &Dialect, text: &str) -> Result<(String, Vec<Call>), String> {
    let (mut prose, mut calls) = (String::new(), Vec::new());
    for p in d.read(text) {
        match p.what {
            What::Calls(c) => calls.extend(c),
            What::Fault(why, _) | What::Open(why, _) => return Err(why),
            _ => prose.push_str(&text[p.start..p.end]),
        }
    }
    Ok((prose, calls))
}

/// One call named `name` with `arguments`, written in the dialect `id`.
pub(crate) fn call(id: &str, name: &str, arguments: Value) -> String {
    calls_in(
        by_id(id),
        &[Call {
            name: name.into(),
            arguments,
        }],
    )
    .expect("the dialect writes the call")
}

/// A `send` of `payload` to `target`, written in the dialect `id`.
pub(crate) fn send(id: &str, target: &str, payload: Value) -> String {
    let c = send_call(serde_json::json!({"target_id": target}), &payload);
    call(id, &c.name, c.arguments)
}

/// The `send` of `payload` along `routing`, as our JSON.
pub(crate) fn send_call(routing: Value, payload: &Value) -> Call {
    Call::send(Grammar::shipped(), routing, payload)
}

/// The `done` call, written in the dialect `id`.
pub(crate) fn done(id: &str) -> String {
    call(id, "done", serde_json::json!({}))
}

/// A `stop` call, written in the dialect `id`.
pub(crate) fn stop(id: &str) -> String {
    call(id, "stop", serde_json::json!({"reason": "impossible"}))
}

/// The opening of a call of the dialect `id` that stops at the end of its first line: a
/// call begun and never finished.
pub(crate) fn opener(id: &str) -> String {
    let whole = call(
        id,
        "send",
        serde_json::json!({"routing": {"target_id": "a"}}),
    );
    whole.lines().next().unwrap_or_default().to_string()
}

/// `prose`, then a call in the form of the `xml` dialect begun and never ended: a foreign call
/// to a chat of the default form.
pub(crate) fn begun(prose: &str) -> String {
    format!("{prose}\n{}", opener(super::XML_ID))
}

/// [`begun`] with the prose most tests use.
pub(crate) fn foreign() -> String {
    begun("Sending.")
}

/// What a looping model repeats after [`foreign`]: the closer of a call, never completed.
pub(crate) fn loop_token() -> String {
    format!(
        "\n{}",
        crate::grammar::Grammar::shipped()
            .call_close()
            .trim_end_matches('>')
    )
}

/// The id of a dialect that wraps each call in a block of its own (the `qwen` family's), for
/// a test that needs a native call a chat of another dialect does not read.
pub(crate) const NATIVE_ID: &str = "qwen3";

/// The last line of a call of the dialect `id`: what closes its block.
pub(crate) fn closer(id: &str) -> String {
    let whole = call(
        id,
        "send",
        serde_json::json!({"routing": {"target_id": "a"}}),
    );
    whole.lines().last().unwrap_or_default().to_string()
}

/// One argument of the `xml` form, as the shipped grammar writes it; `value` is the text
/// between its tags (for a test of a value the dialect would never write, such as broken JSON).
pub(crate) fn xml_param(key: &str, value: &str) -> String {
    let g = crate::grammar::Grammar::shipped();
    format!(
        "{}{key}{}{value}{}",
        g.argument_open(),
        g.name_close(),
        g.argument_close()
    )
}

/// A block of the `xml` form naming `tool`, one line per argument of `params`, the values as
/// given.
pub(crate) fn xml_block(tool: &str, params: &[(&str, &str)]) -> String {
    let g = crate::grammar::Grammar::shipped();
    let mut out = format!("{}{tool}{}\n", g.call_open(), g.name_close());
    for (k, v) in params {
        out.push_str(&xml_param(k, v));
        out.push('\n');
    }
    out.push_str(g.call_close());
    out
}

/// The opening of one argument of the `xml` form, up to where its value starts.
pub(crate) fn xml_param_open(key: &str) -> String {
    let g = crate::grammar::Grammar::shipped();
    format!("{}{key}{}", g.argument_open(), g.name_close())
}

/// The first line of a call named `tool` in the `xml` form: its opening line.
pub(crate) fn xml_open_of(tool: &str) -> String {
    let g = crate::grammar::Grammar::shipped();
    format!("{}{tool}{}", g.call_open(), g.name_close())
}
