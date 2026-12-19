//! THE STARTERS: a program an agent is born from. A record naming `starter` (and the
//! `folder` the program goes in) holds no program yet; at its first boot the agent writes
//! the starter's files into that folder (a new one) and takes the starter's program
//! settings on its own record (`command`, `args`, `verbs`, `renderer`, an ordinary write of
//! its own), then runs it. A starter sets nothing else: never a grant, never the
//! environment.

use std::path::Path;
use std::sync::Arc;

use fantastic_kernel::refusal::{refusal, BAD_ARG, MISSING_ARG, TRANSPORT_ERROR};
use fantastic_kernel::{AgentId, Kernel};
use serde_json::{Map, Value};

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

/// The record a create or an update would leave, born from a starter: the starter is one
/// py_agent ships, its settings hold, and the record names the `folder` it goes in.
pub(crate) fn check(record: &Map<String, Value>) -> Result<(), String> {
    let name = record
        .get("starter")
        .and_then(Value::as_str)
        .ok_or_else(|| crate::TEXTS.text("starter_name").to_string())?;
    patch_of(find(name)?.0)?;
    match record.get("folder").and_then(Value::as_str) {
        Some(f) if !f.is_empty() => Ok(()),
        _ => Err(crate::TEXTS.text("starter_folder").to_string()),
    }
}

/// Write `files` into `folder`, a NEW folder: one that exists is refused.
fn write_files(folder: &Path, files: &[(&str, &str)]) -> Result<(), String> {
    if folder.exists() {
        return Err(crate::TEXTS.render(
            "folder_exists",
            &[("folder", &folder.display().to_string())],
        ));
    }
    std::fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    for (f, body) in files {
        std::fs::write(folder.join(f), body)
            .map_err(|e| format!("{}/{f}: {e}", folder.display()))?;
    }
    Ok(())
}

/// The first boot of an agent born from a starter: its files are written into its
/// `folder`, its settings on its own record, and once that write settles its program runs.
pub(crate) async fn seed(id: &AgentId, kernel: &Arc<Kernel>, record: &Map<String, Value>) -> Value {
    if let Err(e) = check(record) {
        return refusal(BAD_ARG, format!("{}: {e}", id.as_str()));
    }
    let name = record
        .get("starter")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let Ok((settings, files)) = find(name) else {
        return refusal(BAD_ARG, format!("{}: starter `{name}`", id.as_str()));
    };
    let Ok(patch) = patch_of(settings) else {
        return refusal(BAD_ARG, format!("{}: starter `{name}`", id.as_str()));
    };
    let Some(folder) = record.get("folder").and_then(Value::as_str) else {
        return refusal(MISSING_ARG, format!("{}: folder", id.as_str()));
    };
    if let Err(e) = write_files(Path::new(folder), files) {
        return refusal(TRANSPORT_ERROR, format!("{}: {e}", id.as_str()));
    }
    let (k, me) = (Arc::clone(kernel), id.clone());
    kernel
        .write_own(id, patch, move |r| async move {
            if fantastic_kernel::is_refused(&r) {
                fantastic_kernel::elog!(
                    "  [py_agent] {me}: the starter's settings not written: {r}"
                );
                return;
            }
            run(k, me).await;
        })
        .await;
    Value::Null
}

/// The program's start once the settings are written: boxed, since the start it runs is
/// the one that seeded it.
fn run(
    kernel: Arc<Kernel>,
    id: AgentId,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
    Box::pin(async move {
        let _ = crate::PyAgentBundle.start(&id, &kernel).await;
    })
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
    fn a_starter_goes_in_a_new_folder_only() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().join("py_1");
        write_files(&dir, find("python_agent").unwrap().1).unwrap();
        assert!(dir.join("agent.py").is_file());
        assert!(write_files(&dir, &[]).is_err(), "a new folder only");
        let rec = |v: Value| v.as_object().cloned().unwrap();
        assert!(
            check(&rec(serde_json::json!({"starter": "python_agent"}))).is_err(),
            "no folder"
        );
        assert!(check(&rec(serde_json::json!({"starter": "nope", "folder": "/x"}))).is_err());
        assert!(check(&rec(
            serde_json::json!({"starter": "python_agent", "folder": "/x"})
        ))
        .is_ok());
    }
}
