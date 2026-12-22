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
