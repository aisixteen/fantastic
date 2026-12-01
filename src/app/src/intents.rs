//! WHAT THE USER OPENS: a folder or a URL becomes the canvas the window shows;
//! and the folder dialog.
//!
//! ```text
//!   argv ──▶ open (a refusal is fatal: there is nothing to show)
//!   Finder / Dock / `open -a` (macOS, `sys::opened_paths`) · a drop on the window
//!   · ⌘O / Open Folder (the menu) ──▶ open (a refusal is a warning)
//! ```
//!
//! One window shows one canvas: a later folder replaces the canvas shown, and of
//! several folders handed at once the first is opened.

use std::path::PathBuf;

use tauri::{AppHandle, Manager, Url};
use tauri_plugin_dialog::DialogExt;

use crate::open::{self, Target};
use crate::shell::{self, WINDOW};

/// Show `target`'s canvas in the window: its URL (`open::url_of`), admitted by
/// the navigation filter, then navigated to.
pub fn open(app: &AppHandle, target: &Target) -> Result<(), String> {
    let url = open::url_of(target)?;
    let parsed = Url::parse(&url).map_err(|e| format!("{url}: {e}"))?;
    let w = app
        .get_webview_window(WINDOW)
        .ok_or_else(|| "the window is gone".to_string())?;
    shell::shell(app).add_canvas(parsed.clone());
    w.navigate(parsed).map_err(|e| format!("{url}: {e}"))?;
    eprintln!("fantastic-app: the canvas: {url}");
    Ok(())
}

/// The first of `paths` the OS handed the app; a refusal is a warning.
pub fn open_paths(app: &AppHandle, paths: Vec<PathBuf>) {
    let Some(first) = paths.into_iter().next() else {
        return;
    };
    if let Err(e) = open(app, &Target::Folder(first)) {
        shell::warn(app, &e);
    }
}

/// Ask the user for one folder with the OS's own dialog (GTK 3's on Linux, in
/// process). Cancel is `None`.
pub async fn ask_folder(app: &AppHandle) -> Result<Option<PathBuf>, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .set_title("Open Folder")
        .pick_folder(move |picked| {
            let _ = tx.send(picked);
        });
    let picked = rx
        .await
        .map_err(|_| "the folder dialog closed without an answer".to_string())?;
    picked
        .map(|f| f.into_path().map_err(|e| format!("the folder dialog: {e}")))
        .transpose()
}
