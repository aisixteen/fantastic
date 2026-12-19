//! Reading a reply by dotted path, and filling the `$row.<path>` / `$watcher` / `$client`
//! arguments.

use serde_json::{Map, Value};

/// The value at dotted `path` in `root`: an object key, or a number indexing an array.
/// An empty path is `root` itself.
#[must_use]
pub fn value_at<'a>(root: &'a Value, path: &str) -> Option<&'a Value> {
    if path.is_empty() {
        return Some(root);
    }
    path.split('.').try_fold(root, |v, seg| match v {
        Value::Array(a) => a.get(seg.parse::<usize>().ok()?),
        Value::Object(o) => o.get(seg),
        _ => None,
    })
}

/// The text of the value at `path`: a string as it is, a number or bool as written, null or
/// a missing path as empty, anything else as compact JSON.
#[must_use]
pub fn text_at(root: &Value, path: &str) -> String {
    match value_at(root, path) {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(v @ (Value::Number(_) | Value::Bool(_))) => v.to_string(),
        Some(v) => v.to_string(),
    }
}

fn fill(args: &Value, f: &dyn Fn(&str) -> Option<Value>) -> Value {
    match args {
        Value::String(s) => f(s).unwrap_or_else(|| args.clone()),
        Value::Array(a) => Value::Array(a.iter().map(|v| fill(v, f)).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| (k.clone(), fill(v, f)))
                .collect::<Map<_, _>>(),
        ),
        other => other.clone(),
    }
}

/// `args` with every string that is exactly `$row.<path>` replaced by the value at that
/// path in `row` (typed: a number stays a number; a missing path becomes null).
#[must_use]
pub fn fill_row(args: &Value, row: &Value) -> Value {
    fill(args, &|s| {
        s.strip_prefix("$row.")
            .map(|p| value_at(row, p).cloned().unwrap_or(Value::Null))
    })
}

/// `args` with every string that is exactly `$watcher` replaced by `watcher`.
#[must_use]
pub fn fill_watcher(args: &Value, watcher: &str) -> Value {
    fill(args, &|s| (s == "$watcher").then(|| Value::from(watcher)))
}

/// `args` with every string that is exactly `$client` replaced by `client`: the front end's
/// own client id (the one a `send` names, so its parts come back to it).
#[must_use]
pub fn fill_client(args: &Value, client: &str) -> Value {
    fill(args, &|s| (s == "$client").then(|| Value::from(client)))
}
