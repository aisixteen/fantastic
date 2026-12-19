//! THE MEMORY STORE, REACHED OVER THE WIRE.
//!
//! The kernel keeps no conversation: an AI agent's rows live in the MEMORY STORE its
//! record names (`memory_store_id`), the `ram_store` every e2e kernel carries
//! ([`crate::stores::MEMORY`]). A caller reads and appends only under its OWN key, so
//! the harness reads another agent's rows from the store's `dump` (the whole tables)
//! as the leg the store is a child of — through the store's own verbs, never around
//! them. A `ram_store` dies with its process: a restart test carries the tables across
//! with `dump` before the stop and `inject` after.

use crate::host::HostKernel;
use crate::stores::MEMORY;
use crate::Result;
use serde_json::{json, Map, Value};

/// Rows in an agent's store that are not conversation.
pub const BOOKKEEPING: [&str; 1] = ["view"];

/// The store verbs an AI agent uses on its own store: its conversation + sharing.
#[must_use]
pub fn ai_store_line() -> Value {
    json!({"call": ["*"]})
}

/// One call to the store, an object back (anything else is `{}`).
///
/// # Errors
/// A transport failure.
pub async fn store(k: &HostKernel, payload: Value) -> Result<Value> {
    let r = k.send(MEMORY, payload).await?.data;
    Ok(if r.is_object() { r } else { json!({}) })
}

/// The store's whole tables.
///
/// # Errors
/// A refusal (no `tables` in the answer).
pub async fn dump(k: &HostKernel) -> Result<Value> {
    let r = store(k, json!({"type": "dump"})).await?;
    r.get("tables")
        .cloned()
        .ok_or_else(|| format!("memory dump refused: {r}").into())
}

/// Replace the store's tables.
///
/// # Errors
/// A refusal.
pub async fn inject(k: &HostKernel, tables: Value) -> Result<Value> {
    let r = store(k, json!({"type": "inject", "tables": tables})).await?;
    if r.get("error").is_some_and(crate::value::truthy) {
        return Err(format!("memory inject refused: {r}").into());
    }
    Ok(r)
}

/// A row key is `<guid>|<agent>`.
#[must_use]
pub fn owned_by(owner: &Value, aid: &str) -> bool {
    owner
        .as_str()
        .is_some_and(|o| o.split_once('|').map_or(o, |(_, a)| a) == aid)
}

/// The rows of `aid` in `tables`, oldest first: each WHOLE, a fold's members joined
/// back as its `refs` (they live in the `fold_refs` table), each tagged `agent`.
#[must_use]
pub fn rows_in(tables: &Value, aid: &str, conversation_only: bool) -> Vec<Value> {
    let mut refs: Map<String, Value> = Map::new();
    for fr in tables["fold_refs"].as_array().into_iter().flatten() {
        if owned_by(&fr["owner"], aid) {
            refs.insert(fr["fold"].to_string(), fr["members"].clone());
        }
    }
    let mut rows: Vec<Value> = tables["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|x| owned_by(&x["owner"], aid))
        .map(|x| {
            let mut row = x["row"].clone();
            if let (Some(m), Some(r)) = (row.as_object_mut(), refs.get(&x["row"]["id"].to_string()))
            {
                m.insert("refs".into(), r.clone());
            }
            row
        })
        .collect();
    rows.sort_by_key(|r| r["id"].as_i64().unwrap_or(0));
    if conversation_only {
        rows.retain(|x| !x["kind"].as_str().is_some_and(|k| BOOKKEEPING.contains(&k)));
    }
    for r in &mut rows {
        if let Some(m) = r.as_object_mut() {
            m.insert("agent".into(), json!(aid));
        }
    }
    rows
}

/// Every row of `aid`'s conversation, oldest first.
///
/// # Errors
/// As [`dump`].
pub async fn rows_of(k: &HostKernel, aid: &str, conversation_only: bool) -> Result<Vec<Value>> {
    Ok(rows_in(&dump(k).await?, aid, conversation_only))
}

/// The newest `view` row of `aid` that carries its `ids`.
///
/// # Errors
/// As [`dump`].
pub async fn latest_view(k: &HostKernel, aid: &str) -> Result<Option<Value>> {
    let views: Vec<Value> = rows_of(k, aid, false)
        .await?
        .into_iter()
        .filter(|r| r["kind"] == "view")
        .collect();
    Ok(views.last().filter(|v| v["ids"].is_array()).cloned())
}

/// The create_agent fields an AI agent needs for its memory: the store's id and its
/// own line on it (merged into `can`). The store keeps no list of callers.
#[must_use]
pub fn ai_memory_meta(can: &Map<String, Value>) -> Map<String, Value> {
    let mut can = can.clone();
    can.insert(MEMORY.into(), ai_store_line());
    let mut m = Map::new();
    m.insert("memory_store_id".into(), json!(MEMORY));
    m.insert("can".into(), Value::Object(can));
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tables() -> Value {
        json!({
            "rows": [
                {"owner": "g|ai", "row": {"id": 7, "role": "assistant", "content": "b"}},
                {"owner": "g|other", "row": {"id": 2, "role": "user", "content": "x"}},
                {"owner": "g|ai", "row": {"id": 3, "role": "user", "content": "a"}},
                {"owner": "g|ai", "row": {"id": 9, "kind": "view", "ids": []}},
                {"owner": "g|ai", "row": {"id": 8, "kind": "fold"}},
            ],
            "fold_refs": [{"owner": "g|ai", "fold": 8, "members": [3, 7]},
                          {"owner": "g|other", "fold": 8, "members": [1]}],
        })
    }

    #[test]
    fn rows_are_the_agents_own_oldest_first_with_fold_refs_joined() {
        let rows = rows_in(&tables(), "ai", false);
        assert_eq!(
            rows.iter()
                .map(|r| r["id"].as_i64().unwrap())
                .collect::<Vec<_>>(),
            [3, 7, 8, 9]
        );
        assert_eq!(rows[2]["refs"], json!([3, 7]));
        assert_eq!(rows[0]["agent"], "ai");
        let conv = rows_in(&tables(), "ai", true);
        assert_eq!(
            conv.len(),
            3,
            "the view bookkeeping row is not conversation"
        );
        assert!(
            owned_by(&json!("g|ai"), "ai")
                && !owned_by(&json!("g|ai"), "a")
                && !owned_by(&json!(3), "ai")
        );
        assert!(rows_in(&json!({}), "ai", false).is_empty());
    }

    #[test]
    fn an_ai_holds_its_own_line_on_the_store() {
        let mut can = Map::new();
        can.insert("notes".into(), json!({"call": ["*"]}));
        let m = ai_memory_meta(&can);
        assert_eq!(m["memory_store_id"], "memory");
        assert_eq!(m["can"]["memory"], json!({"call": ["*"]}));
        assert_eq!(m["can"]["notes"], json!({"call": ["*"]}));
    }
}
