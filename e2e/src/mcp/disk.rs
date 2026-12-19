//! What a scripted run reads off disk: the memory store's rows, the state folder's
//! records, owner-only dirs, and the small value helpers both scripted runners (the
//! MCP client here, the TUI keyboard in `crate::tui`) share.

use crate::value::same;
use rusqlite::{Connection, OpenFlags};
use serde_json::{Map, Value};
use std::path::Path;

/// A scenario value that differs by OS: a map with exactly the keys `posix` and `nt`
/// is this OS's value; any other value is itself.
#[must_use]
pub fn for_os(v: &Value) -> Value {
    match v {
        Value::Object(m) if m.len() == 2 && m.contains_key("posix") && m.contains_key("nt") => {
            m[if cfg!(windows) { "nt" } else { "posix" }].clone()
        }
        other => other.clone(),
    }
}

/// `{name}` in a step's strings, replaced by the run's `vars`, each this OS's. A
/// string that is exactly `{name}` becomes the value itself (a list stays a list).
#[must_use]
pub fn with_vars(value: &Value, vars: &Map<String, Value>) -> Value {
    match value {
        Value::String(s) => {
            let mut s = s.clone();
            for (k, v) in vars {
                let tag = format!("{{{k}}}");
                if s == tag {
                    return for_os(v);
                }
                s = s.replace(&tag, &text_of(&for_os(v)));
            }
            Value::String(s)
        }
        Value::Array(a) => Value::Array(a.iter().map(|x| with_vars(x, vars)).collect()),
        Value::Object(m) => Value::Object(
            m.iter()
                .map(|(k, x)| (k.clone(), with_vars(x, vars)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// A value as the text a substitution puts in (`str(value)`): a string bare.
#[must_use]
pub fn text_of(v: &Value) -> String {
    v.as_str().map_or_else(|| v.to_string(), str::to_string)
}

/// The value at the dotted `path` of nested maps, or `None`.
#[must_use]
pub fn dig<'a>(obj: &'a Value, path: &str) -> Option<&'a Value> {
    let mut cur = obj;
    for part in path.split('.') {
        cur = cur.as_object()?.get(part)?;
    }
    Some(cur)
}

/// `item in container` — a map's key or a list's element.
#[must_use]
pub fn holds(container: &Value, item: &Value) -> bool {
    match container {
        Value::Object(m) => item.as_str().is_some_and(|k| m.contains_key(k)),
        Value::Array(a) => a.iter().any(|x| same(x, item)),
        _ => false,
    }
}

/// `sorted(container)` for a map (its keys) or a list of strings.
#[must_use]
pub fn sorted_names(container: &Value) -> Vec<String> {
    let mut v: Vec<String> = match container {
        Value::Object(m) => m.keys().cloned().collect(),
        Value::Array(a) => a.iter().map(text_of).collect(),
        _ => Vec::new(),
    };
    v.sort();
    v
}

/// The store's `memory.db` opened read-only; `Ok(None)` when there is no file (nothing
/// written yet), an error when there is one that cannot be read.
fn open_ro(store: &Path) -> crate::Result<Option<Connection>> {
    let f = store.join("memory.db");
    if !f.exists() {
        return Ok(None);
    }
    Ok(Some(Connection::open_with_flags(
        f,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
    )?))
}

/// The KERNEL'S execution rows (`call` / `settle` / `task` / `flush`) in `memory.db`.
/// The kernel's own store is RAM: the file holds AI rows only, so this must be 0.
///
/// # Errors
/// A `memory.db` that cannot be read: the check fails, it does not count 0.
pub fn kernel_rows_on_disk(store: &Path) -> crate::Result<i64> {
    let Some(db) = open_ro(store)? else {
        return Ok(0);
    };
    Ok(db.query_row(
        "SELECT COUNT(*) FROM rows WHERE json_extract(doc, '$.kind') IN ('call', 'settle', 'task', 'flush')",
        [],
        |r| r.get(0),
    )?)
}

/// Every row in the memory store's file, oldest id first. A row the store keeps
/// under an agent's own key gets that agent as `agent`.
///
/// # Errors
/// A `memory.db` that cannot be read.
pub fn store_rows(store: &Path) -> crate::Result<Vec<Value>> {
    let Some(db) = open_ro(store)? else {
        return Ok(Vec::new());
    };
    let mut st = db.prepare("SELECT owner, doc FROM rows")?;
    let it = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    let mut out: Vec<Value> = Vec::new();
    for pair in it {
        let (owner, doc) = pair?;
        if let Value::Object(mut m) = serde_json::from_str::<Value>(&doc)? {
            let agent = owner
                .split_once('|')
                .map_or(owner.as_str(), |(_, a)| a)
                .to_string();
            m.entry("agent").or_insert(Value::String(agent));
            out.push(Value::Object(m));
        }
    }
    out.sort_by(|a, b| {
        let k = |v: &Value| v["id"].as_f64().unwrap_or(0.0);
        k(a).partial_cmp(&k(b)).unwrap_or(std::cmp::Ordering::Equal)
    });
    Ok(out)
}

/// The AI store's rows between two timestamps (`doc.ts`): their count, by kind, the busiest
/// calls and the settle outcomes (E65's load report).
///
/// # Errors
/// A `memory.db` that cannot be read.
pub fn row_stats(store: &Path, after_ts: f64, before_ts: f64) -> crate::Result<Value> {
    let Some(db) = open_ro(store)? else {
        return Err(format!("row_stats: no store at {}", store.display()).into());
    };
    let w = "json_extract(doc,'$.ts') BETWEEN ?1 AND ?2";
    let txt = |v: Option<String>| v.unwrap_or_else(|| "None".to_string());
    let rows: i64 = db.query_row(
        &format!("select count(*) from rows where {w}"),
        [after_ts, before_ts],
        |r| r.get(0),
    )?;
    let mut by_kind = Vec::new();
    let mut st = db.prepare(&format!("select json_extract(doc,'$.kind'), count(*) from rows where {w} group by 1 order by 2 desc"))?;
    for r in st.query_map([after_ts, before_ts], |r| {
        Ok((r.get::<_, Option<String>>(0)?, r.get::<_, i64>(1)?))
    })? {
        let (k, c) = r?;
        by_kind.push(serde_json::json!([k, c]));
    }
    let mut top_calls = Vec::new();
    let mut st = db.prepare(&format!(
        "select json_extract(doc,'$.agent') a, json_extract(doc,'$.verb') v, count(*) c from rows where {w} and json_extract(doc,'$.kind')='call' group by 1,2 order by 3 desc limit 12"
    ))?;
    for r in st.query_map([after_ts, before_ts], |r| {
        Ok((
            r.get::<_, Option<String>>(0)?,
            r.get::<_, Option<String>>(1)?,
            r.get::<_, i64>(2)?,
        ))
    })? {
        let (a, v, c) = r?;
        top_calls.push(format!("{} {}: {c}", txt(a), txt(v)));
    }
    let mut top_settled = Vec::new();
    let mut st = db.prepare(&format!(
        "select json_extract(doc,'$.settled'), count(*) from rows where {w} and json_extract(doc,'$.kind')='settle' group by 1 order by 2 desc limit 6"
    ))?;
    for r in st.query_map([after_ts, before_ts], |r| {
        Ok((
            r.get::<_, Option<rusqlite::types::Value>>(0)?,
            r.get::<_, i64>(1)?,
        ))
    })? {
        let (x, c) = r?;
        let x = match x {
            Some(rusqlite::types::Value::Integer(i)) => i.to_string(),
            Some(rusqlite::types::Value::Real(f)) => f.to_string(),
            Some(rusqlite::types::Value::Text(t)) => t,
            _ => "None".to_string(),
        };
        top_settled.push(format!("{x}: {c}"));
    }
    Ok(
        serde_json::json!({"rows": rows, "by_kind": by_kind, "top_calls": top_calls, "top_settled": top_settled}),
    )
}

/// Rows in the store, of `agent` when one is named.
///
/// # Errors
/// A `memory.db` that cannot be read.
pub fn row_count(store: &Path, agent: Option<&str>) -> crate::Result<usize> {
    Ok(store_rows(store)?
        .iter()
        .filter(|r| agent.is_none_or(|a| r["agent"] == a))
        .count())
}

/// Every row's document in the memory store, joined — for text checks.
///
/// # Errors
/// A `memory.db` that cannot be read.
pub fn rows_text(store: &Path) -> crate::Result<String> {
    let Some(db) = open_ro(store)? else {
        return Ok(String::new());
    };
    let mut st = db.prepare("SELECT doc FROM rows")?;
    let docs = st
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(docs.join("\n"))
}

/// Every dotted key in `want` equals the row's value there.
#[must_use]
pub fn row_has(row: &Value, want: &Value) -> bool {
    let Some(want) = want.as_object() else {
        return false;
    };
    want.iter().all(|(key, v)| {
        let mut cur = row.clone();
        for part in key.split('.') {
            cur = cur
                .as_object()
                .and_then(|m| m.get(part))
                .cloned()
                .unwrap_or(Value::Null);
        }
        same(&cur, v)
    })
}

/// A YAML file as a JSON value (`{}` for an empty one), read as another process may
/// be replacing it (a kernel's atomic save): a missing file is an error.
///
/// # Errors
/// An unreadable file or YAML that does not parse.
pub fn read_yaml(f: &Path) -> crate::Result<Value> {
    let text = std::fs::read_to_string(f)?;
    let v: Value = serde_yaml::from_str(&text).map_err(|e| format!("{}: {e}", f.display()))?;
    Ok(if v.is_null() {
        Value::Object(Map::new())
    } else {
        v
    })
}

/// The last `n` characters of `s` (`s[-n:]`).
#[must_use]
pub fn tail(s: &str, n: usize) -> String {
    let c: Vec<char> = s.chars().collect();
    c[c.len().saturating_sub(n)..].iter().collect()
}

/// A scenario file as JSON.
///
/// # Errors
/// An unreadable file or YAML that does not parse.
pub fn load_scenario(dir: &Path) -> crate::Result<Value> {
    read_yaml(&dir.join("scenario.yaml"))
}

#[cfg(test)]
mod row_stats_tests {
    use super::*;

    #[test]
    fn rows_are_counted_and_grouped_between_two_timestamps() {
        let d = crate::oslayer::mkdtemp("e2e-unit-rowstats-").unwrap();
        let f = d.join("memory.db");
        let db = Connection::open(&f).unwrap();
        db.execute("create table rows (owner text, doc text)", [])
            .unwrap();
        for doc in [
            r#"{"ts": 5, "kind": "call", "agent": "a", "verb": "go"}"#,
            r#"{"ts": 6, "kind": "call", "agent": "a", "verb": "go"}"#,
            r#"{"ts": 7, "kind": "settle", "settled": "ok"}"#,
            r#"{"ts": 99, "kind": "call", "agent": "z", "verb": "late"}"#,
        ] {
            db.execute("insert into rows values ('o', ?1)", [doc])
                .unwrap();
        }
        drop(db);
        let v = row_stats(&d, 0.0, 10.0).unwrap();
        assert_eq!(v["rows"], 3);
        assert_eq!(
            v["by_kind"],
            serde_json::json!([["call", 2], ["settle", 1]])
        );
        assert_eq!(v["top_calls"], serde_json::json!(["a go: 2"]));
        assert_eq!(v["top_settled"], serde_json::json!(["ok: 1"]));
        assert!(row_stats(&d.join("nodir"), 0.0, 1.0).is_err());
        let _ = std::fs::remove_dir_all(d);
    }
}
