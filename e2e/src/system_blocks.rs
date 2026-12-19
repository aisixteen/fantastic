//! THE CHAT'S LAST SYSTEM BLOCK, KEPT WITH THE RUN (#942). Each AI chat writes the system
//! block of its last request to `last_system_block.txt` in its own folder (base
//! `fantastic-ai` `audit`). A test's tree is removed when the test ends, so before that
//! every such file is copied into the run dir, under
//! `system_blocks/<the tree's folder name>/<its path in the tree>`. Audit only: nothing
//! reads it back.

use std::path::Path;

/// The file each AI chat writes beside its record.
pub const FILE: &str = "last_system_block.txt";

/// Copy every [`FILE`] under `work` into the run dir (`E2E_RUN_DIR`); nothing when the run
/// names none. Returns how many were copied.
pub fn keep(work: &Path) -> usize {
    match std::env::var("E2E_RUN_DIR") {
        Ok(d) if !d.is_empty() => copy(work, Path::new(&d)),
        _ => 0,
    }
}

/// Copy every [`FILE`] under `work` to `run_dir/system_blocks/<work's name>/<its path>`.
/// A file that cannot be copied is skipped (audit only). Returns how many were copied.
pub fn copy(work: &Path, run_dir: &Path) -> usize {
    let name = work
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let to = run_dir.join("system_blocks").join(name);
    crate::oslayer::walk(work)
        .into_iter()
        .filter(|p| p.file_name().is_some_and(|n| n == FILE) && p.is_file())
        .filter(|p| {
            let Ok(rel) = p.strip_prefix(work) else {
                return false;
            };
            let dest = to.join(rel);
            dest.parent()
                .is_some_and(|d| std::fs::create_dir_all(d).is_ok())
                && std::fs::copy(p, &dest).is_ok()
        })
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_chats_block_lands_under_the_trees_name_at_its_path() {
        let work = crate::oslayer::mkdtemp("e2e-unit-sysblock-work-").unwrap();
        let run = crate::oslayer::mkdtemp("e2e-unit-sysblock-run-").unwrap();
        let a = work.join(".fantastic/agents/user/agents/ai");
        let b = work.join(".fantastic/agents/user/agents/ai/agents/sub");
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join(FILE), "block a").unwrap();
        std::fs::write(b.join(FILE), "block b").unwrap();
        std::fs::write(a.join("agent.yaml"), "id: ai").unwrap();
        assert_eq!(copy(&work, &run), 2);
        let base = run.join("system_blocks").join(work.file_name().unwrap());
        assert_eq!(
            std::fs::read_to_string(base.join(".fantastic/agents/user/agents/ai").join(FILE))
                .unwrap(),
            "block a"
        );
        assert_eq!(
            std::fs::read_to_string(
                base.join(".fantastic/agents/user/agents/ai/agents/sub")
                    .join(FILE)
            )
            .unwrap(),
            "block b"
        );
        assert!(!base
            .join(".fantastic/agents/user/agents/ai/agent.yaml")
            .exists());
        std::fs::remove_dir_all(&work).unwrap();
        std::fs::remove_dir_all(&run).unwrap();
    }

    #[test]
    fn a_tree_with_no_chat_copies_nothing() {
        let work = crate::oslayer::mkdtemp("e2e-unit-sysblock-none-").unwrap();
        let run = crate::oslayer::mkdtemp("e2e-unit-sysblock-run2-").unwrap();
        std::fs::create_dir_all(work.join(".fantastic")).unwrap();
        assert_eq!(copy(&work, &run), 0);
        assert!(!run.join("system_blocks").exists());
        std::fs::remove_dir_all(&work).unwrap();
        std::fs::remove_dir_all(&run).unwrap();
    }
}
