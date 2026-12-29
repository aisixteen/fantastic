//! THE PYTHON THE HARNESS RUNS — one owner.
//!
//! The exec bridge runs `python -m pytest` on the coding exercises, and a scenario's
//! `exec_bridge.tools` agent permits the runner's own interpreter: both need an absolute path to
//! one. It is found on the `PATH` (`python3`, then `python`), never guessed.

use std::path::PathBuf;

/// The first `python3` (or `python`) on `path`, by its absolute path.
#[must_use]
pub fn find_in(path: &std::ffi::OsStr) -> Option<PathBuf> {
    for dir in std::env::split_paths(path) {
        for name in ["python3", "python"] {
            let p = crate::oslayer::exe(&dir.join(name));
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// The interpreter on this process's `PATH`.
///
/// # Errors
/// No interpreter on the `PATH`.
pub fn python() -> crate::Result<PathBuf> {
    find_in(&std::env::var_os("PATH").unwrap_or_default()).ok_or_else(|| {
        "no python3 on the PATH: the harness runs the runner's own interpreter".into()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_interpreter_on_the_path_wins() {
        let a = crate::oslayer::mkdtemp("e2e-unit-py-a-").unwrap();
        let b = crate::oslayer::mkdtemp("e2e-unit-py-b-").unwrap();
        assert!(find_in(&std::env::join_paths([&a, &b]).unwrap()).is_none());
        std::fs::write(
            b.join(
                crate::oslayer::exe(std::path::Path::new("python"))
                    .file_name()
                    .unwrap(),
            ),
            "",
        )
        .unwrap();
        let found = find_in(&std::env::join_paths([&a, &b]).unwrap()).unwrap();
        assert!(found.starts_with(&b));
        std::fs::write(
            a.join(
                crate::oslayer::exe(std::path::Path::new("python3"))
                    .file_name()
                    .unwrap(),
            ),
            "",
        )
        .unwrap();
        assert!(find_in(&std::env::join_paths([&a, &b]).unwrap())
            .unwrap()
            .starts_with(&a));
        for d in [a, b] {
            std::fs::remove_dir_all(d).unwrap();
        }
    }
}

/// A program agent's create fields with the two agents it goes through, made in the same
/// call as its children: the exec agent `<id>_exec` that runs the program in `cwd` (any
/// command, the one line that lets it answer its parent) and the file agent `<id>_files`
/// over `root`; `folder` is the program's folder under that root.
#[must_use]
pub fn bridged(
    mut rec: serde_json::Value,
    id: &str,
    cwd: &str,
    root: &str,
    folder: &str,
) -> serde_json::Value {
    let (exec, files) = (format!("{id}_exec"), format!("{id}_files"));
    let mut runner = serde_json::json!({"id": exec, "handler_module": "exec_bridge.tools",
        "cwd": cwd, "allowed": ["(?s).*"], "can": {"$parent": {"call": ["result"]}}});
    // the program's environment and its own calls are the exec agent's
    if let Some(names) = rec
        .as_object_mut()
        .and_then(|r| r.shift_remove("inherit_env"))
    {
        runner["inherit_env"] = names;
    }
    if let Some(lines) = rec.get("can").and_then(serde_json::Value::as_object) {
        for (target, level) in lines {
            runner["can"][target] = level.clone();
        }
    }
    rec["id"] = serde_json::json!(id);
    rec["folder"] = serde_json::json!(folder);
    rec["exec_bridge_id"] = serde_json::json!(exec);
    rec["file_bridge_id"] = serde_json::json!(files);
    rec["agents"] = serde_json::json!([runner,
        {"id": files, "handler_module": "file_bridge.tools", "root": root, "allow": ["."]}]);
    rec
}
