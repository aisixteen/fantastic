//! A KILLED kernel and a durable memory store: the two moves of the restart probes
//! (E159, E169). The memory record is rewritten while the kernel is stopped, so the
//! next boot's ledger and rows go to a `sqlite_store`.

use crate::host::HostKernel;
use crate::oslayer;
use crate::Result;
use std::path::Path;
use std::time::Duration;

/// The durable store's path, relative to the kernel's folder.
pub const DB: &str = "stores/memory.db";

/// Rewrite the `memory` record under `work` to a `sqlite_store` at [`DB`]. The
/// kernel must be stopped.
///
/// # Errors
/// An unreadable or unwritable record.
pub fn make_memory_durable(work: &Path) -> Result<()> {
    let p = work.join(".fantastic/agents/web/agents/rest/agents/memory/agent.yaml");
    let mut rec: serde_yaml::Value = serde_yaml::from_str(&std::fs::read_to_string(&p)?)?;
    let m = rec
        .as_mapping_mut()
        .ok_or("the memory record is not a map")?;
    m.insert("handler_module".into(), "sqlite_store.tools".into());
    m.insert("path".into(), DB.into());
    std::fs::write(&p, serde_yaml::to_string(&rec)?)?;
    Ok(())
}

/// SIGKILL the kernel's process group (no hook, no drain) and wait for the process
/// to be gone; true when it is.
pub async fn kill_group_and_wait(hk: &HostKernel) -> bool {
    let Some(pid) = hk.pid() else { return false };
    // the exit is a SIGCHLD (the kernel is this process's child): the wait moves on it;
    // 10 s is the guard
    let mut exits = oslayer::ChildExits::arm();
    oslayer::kill_group(pid);
    let end = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if oslayer::reaped(pid) {
            return true;
        }
        let now = tokio::time::Instant::now();
        if now >= end {
            return oslayer::reaped(pid);
        }
        exits.next(end - now).await;
    }
}
