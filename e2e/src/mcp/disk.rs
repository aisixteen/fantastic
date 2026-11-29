//! What a scripted run reads off disk: the memory store's rows, the state folder's
//! records, owner-only dirs, and the small value helpers both scripted runners (the
//! MCP client here, the TUI keyboard in `crate::tui`) share.

use crate::value::same;
use rusqlite::{Connection, OpenFlags};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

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
        Value::Object(m) => Value::Object(m.iter().map(|(k, x)| (k.clone(), with_vars(x, vars))).collect()),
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
    Ok(Some(Connection::open_with_flags(f, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI)?))
}

/// The KERNEL'S execution rows (`call` / `settle` / `task` / `flush`) in `memory.db`.
/// The kernel's own store is RAM: the file holds AI rows only, so this must be 0.
///
/// # Errors
/// A `memory.db` that cannot be read: the check fails, it does not count 0.
pub fn kernel_rows_on_disk(store: &Path) -> crate::Result<i64> {
    let Some(db) = open_ro(store)? else { return Ok(0) };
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
    let Some(db) = open_ro(store)? else { return Ok(Vec::new()) };
    let mut st = db.prepare("SELECT owner, doc FROM rows")?;
    let it = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    let mut out: Vec<Value> = Vec::new();
    for pair in it {
        let (owner, doc) = pair?;
        if let Value::Object(mut m) = serde_json::from_str::<Value>(&doc)? {
            let agent = owner.split_once('|').map_or(owner.as_str(), |(_, a)| a).to_string();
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

/// Rows in the store, of `agent` when one is named.
///
/// # Errors
/// A `memory.db` that cannot be read.
pub fn row_count(store: &Path, agent: Option<&str>) -> crate::Result<usize> {
    Ok(store_rows(store)?.iter().filter(|r| agent.is_none_or(|a| r["agent"] == a)).count())
}

/// Every row's document in the memory store, joined — for text checks.
///
/// # Errors
/// A `memory.db` that cannot be read.
pub fn rows_text(store: &Path) -> crate::Result<String> {
    let Some(db) = open_ro(store)? else { return Ok(String::new()) };
    let mut st = db.prepare("SELECT doc FROM rows")?;
    let docs = st.query_map([], |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
    Ok(docs.join("\n"))
}

/// Every dotted key in `want` equals the row's value there.
#[must_use]
pub fn row_has(row: &Value, want: &Value) -> bool {
    let Some(want) = want.as_object() else { return false };
    want.iter().all(|(key, v)| {
        let mut cur = row.clone();
        for part in key.split('.') {
            cur = cur.as_object().and_then(|m| m.get(part)).cloned().unwrap_or(Value::Null);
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
    Ok(if v.is_null() { Value::Object(Map::new()) } else { v })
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

/// Every file under `dir` (recursive), sorted.
#[must_use]
pub fn files_under(dir: &Path) -> Vec<PathBuf> {
    crate::oslayer::walk(dir).into_iter().filter(|p| p.is_file()).collect()
}
