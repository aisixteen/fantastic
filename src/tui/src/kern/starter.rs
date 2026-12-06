//! The starter python agent the canvas's "python agent" tile makes: its program
//! files are copied into a NEW folder of the state folder (`programs/<id>/`), and
//! the starter's `record.yaml` is the record of the ONE `py_agent.tools` agent
//! made for it (`command`, `verbs`, `renderer`, `inherit_env`, and the `folder`).

use std::path::Path;

use serde_json::{Map, Value};

/// The starters the CLI ships: each its record and its program's files.
pub const STARTERS: &[(&str, &str, &[(&str, &str)])] = &[(
    "python_agent",
    include_str!("../../starters/python_agent/record.yaml"),
    &[
        (
            "agent.py",
            include_str!("../../starters/python_agent/agent.py"),
        ),
        (
            "renderer.js",
            include_str!("../../starters/python_agent/renderer.js"),
        ),
        (
            "fantastic_agent.py",
            include_str!(
                "../../../lib/rust/crates/bundles/fantastic-py-agent/res/fantastic_agent.py"
            ),
        ),
    ],
)];

/// Copy starter `kind`'s files into `<store>/programs/<id>/` (a NEW folder — refused
/// if it exists). Returns the agent's record fields: the starter's, and `folder`.
pub fn scaffold(store: &Path, kind: &str, id: &str) -> Result<Map<String, Value>, String> {
    let (_, record, files) = STARTERS.iter().find(|(k, _, _)| *k == kind).ok_or_else(|| {
        format!(
            "no starter `{kind}` — the starters are {}",
            STARTERS.iter().map(|(k, _, _)| *k).collect::<Vec<_>>().join(", ")
        )
    })?;
    let mut fields: Map<String, Value> = serde_yaml::from_str(record).map_err(|e| format!("starter `{kind}`: {e}"))?;
    let dir = store.join("programs").join(id);
    if dir.exists() {
        return Err(format!("{} already exists", dir.display()));
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for (f, body) in *files {
        std::fs::write(dir.join(f), body).map_err(|e| format!("{}/{f}: {e}", dir.display()))?;
    }
    fields.insert("folder".into(), Value::String(dir.display().to_string()));
    Ok(fields)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_python_starter_is_one_record_and_its_program_files() {
        let dir = std::env::temp_dir().join(format!("fc-starter-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let fields = scaffold(&dir, "python_agent", "py_1").unwrap();
        let folder = dir.join("programs").join("py_1");
        assert_eq!(fields["folder"], folder.display().to_string());
        assert_eq!(fields["command"], "python3");
        assert_eq!(fields["args"], serde_json::json!(["agent.py"]));
        assert!(fields["verbs"]["hello"]["doc"].is_string());
        assert_eq!(fields["renderer"], "renderer.js");
        assert!(!folder.join("bundle.yaml").exists());
        for f in ["agent.py", "renderer.js", "fantastic_agent.py"] {
            assert!(folder.join(f).is_file(), "{f}");
        }
        assert!(scaffold(&dir, "python_agent", "py_1").is_err(), "a new folder only");
        assert!(scaffold(&dir, "nope", "py_2").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
