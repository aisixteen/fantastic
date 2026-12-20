//! What the record leaves out is READ FROM THE API.
//!
//! `context_window` and `max_tokens` may be left off the provider's record (#632: the
//! request knobs, the output budget among them, are the provider's). Before
//! `complete`, the verb that runs a pass, each one still absent is read from the
//! API's model entry — `GET {models}/{model}`, `{models}` being the endpoint with its
//! `/messages` replaced by `/models`: `context_window` from its `max_input_tokens`,
//! WRITTEN BACK to the provider's record; `max_tokens` from its `max_tokens` (the
//! model's own output maximum), for that pass, and kept in this process for the next
//! pass on the same model. A chat that names a `max_tokens` triggers the read too (#940):
//! its ask is capped by the model's maximum (the API refuses more). There the entry's
//! `max_tokens` is optional: an entry that names none leaves the chat's max standing.

use fantastic_ai::credentials::KeySource;
use fantastic_ai::helpers;
use fantastic_kernel::refusal::{refusal, with, BAD_ARG};
use fantastic_kernel::{AgentId, Kernel};
use serde_json::{json, Map, Value};
use std::sync::Arc;
use std::time::Duration;

/// The fields a record may leave to the API, in the order they are read.
pub const INFERRED: [&str; 2] = ["max_tokens", "context_window"];

/// The verbs that run a pass of the model — the ones the API is read for.
/// Seconds to wait on the model entry.
pub const READ_TIMEOUT: f64 = 30.0;

/// The entry field each inferred field is read from.
fn source(field: &str) -> &'static str {
    if field == "max_tokens" {
        "max_tokens"
    } else {
        "max_input_tokens"
    }
}

/// A field the API did not answer, and what to tell the caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerReadError {
    /// The field.
    pub field: String,
    /// The refusal text.
    pub message: String,
    /// The API's HTTP status, when it answered one (`provider::read_reason`).
    pub status: Option<u16>,
}

fn fail(field: &str, message: String) -> ServerReadError {
    ServerReadError {
        field: field.to_string(),
        message,
        status: None,
    }
}

/// The record's fields left to the API.
#[must_use]
pub fn missing(rec: &Map<String, Value>) -> Vec<&'static str> {
    INFERRED
        .into_iter()
        .filter(|f| rec.get(*f).is_none_or(Value::is_null))
        .collect()
}

/// The output budget a request may carry: `min(ours, the model's own maximum)` (#940).
/// `ours` is the chat's `max_tokens`; `model_max` the `max_tokens` of the model entry,
/// `None` when it is not known (then `ours` stands).
#[must_use]
pub fn capped(ours: i64, model_max: Option<i64>) -> i64 {
    model_max.map_or(ours, |m| ours.min(m))
}

/// The key a model's kept output maximum is stored under: provider, endpoint and model
/// of the record.
#[must_use]
pub fn kept_key(agent_id: &AgentId, rec: &Map<String, Value>) -> String {
    format!(
        "{} {} {}",
        agent_id.as_str(),
        rec.get("endpoint").and_then(Value::as_str).unwrap_or(""),
        rec.get("model").and_then(Value::as_str).unwrap_or(""),
    )
}

/// The model list beside a Messages endpoint; `None` when the endpoint does not end
/// in `/messages`.
#[must_use]
pub fn models_url(endpoint: &str) -> Option<String> {
    endpoint
        .trim_end_matches('/')
        .strip_suffix("/messages")
        .map(|base| format!("{base}/models"))
}

/// The models the key can use: `GET {models_url(endpoint)}?limit=1000`, each entry
/// reduced to `{id, display_name, max_input_tokens, max_tokens}` (null when absent).
///
/// # Errors
/// Text naming the URL and the HTTP code when the API does not answer, or the endpoint
/// when it does not end in `/messages`.
pub async fn list(endpoint: &str, key: &dyn KeySource) -> Result<Vec<Value>, String> {
    let Some(base) = models_url(endpoint) else {
        return Err(crate::REFUSALS.render("no_models_url", &[("endpoint", endpoint)]));
    };
    let url = format!("{base}?limit=1000");
    let secret = key
        .key(endpoint)
        .await
        .map_err(|e| crate::REFUSALS.render("get_failed", &[("url", &url), ("e", &e.to_string())]))?
        .filter(|k| !k.is_empty());
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs_f64(crate::CONNECT_TIMEOUT))
        .timeout(Duration::from_secs_f64(READ_TIMEOUT))
        .build()
        .map_err(|e| {
            crate::REFUSALS.render("get_failed", &[("url", &url), ("e", &e.to_string())])
        })?;
    let mut req = client
        .get(&url)
        .header("anthropic-version", crate::ANTHROPIC_VERSION);
    if let Some(k) = &secret {
        req = req.header("x-api-key", k);
    }
    let unreachable = || crate::REFUSALS.render("unreachable", &[("url", &url)]);
    let resp = req.send().await.map_err(|_| unreachable())?;
    let code = resp.status().as_u16();
    if code != 200 {
        let why = if matches!(code, 401 | 403) {
            crate::REFUSALS.text("wants_key")
        } else {
            ""
        };
        return Err(crate::REFUSALS.render(
            "get_answered_http",
            &[("url", &url), ("code", &code.to_string()), ("why", why)],
        ));
    }
    let body = resp.text().await.map_err(|_| unreachable())?;
    let parsed = serde_json::from_str::<Value>(&body).unwrap_or(Value::Null);
    let Some(data) = parsed.get("data").and_then(Value::as_array).cloned() else {
        return Err(crate::REFUSALS.render("no_data_list", &[("url", &url)]));
    };
    Ok(data
        .into_iter()
        .map(|entry| {
            json!({
                "id": entry.get("id").cloned().unwrap_or(Value::Null),
                "display_name": entry.get("display_name").cloned().unwrap_or(Value::Null),
                "max_input_tokens": entry
                    .get("max_input_tokens")
                    .cloned()
                    .unwrap_or(Value::Null),
                "max_tokens": entry.get("max_tokens").cloned().unwrap_or(Value::Null),
            })
        })
        .collect())
}

/// The values for the record's absent fields.
///
/// # Errors
/// [`ServerReadError`] naming the first field it could not read.
pub async fn read(
    rec: &Map<String, Value>,
    key: &dyn KeySource,
) -> Result<Map<String, Value>, ServerReadError> {
    read_with(rec, key, false).await
}

/// [`read`]; with `max_optional`, an entry that names no `max_tokens` leaves it out of the
/// answer instead of failing it (the chat names its own max, #940: the entry only caps it).
async fn read_with(
    rec: &Map<String, Value>,
    key: &dyn KeySource,
    max_optional: bool,
) -> Result<Map<String, Value>, ServerReadError> {
    let want = missing(rec);
    let first = want.first().copied().unwrap_or("max_tokens");
    let endpoint = rec
        .get("endpoint")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim_end_matches('/')
        .to_string();
    let Some(base) = models_url(&endpoint) else {
        return Err(fail(
            first,
            crate::REFUSALS.render(
                "field_no_models_url",
                &[("first", first), ("endpoint", &endpoint)],
            ),
        ));
    };
    let model = rec.get("model").and_then(Value::as_str).unwrap_or("");
    let url = format!("{base}/{model}");
    let secret = key
        .key(&endpoint)
        .await
        .map_err(|e| fail(first, e.to_string()))?
        .filter(|k| !k.is_empty());
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs_f64(crate::CONNECT_TIMEOUT))
        .timeout(Duration::from_secs_f64(READ_TIMEOUT))
        .build()
        .map_err(|e| fail(first, e.to_string()))?;
    let mut req = client
        .get(&url)
        .header("anthropic-version", crate::ANTHROPIC_VERSION);
    if let Some(k) = &secret {
        req = req.header("x-api-key", k);
    }
    let unreachable = || {
        fail(
            first,
            crate::REFUSALS.render("field_unreachable", &[("first", first), ("url", &url)]),
        )
    };
    let resp = req.send().await.map_err(|_| unreachable())?;
    let code = resp.status().as_u16();
    if code != 200 {
        let why = if matches!(code, 401 | 403) {
            crate::REFUSALS.text("wants_key")
        } else {
            ""
        };
        return Err(ServerReadError {
            status: Some(code),
            ..fail(
                first,
                crate::REFUSALS.render(
                    "field_answered_http",
                    &[
                        ("first", first),
                        ("url", &url),
                        ("code", &code.to_string()),
                        ("why", why),
                    ],
                ),
            )
        });
    }
    let body = resp.text().await.map_err(|_| unreachable())?;
    let entry = serde_json::from_str::<Value>(&body).unwrap_or(Value::Null);
    let mut out = Map::new();
    for f in want {
        let src = source(f);
        match entry.get(src).and_then(Value::as_i64).filter(|n| *n >= 1) {
            Some(n) if !entry[src].is_boolean() => {
                out.insert(f.to_string(), json!(n));
            }
            _ if f == "max_tokens" && max_optional => {}
            _ => {
                return Err(fail(
                    f,
                    crate::REFUSALS.render("names_no", &[("f", f), ("url", &url), ("src", src)]),
                ));
            }
        }
    }
    Ok(out)
}

/// Read what a pass leaves to the API: the record's absent `context_window`, to be
/// written back (the caller's step), and the pass's output budget: the model entry's own
/// maximum when the record names no `max_tokens` (`chat_max`); when it names one, that ask
/// capped by the entry's maximum (#940), the entry's `max_tokens` being optional then.
/// `Ok` carries that budget (`None`: no chat max, and nothing to read it from) and the
/// fields to write (empty: none); `Err` is the verb's refusal. A read that fails leaves
/// the chat's max standing when nothing else is left to read.
///
/// The record's `max_tokens` is a positive int: its write refuses less than 1, so `capped`
/// never sees a non-positive ask.
///
/// `key`: the key read for the record's endpoint (a step before, #795).
///
/// # Errors
/// The refusal, naming the field the API did not answer.
pub async fn resolve(
    agent_id: &AgentId,
    kernel: &Arc<Kernel>,
    model: Option<String>,
    chat_max: Option<i64>,
    key: &dyn KeySource,
) -> Result<(Option<i64>, Map<String, Value>), Value> {
    // the model of the pass (a provider's record names none: the chat's, else its default)
    let mut rec = helpers::agent_meta(agent_id, kernel);
    if let Some(m) = model {
        rec.insert("model".into(), json!(m));
    }
    // the record's own `max_tokens` is the ask (`chat_max`, #632), read apart
    rec.remove("max_tokens");
    let kept_key = kept_key(agent_id, &rec);
    let kept = crate::shared(kernel)
        .budgets
        .lock()
        .expect("budgets poisoned")
        .get(&kept_key)
        .copied();
    if chat_max.is_none() {
        if let Some(n) = kept {
            rec.insert("max_tokens".into(), json!(n));
        }
    }
    let pass_max = rec.get("max_tokens").and_then(Value::as_i64);
    let named = |k: &str| {
        rec.get(k)
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty())
    };
    let context_known = !missing(&rec).contains(&"context_window");
    // the chat's own ask is capped by the model's maximum (#940): the API refuses more.
    // The maximum kept from an earlier read needs no new one.
    if let (Some(c), Some(k)) = (chat_max, kept) {
        if context_known {
            return Ok((Some(capped(c, Some(k))), Map::new()));
        }
    }
    // nothing to read, or nothing to read it with — the provider names a missing
    // `model` / `endpoint` when it is built
    if !named("model") || !named("endpoint") || (chat_max.is_none() && missing(&rec).is_empty()) {
        return Ok((pass_max, Map::new()));
    }
    // the model entry is read for its `max_tokens` too, though the chat names one
    let mut probe = rec.clone();
    if chat_max.is_some() {
        probe.remove("max_tokens");
    }
    let mut values = match read_with(&probe, key, chat_max.is_some()).await {
        Ok(v) => v,
        Err(e) => {
            // the cap is a failsafe: when the API does not answer and nothing else is
            // left to it, the chat's own max stands
            if chat_max.is_some() && context_known {
                return Ok((chat_max, Map::new()));
            }
            // a key the store refuses is permanent too: no retry mends it
            let reason = if e.field == "credentials" {
                fantastic_kernel::refusal::UNAUTHORIZED
            } else {
                fantastic_ai::provider::read_reason(e.status)
            };
            let mut r = refusal(reason, e.message);
            with(&mut r, "arg", json!(e.field));
            return Err(r);
        }
    };
    if let Some(bad) = crate::validate(&values, &rec) {
        let first = values.keys().next().cloned().unwrap_or_default();
        let mut r = refusal(
            BAD_ARG,
            crate::REFUSALS.render("values_do_not_fit", &[("bad", &bad)]),
        );
        with(&mut r, "arg", json!(first));
        return Err(r);
    }
    let read_max = values.remove("max_tokens").and_then(|v| v.as_i64());
    if let Some(n) = read_max {
        crate::shared(kernel)
            .budgets
            .lock()
            .expect("budgets poisoned")
            .insert(kept_key, n);
    }
    let budget = match chat_max {
        Some(c) => Some(capped(c, read_max)),
        None => read_max.or(pass_max),
    };
    Ok((budget, values))
}
