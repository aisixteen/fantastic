//! THE STARTERS: a program an agent is born from. A record naming `starter` (and the
//! `folder` the program goes in) holds no program yet; at its first boot the agent has the
//! file agent its record names write the starter's files into that folder (a new one,
//! #935: py_agent writes no file itself) and takes the starter's program
//! settings on its own record (`command`, `args`, `verbs`, `renderer`, an ordinary write of
//! its own), then runs it. A starter sets nothing else: never a grant, never the
//! environment.

use std::sync::Arc;

use fantastic_kernel::refusal::{refusal, BAD_ARG, NOT_FOUND, TRANSPORT_ERROR};
use fantastic_kernel::{AgentId, Kernel};
use serde_json::{json, Map, Value};

/// The fields a starter may set on the agent's record.
const SETS: [&str; 4] = ["command", "args", "verbs", "renderer"];

/// A starter's files: each its name and its text.
type Files = &'static [(&'static str, &'static str)];

/// The starters py_agent ships: each its name, its program settings, and its files.
const STARTERS: &[(&str, &str, Files)] = &[(
    "python_agent",
    include_str!("../res/starters/python_agent/record.json"),
    &[
        (
            "agent.py",
            include_str!("../res/starters/python_agent/agent.py"),
        ),
        (
            "renderer.js",
            include_str!("../res/starters/python_agent/renderer.js"),
        ),
        (
            "fantastic_agent.py",
            include_str!("../res/fantastic_agent.py"),
        ),
    ],
)];

/// Starter `name`'s settings and files, or the refusal naming the starters there are.
fn find(name: &str) -> Result<(&'static str, Files), String> {
    STARTERS
        .iter()
        .find(|(n, _, _)| *n == name)
        .map(|(_, r, f)| (*r, *f))
        .ok_or_else(|| {
            crate::TEXTS.render(
                "starter_unknown",
                &[
                    ("name", name),
                    (
                        "starters",
                        &STARTERS
                            .iter()
                            .map(|(n, _, _)| *n)
                            .collect::<Vec<_>>()
                            .join(", "),
                    ),
                ],
            )
        })
}

/// The patch a starter's settings make: only the fields a starter may set ([`SETS`]); a
/// starter carrying any other field (a `can`, an `env`) is refused whole.
fn patch_of(settings: &str) -> Result<Map<String, Value>, String> {
    let fields: Map<String, Value> =
        serde_json::from_str(settings).map_err(|e| format!("starter: {e}"))?;
    if let Some(k) = fields.keys().find(|k| !SETS.contains(&k.as_str())) {
        return Err(crate::TEXTS.render("starter_field", &[("k", k), ("only", &SETS.join(", "))]));
    }
    Ok(fields)
}

/// The verbs of the program `record` is still to be born with: its starter's, while the
/// first boot has not written the program's settings on it. So the agent answers them from
/// its create on, and a call made meanwhile waits for the start as any call does.
pub(crate) fn verbs_to_come(record: &Map<String, Value>) -> Option<Value> {
    if record.contains_key("command") {
        return None;
    }
    let (settings, _) = find(record.get("starter")?.as_str()?).ok()?;
    patch_of(settings).ok()?.remove("verbs")
}

/// Whether the starter `record` is still to be born from draws a view; none when it names no
/// starter or its first boot has written the program's settings already.
pub(crate) fn renders(record: &Map<String, Value>) -> Option<bool> {
    if record.contains_key("command") {
        return None;
    }
    let (settings, _) = find(record.get("starter")?.as_str()?).ok()?;
    Some(patch_of(settings).ok()?.contains_key("renderer"))
}

/// The record a create or an update would leave, born from a starter: the starter is one
/// py_agent ships, its settings hold, and the record names the `folder` it goes in.
pub(crate) fn check(record: &Map<String, Value>) -> Result<(), String> {
    let name = record
        .get("starter")
        .and_then(Value::as_str)
        .ok_or_else(|| crate::TEXTS.text("starter_name").to_string())?;
    patch_of(find(name)?.0)?;
    match record.get("folder").and_then(Value::as_str) {
        Some(f) if !f.is_empty() => crate::places(record).map(|_| ()),
        _ => Err(crate::TEXTS.text("starter_folder").to_string()),
    }
}

/// Write `files` into `folder`, a NEW folder, through the file agent `bridge`: a folder
/// it lists is refused. `Err` is the refusal the start answers.
async fn write_files(
    id: &AgentId,
    kernel: &Arc<Kernel>,
    bridge: &str,
    folder: &str,
    files: &[(&str, &str)],
) -> Result<(), Value> {
    let asked = |verb: &'static str, payload: Value| async move {
        let r = crate::ask(kernel, bridge, payload).await.result;
        if fantastic_kernel::is_refused(&r) {
            return Err(crate::bridge_refused(id, bridge, verb, &r));
        }
        Ok(r)
    };
    let there = crate::ask(kernel, bridge, json!({"type": "list", "path": folder}))
        .await
        .result;
    if !fantastic_kernel::is_refused(&there) {
        let text = crate::TEXTS.render("folder_exists", &[("folder", folder)]);
        return Err(refusal(TRANSPORT_ERROR, format!("{}: {text}", id.as_str())));
    }
    if there.get("reason").and_then(Value::as_str) != Some(NOT_FOUND) {
        return Err(crate::bridge_refused(id, bridge, "list", &there));
    }
    asked("mkdir", json!({"type": "mkdir", "path": folder})).await?;
    let folder = folder.trim_end_matches('/');
    for (f, body) in files {
        asked(
            "write",
            json!({"type": "write", "path": format!("{folder}/{f}"), "bytes": body}),
        )
        .await?;
    }
    Ok(())
}

/// The first boot of an agent born from a starter: its files are written into its
/// `folder` by the file agent its record names, then its settings on its own record.
/// `Err` is the refusal the start answers.
pub(crate) async fn seed(
    id: &AgentId,
    kernel: &Arc<Kernel>,
    record: &Map<String, Value>,
) -> Result<(), Value> {
    let bad = |e: String| refusal(BAD_ARG, format!("{}: {e}", id.as_str()));
    check(record).map_err(bad)?;
    let name = record
        .get("starter")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let (settings, files) = find(name).map_err(bad)?;
    let patch = patch_of(settings).map_err(bad)?;
    let (folder, _, bridge) = crate::places(record).map_err(bad)?;
    write_files(id, kernel, &bridge, &folder, files).await?;
    let mut payload = Map::new();
    payload.insert("type".to_string(), json!("update_agent"));
    payload.insert("id".to_string(), json!(id.as_str()));
    payload.extend(patch);
    let wrote = crate::ask(kernel, "kernel", Value::Object(payload))
        .await
        .result;
    if fantastic_kernel::is_refused(&wrote) {
        return Err(wrote);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_python_starter_sets_its_program_and_nothing_else() {
        let (settings, files) = find("python_agent").unwrap();
        let p = patch_of(settings).unwrap();
        assert_eq!(p["command"], "python3");
        assert_eq!(p["args"], serde_json::json!(["agent.py"]));
        assert!(p["verbs"]["hello"]["doc"].is_string());
        assert_eq!(p["renderer"], "renderer.js");
        let names: Vec<&str> = files.iter().map(|(f, _)| *f).collect();
        assert_eq!(names, ["agent.py", "renderer.js", "fantastic_agent.py"]);
        assert!(find("nope").unwrap_err().contains("python_agent"));
    }

    #[test]
    fn a_starter_carrying_can_or_env_is_refused() {
        let e =
            patch_of(r#"{"command": "python3", "can": {"kernel": {"call": ["create_agent"]}}}"#)
                .unwrap_err();
        assert!(e.contains("`can`"), "{e}");
        assert!(patch_of(r#"{"command": "python3", "env": {"X": "1"}}"#).is_err());
    }

    #[test]
    fn a_starter_names_its_folder_and_both_bridges() {
        let rec = |v: Value| v.as_object().cloned().unwrap();
        let full = serde_json::json!({"starter": "python_agent", "folder": "x",
            "exec_bridge_id": "e", "file_bridge_id": "f"});
        assert!(check(&rec(full.clone())).is_ok());
        for (field, said) in [
            ("folder", "folder"),
            ("exec_bridge_id", "exec_bridge_id"),
            ("file_bridge_id", "file_bridge_id"),
        ] {
            let mut r = rec(full.clone());
            r.remove(field);
            let e = check(&r).unwrap_err();
            assert!(e.starts_with(said), "{field}: {e}");
        }
        let mut r = rec(full);
        r.insert("starter".into(), serde_json::json!("nope"));
        assert!(check(&r).is_err());
    }
}
