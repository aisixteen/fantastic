//! WHAT THE WINDOW OPENS: a folder, whose canvas kernel the app runs in its own
//! process (`kernel`), or a canvas URL, opened as it is. Pure: the folder's
//! paths, and whether the URL its canvas reports may be opened.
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

/// The main canvas's URL as the canvas reports it (its `reflect`'s `url`, `kernel.rs`), opened
/// only on this machine's loopback: a URL naming a wildcard (`0.0.0.0`, `::`), every
/// interface, is refused, and so is one naming any address off the loopback.
pub fn canvas_url(url: &str) -> Result<String, String> {
    let host = host_of(url);
    if matches!(host, "0.0.0.0" | "::") {
        return Err(format!(
            "the canvas's URL {url} names {host}, every interface, not only this machine's loopback"
        ));
    }
    match Canvas::local(url) {
        Some(_) => Ok(url.to_string()),
        None => Err(format!(
            "the canvas's URL {url} names {host}, not this machine's loopback"
        )),
    }
}

/// The host of `url`'s authority, an IPv6 literal without its brackets.
fn host_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    match authority.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or(""),
        None => authority.rsplit_once(':').map_or(authority, |(h, _)| h),
    }
}
