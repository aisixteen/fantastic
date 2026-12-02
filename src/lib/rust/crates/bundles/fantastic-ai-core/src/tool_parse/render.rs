//! The two renderers — and they are TWO, deliberately.
//!
//! [`render_call`] writes a [`Call`] as our form's text (`<call>{json}</call>`, the
//! default dialect's `render`), so a stored row and a test fixture cannot drift from what
//! [`crate::tool_parse::calls_of`] reads.
//!
//! [`render_reply`] writes a REPLY to the model: JSON, one compact value, in our form. A
//! scalar reply is its text.

use serde_json::Value;

use crate::dialect::Call;

/// A call as our form's text: `<call>{"name": …, "arguments": …}</call>`.
#[must_use]
pub fn render_call(call: &Call) -> String {
    crate::dialect::render_one(call)
}

/// A reply to the model: an object or a list as compact JSON (keys in the order the
/// reply has them), a scalar as its text.
#[must_use]
pub fn render_reply(value: &Value) -> String {
    match value {
        Value::Object(_) | Value::Array(_) => value.to_string(),
        other => flat_text(other),
    }
}

/// One scalar as the text the model reads — python `_reply_text`: `None` is empty, a
/// bool is lower-case `true`/`false`, and everything else is `str(v)` (a float is
/// python's repr: `1e-05`, `1e+16`, `inf`, `nan`).
fn flat_text(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::Bool(b) => (if *b { "true" } else { "false" }).to_string(),
        other => crate::helpers::shown(other),
    }
}
