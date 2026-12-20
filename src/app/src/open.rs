//! WHAT THE WINDOW OPENS: a folder, whose canvas kernel the app runs in its own
//! process (`kernel`), or a canvas URL, opened as it is. Pure: the folder's
//! paths, and its canvas's page on the loopback port the app picked.
//!
//! `tests/open.rs` includes this file as it is, so it names no `crate::` path.

use std::path::{Path, PathBuf};

use fantastic_home::Canvas;

/// A folder's state folder: its records and its lock.
pub const STATE_DIR: &str = ".fantastic";

/// What the app was asked to open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// A folder, absolute: the app runs its canvas.
    Folder(PathBuf),
    /// A canvas URL, opened as it is.
    Url(String),
}

/// A URL target: as it is, when it is a canvas on this machine (`Canvas::local`).
pub fn url_target(url: &str) -> Result<String, String> {
    match Canvas::local(url) {
        Some(_) => Ok(url.to_string()),
        None => Err(format!("{url} is not a canvas on this machine")),
    }
}

/// A folder target: refused, by name, when it is not a folder (a file, or nothing).
pub fn folder_of(path: &Path) -> Result<PathBuf, String> {
    if path.is_dir() {
        Ok(path.to_path_buf())
    } else {
        Err(format!("{} is not a folder", path.display()))
    }
}

/// `folder`'s state folder.
pub fn state_dir(folder: &Path) -> PathBuf {
    folder.join(STATE_DIR)
}

/// The address every canvas the app serves listens on, and the window opens it at.
pub const LOOPBACK: &str = "127.0.0.1";

/// The page of canvas `canvas` on the canvas page `page`, served on the loopback at `port`
/// (the port the app picked, `ports.rs`).
pub fn canvas_page(port: u16, page: &str, canvas: &str) -> String {
    format!("http://{LOOPBACK}:{port}/{page}/file/index.html?canvas={canvas}")
}
