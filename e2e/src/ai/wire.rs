//! THE ROOT, REACHED OVER THE WIRE — what a probe's scorer and the AI connector read
//! of a spawned kernel: the leg's own id, the tree's ids, a record, the root's counter.
//!
//! Every read goes through the kernel's own verbs (`reflect`, `ps`), as the `rest` leg
//! the driver arrives as; nothing here reaches around the REST face.

use crate::host::HostKernel;
use crate::lines::is_unknown;
use crate::value::truthy;
use crate::Result;
use serde_json::{json, Value};

/// Where a probe CREATES its agents: every call is the `rest` leg, and a mutation must
/// come from the operand's direct parent — so the leg's own subtree is the test's
/// world.
pub const HOME: &str = "rest";

/// One call whose answer keeps the REFUSAL'S BODY: the REST face answers a refusal as
/// HTTP 400 with the reason in the body, and collapsing that to "HTTP 400" loses the
/// only part worth reading.
///
/// # Errors
/// A transport failure or no settle in time.
pub async fn send(k: &HostKernel, target: &str, payload: Value) -> Result<Value> {
    Ok(keep_body(k.send(target, payload).await?.data))
}

/// `{error: "HTTP 400", body}` → `{error: "HTTP 400: <body>", body}`.
#[must_use]
pub fn keep_body(r: Value) -> Value {
    if let (Some(e), true) = (r["error"].as_str(), truthy(&r["body"])) {
        let body = match &r["body"] {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        let mut r2 = r.clone();
        r2["error"] = json!(format!("{e}: {body}"));
        return r2;
    }
    r
}

/// `aid`'s record from `reflect` (whole inside `rest`'s tree); `{}` on the unknown
/// answer.
///
/// # Errors
/// A transport failure.
pub async fn record(k: &HostKernel, aid: &str) -> Result<Value> {
    let r = k.send(aid, json!({"type": "reflect"})).await?.data;
    Ok(if !r.is_object() || is_unknown(&r, aid) {
        json!({})
    } else {
        r
    })
}

/// Every id of the root's `reflect tree=ids`, following `next`. `rest` holds `reflect`
/// on the root, which covers every agent at `call`.
///
/// # Errors
/// A transport failure.
pub async fn agent_ids(k: &HostKernel) -> Result<Vec<String>> {
    let mut ids = Vec::new();
    let mut after: Option<String> = None;
    loop {
        let mut payload = json!({"type": "reflect", "tree": "ids"});
        if let Some(a) = &after {
            payload["after"] = json!(a);
        }
        let r = k.send("kernel", payload).await?.data;
        let Some(tree) = r["tree"].as_array() else {
            return Ok(ids);
        };
        for x in tree {
            match x {
                Value::String(s) => ids.push(s.clone()),
                Value::Object(_) => {
                    if let Some(id) = x["id"].as_str().filter(|s| !s.is_empty()) {
                        ids.push(id.to_string());
                    }
                }
                _ => {}
            }
        }
        after = r["next"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if after.is_none() {
            return Ok(ids);
        }
    }
}

/// At least the id the kernel mints NEXT: the root record's reserved bound
/// (`next_id`, written by `kernel_start`). Root fields are operator only, so it is read
/// from the state folder (harness-owned, the trust root), not from a `reflect`.
///
/// # Errors
/// An unreadable root record.
pub fn next_id(k: &HostKernel) -> Result<i64> {
    let text = std::fs::read_to_string(k.workdir.join(".fantastic").join("agent.yaml"))?;
    let rec: Value = serde_yaml::from_str(&text)?;
    Ok(rec["next_id"].as_i64().filter(|n| *n != 0).unwrap_or(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_keeps_its_body() {
        let r = keep_body(json!({"error": "HTTP 400", "body": "no agent 'x'"}));
        assert_eq!(r["error"], "HTTP 400: no agent 'x'");
        let plain = json!({"error": "no", "reason": "r"});
        assert_eq!(keep_body(plain.clone()), plain);
        assert_eq!(keep_body(json!({"id": "a"})), json!({"id": "a"}));
    }
}
