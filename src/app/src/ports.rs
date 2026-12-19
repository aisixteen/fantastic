//! THE PORT EACH FOLDER'S CANVAS IS SERVED ON, the app's own choice, kept in the app's own
//! data folder (`ports.json`, `{folder: port}`), never in the folder: the app picks the port
//! and boots the folder's web host on it, so it knows the port because it chose it.
//!
//! ```text
//!   remembered(file, folder) ──▶ pick: that port when it binds on the loopback, else a free one
//!   remember(file, folder, port): once the folder is served, and at its stop
//! ```
//!
//! `tests/ports.rs` includes this file as it is, so it names no `crate::` path.

use std::collections::BTreeMap;
use std::net::TcpListener;
use std::path::Path;

/// The file in the app's data folder that keeps each folder's port.
pub const FILE: &str = "ports.json";

/// Each folder's port, by the folder as it was opened.
type Ports = BTreeMap<String, u16>;

fn key(folder: &Path) -> String {
    folder.to_string_lossy().into_owned()
}

/// What `file` keeps; nothing when it is absent or unreadable.
fn read(file: &Path) -> Ports {
    std::fs::read(file)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// The port `folder` was last served on, as `file` keeps it.
pub fn remembered(file: &Path, folder: &Path) -> Option<u16> {
    read(file).get(&key(folder)).copied().filter(|p| *p > 0)
}

/// Keep `port` as `folder`'s in `file`, beside every other folder's. The whole map is written
/// to a file of this process's own beside it, then renamed over it, so a reader (another
/// instance of the app) never sees half of it.
pub fn remember(file: &Path, folder: &Path, port: u16) -> Result<(), String> {
    let mut ports = read(file);
    if ports.get(&key(folder)) == Some(&port) {
        return Ok(());
    }
    ports.insert(key(folder), port);
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let text = serde_json::to_vec_pretty(&ports).map_err(|e| e.to_string())?;
    let own = file.with_extension(format!("json.{}", std::process::id()));
    std::fs::write(&own, text).map_err(|e| format!("{}: {e}", own.display()))?;
    std::fs::rename(&own, file).map_err(|e| format!("{}: {e}", file.display()))
}

/// The port to serve on at `host`: `remembered` when it is free there (a listener binds it),
/// else one the OS gives. The probe's listener closes on return, so the web host binds the
/// port next.
pub fn pick(host: &str, remembered: Option<u16>) -> Result<u16, String> {
    if let Some(p) = remembered.filter(|p| *p > 0) {
        if TcpListener::bind((host, p)).is_ok() {
            return Ok(p);
        }
    }
    TcpListener::bind((host, 0))
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .map_err(|e| format!("no free port on {host}: {e}"))
}
