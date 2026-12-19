//! THE FREE MEMORY / BACKEND / CONNECTOR FIXTURES (#779 wave 2b) — what the probes of
//! `memory/`, `backends/` and `connectors/` share, none of it a model:
//!
//! * [`passes`] — ONE PASS of an AI agent, followed from the wire (`run_pass`);
//! * [`line_fold`] — the line-summary and fold rig of E163 / E164.
//!
//! Every wait has a deadline; nothing here blocks a runtime worker.

pub mod line_fold;
pub mod passes;

use serde_json::{json, Value};
use std::time::Duration;

/// A chat's line on its provider: complete, the token stream (`watch`, gated as a
/// verb) and the image limits (`capabilities`).
#[must_use]
pub fn provider() -> Value {
    crate::lines::call(&["complete", "watch", "capabilities"])
}

/// A key user's line on the credential store.
#[must_use]
pub fn get() -> Value {
    crate::lines::call(&["get"])
}

/// A random-looking token of `n` hex digits (`secrets.token_hex(n / 2)`).
#[must_use]
pub fn token_hex(bytes: usize) -> String {
    crate::mocks::hex(bytes * 2)
}

/// Sleep `ms` milliseconds.
pub async fn sleep_ms(ms: u64) {
    // a plain beat for a caller that names its own reason
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

/// JSON text with `", "` and `": "` separators, non-ASCII
/// kept. A size is measured on this text (a mock reports a prompt a quarter of its characters).
#[must_use]
pub fn py_dumps(v: &Value) -> String {
    let mut out = String::new();
    dump(v, &mut out);
    out
}

fn dump(v: &Value, out: &mut String) {
    match v {
        Value::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                dump(x, out);
            }
            out.push(']');
        }
        Value::Object(m) => {
            out.push('{');
            for (i, (k, x)) in m.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                out.push_str(&Value::String(k.clone()).to_string());
                out.push_str(": ");
                dump(x, out);
            }
            out.push('}');
        }
        other => out.push_str(&other.to_string()),
    }
}

/// `str(v)` for a reply quoted in a note: strings bare, anything else as JSON.
#[must_use]
pub fn text_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// `{k: v}` from pairs — a probe's record body.
#[must_use]
pub fn rec(pairs: &[(&str, Value)]) -> Value {
    let mut m = serde_json::Map::new();
    for (k, v) in pairs {
        m.insert((*k).to_string(), v.clone());
    }
    Value::Object(m)
}

/// An `{"type": …}` ask with fields merged in.
#[must_use]
pub fn ask(kind: &str, fields: &Value) -> Value {
    let mut m = serde_json::Map::new();
    m.insert("type".into(), json!(kind));
    if let Some(f) = fields.as_object() {
        m.extend(f.clone());
    }
    Value::Object(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dumps_spacing_is_comma_and_colon_space() {
        assert_eq!(
            py_dumps(&json!([{"a": 1, "b": [1, 2]}, "é\n"])),
            "[{\"a\": 1, \"b\": [1, 2]}, \"é\\n\"]"
        );
        assert_eq!(py_dumps(&json!({})), "{}");
    }

    #[test]
    fn tokens_differ() {
        assert_eq!(token_hex(4).len(), 8);
        assert!(token_hex(6).chars().all(|c| c.is_ascii_hexdigit()));
    }
}
