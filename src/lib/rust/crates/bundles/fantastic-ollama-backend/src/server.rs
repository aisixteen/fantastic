//! A record that leaves `model` out has it READ FROM THE SERVER.
//!
//! Before `complete`, the verb that runs a pass, an absent `model` is read from
//! the server the record's `endpoint` names — the ONE model `GET {endpoint}/api/tags`
//! lists — and WRITTEN BACK to the record, so reflect shows it and it is not read
//! again until the field is cleared (`null`). A server listing several names them and
//! the record must pick one. A model set on the record is used as set.
//!
//! Only the model: the window ollama loads a model with is the
//! request's `num_ctx`, else the Modelfile's, else the server's default — and that
//! default is not in the API, so nothing about the window is read.

use fantastic_ai::credentials::KeySource;
use fantastic_ai::helpers;
use fantastic_kernel::refusal::{refusal, with, BAD_ARG, TRANSPORT_ERROR, UNAUTHORIZED};
use fantastic_kernel::{AgentId, Kernel};
use serde_json::{json, Map, Value};
use std::sync::Arc;
use std::time::Duration;

/// Seconds to reach the server.
pub const CONNECT_TIMEOUT: f64 = 5.0;
/// Seconds to wait on the model list.
pub const READ_TIMEOUT: f64 = 30.0;

/// The ONE model a `/api/tags` body lists.
///
/// # Errors
/// A body that is no model list, or one listing other than exactly one model.
pub fn served_model(body: &str, url: &str) -> Result<String, String> {
    let models = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v.get("models").and_then(Value::as_array).cloned())
        .ok_or_else(|| crate::REFUSALS.render("not_a_model_list", &[("url", url)]))?;
    let names: Vec<Value> = models
        .iter()
        .filter(|m| m.is_object())
        .map(|m| m.get("name").cloned().unwrap_or(Value::Null))
        .collect();
    match names.as_slice() {
        [Value::String(n)] if !n.is_empty() => Ok(n.clone()),
        _ => {
            let served = names
                .iter()
                .map(fantastic_ai::helpers::shown)
                .collect::<Vec<_>>()
                .join(", ");
            let served = if served.is_empty() {
                "nothing".to_string()
            } else {
                served
            };
            Err(crate::REFUSALS.render("serves", &[("url", url), ("served", &served)]))
        }
    }
}

/// The model the server at `endpoint` serves.
///
/// # Errors
/// The refusal text: unreachable, a non-200 answer, or not exactly one model.
pub async fn read_model(endpoint: &str, key: &dyn KeySource) -> Result<String, String> {
    read_model_at(endpoint, key).await.map_err(|(_, e)| e)
}

/// [`read_model`], with the refusal's reason: the link, a key refused, or the field's own
/// fault.
pub(crate) async fn read_model_at(
    endpoint: &str,
    key: &dyn KeySource,
) -> Result<String, (&'static str, String)> {
    let (url, body) = tags(endpoint, key).await?;
    served_model(&body, &url).map_err(|e| (BAD_ARG, e))
}

/// The names of every model the server at `endpoint` has.
///
/// # Errors
/// The refusal text: unreachable, a non-200 answer, or no model list.
pub async fn models(endpoint: &str, key: &dyn KeySource) -> Result<Vec<String>, String> {
    let (url, body) = tags(endpoint, key).await.map_err(|(_, e)| e)?;
    fantastic_ai::remote_provider::listed_in(&body, "models", "name")
        .ok_or_else(|| crate::REFUSALS.render("not_a_model_list", &[("url", &url)]))
}

/// The server's `/api/tags`: its URL and its body, or the refusal's reason and text.
async fn tags(
    endpoint: &str,
    key: &dyn KeySource,
) -> Result<(String, String), (&'static str, String)> {
    let url = format!("{}/api/tags", endpoint.trim_end_matches('/'));
    let secret = key
        .key(endpoint)
        .await
        .map_err(|e| (UNAUTHORIZED, e.to_string()))?;
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs_f64(CONNECT_TIMEOUT))
        .timeout(Duration::from_secs_f64(READ_TIMEOUT))
        .build()
        .map_err(|e| (BAD_ARG, e.to_string()))?;
    let mut req = client.get(&url);
    if let Some(k) = secret.as_deref().filter(|k| !k.is_empty()) {
        req = req.bearer_auth(k);
    }
    let unreachable = || crate::REFUSALS.render("unreachable", &[("url", &url)]);
    let resp = req
        .send()
        .await
        .map_err(|_| (TRANSPORT_ERROR, unreachable()))?;
    let code = resp.status().as_u16();
    if code != 200 {
        return Err((
            fantastic_ai::provider::read_reason(code),
            crate::REFUSALS.render("http_status", &[("url", &url), ("code", &code.to_string())]),
        ));
    }
    let body = resp
        .text()
        .await
        .map_err(|_| (TRANSPORT_ERROR, unreachable()))?;
    Ok((url, body))
}

/// Read an absent `model` from the server with `key` (read for the record's endpoint
/// before, a step): the record fields to write back (empty when the record names one or
/// there is no endpoint), or the verb's refusal. The write is the caller's step.
///
/// # Errors
/// The refusal, naming `model`.
pub async fn resolve(
    agent_id: &AgentId,
    kernel: &Arc<Kernel>,
    key: &dyn KeySource,
) -> Result<Map<String, Value>, Value> {
    let rec = helpers::agent_meta(agent_id, kernel);
    let endpoint = rec
        .get("endpoint")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    // Nothing to read without an endpoint — the provider names it when it is built.
    if rec.get("model").is_some_and(|m| !m.is_null()) || endpoint.is_empty() {
        return Ok(Map::new());
    }
    match read_model_at(&endpoint, key).await {
        Ok(model) => {
            let mut patch = Map::new();
            patch.insert("model".into(), json!(model));
            Ok(patch)
        }
        Err((reason, e)) => {
            let mut r = refusal(reason, e);
            with(&mut r, "arg", json!("model"));
            Err(r)
        }
    }
}
