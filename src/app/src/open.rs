//! WHAT THE WINDOW OPENS: one canvas URL, from a URL as it is given, or from a
//! folder's run file `<folder>/.fantastic/cli/canvas.yaml`
//! (`fantastic_home::CanvasRun`, written while `fantastic` serves the canvas
//! there). The app starts nothing: a folder with no canvas running is refused,
//! and the refusal names the folder. Pure but for reading that one file.
//!
//! `tests/open.rs` includes this file as it is, so it names no `crate::` path.

use std::path::{Path, PathBuf};

use fantastic_home::{Canvas, CanvasRun, RUN_FILE};

/// A folder's state folder, which holds its run file.
pub const STATE_DIR: &str = ".fantastic";

/// What the app was asked to open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// A folder, absolute: its running canvas.
    Folder(PathBuf),
    /// A canvas URL, opened as it is.
    Url(String),
}

/// `folder`'s run file.
pub fn run_file(folder: &Path) -> PathBuf {
    folder.join(STATE_DIR).join(RUN_FILE)
}

/// The URL `target` opens: a URL as it is, when it is a canvas on this machine
/// (`Canvas::local`); a folder's running canvas, from its run file. A folder
/// with no run file, or one that is not a run file, has nothing running.
pub fn url_of(target: &Target) -> Result<String, String> {
    match target {
        Target::Url(url) => match Canvas::local(url) {
            Some(_) => Ok(url.clone()),
            None => Err(format!("{url} is not a canvas on this machine")),
        },
        Target::Folder(folder) => std::fs::read_to_string(run_file(folder))
            .ok()
            .and_then(|text| CanvasRun::parse(&text))
            .map(|run| run.canvas.url)
            .ok_or_else(|| nothing_running(folder)),
    }
}

/// The refusal for a folder with no canvas running.
pub fn nothing_running(folder: &Path) -> String {
    format!(
        "No canvas is running in {}. Start one there with `fantastic`, then open the folder again.",
        folder.display()
    )
}
