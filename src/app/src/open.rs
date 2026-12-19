//! WHAT THE WINDOW OPENS: a folder, whose canvas kernel the app runs in its own
//! process (`kernel`), or a canvas URL, opened as it is. Pure: the folder's
//! paths and the canvas URL its `web` record names.
//!
//! `tests/open.rs` includes this file as it is, so it names no `crate::` path.

use std::path::{Path, PathBuf};

use fantastic_home::Canvas;
use serde_json::{Map, Value};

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

/// The URL of the main canvas `canvas`, on the canvas page `page` the `web` record `web`
/// serves (the web host the canvas names, `kernel.rs`): the page on
/// the address it listens on (`fantastic_web::listen_host`; an IPv6 literal bracketed).
/// A record with no port, or one listening off this machine's loopback, is refused; a
/// wildcard (`0.0.0.0`, `::`) listens on every interface, so it is refused too.
pub fn canvas_url(web: &Map<String, Value>, page: &str, canvas: &str) -> Result<String, String> {
    let port = web
        .get("port")
        .and_then(Value::as_u64)
        .and_then(|p| u16::try_from(p).ok())
        .filter(|p| *p != 0)
        .ok_or("the `web` record has no port")?;
    let host = fantastic_web::listen_host(web);
    let authority = match host.as_str() {
        "0.0.0.0" | "::" => {
            return Err(format!(
                "the folder's `web` listens on {host}, every interface, not only this machine's loopback"
            ))
        }
        h if h.contains(':') => format!("[{h}]:{port}"),
        h => format!("{h}:{port}"),
    };
    let url = format!("http://{authority}/{page}/file/index.html?canvas={canvas}");
    match Canvas::local(&url) {
        Some(_) => Ok(url),
        None => Err(format!(
            "the folder's `web` listens on {host}, not on this machine's loopback"
        )),
    }
}
