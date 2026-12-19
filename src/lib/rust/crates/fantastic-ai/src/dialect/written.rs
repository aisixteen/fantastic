//! TESTS: calls written through a dialect, so no test spells out the literal text of a call
//! form. What a dialect does not recognise is shown by writing it in another dialect.

use super::{by_id, Call};
use serde_json::Value;

/// One call named `name` with `arguments`, written in the dialect `id`.
pub(crate) fn call(id: &str, name: &str, arguments: Value) -> String {
    (by_id(id).render)(&[Call {
        name: name.into(),
        arguments,
    }])
    .expect("the dialect writes the call")
}

/// A `send` to `target` with `payload`, written in the dialect `id`.
pub(crate) fn send(id: &str, target: &str, payload: Value) -> String {
    call(
        id,
        "send",
        serde_json::json!({"routing": {"target_id": target}, "payload": payload}),
    )
}

/// The `done` call, written in the dialect `id`.
pub(crate) fn done(id: &str) -> String {
    call(id, "done", serde_json::json!({}))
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
