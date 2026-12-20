//! WHAT THE USER OPENS: a folder or a URL becomes the canvas the window shows;
//! and the folder dialog.
//!
//! ```text
//!   argv ──▶ open (a refusal is fatal: there is nothing to show)
//!   Finder / Dock / `open -a` (macOS, `sys::opened_paths`) · a drop on the window
//!   · ⌘O / Open Folder (the menu) ──▶ open (a refusal is a warning)
//! ```
//!
//! One window shows one canvas: a later folder replaces the canvas shown (its kernel
//! stops, the new folder's boots, in this process), and of several folders handed at
//! once the first is opened.

use std::path::PathBuf;

use tauri::{AppHandle, Manager, Url};
use tauri_plugin_dialog::DialogExt;

use crate::open::{self, Target};
use crate::shell::{self, WINDOW};
use crate::{kernel, ports};

/// Show `target`'s canvas in the window: a folder's, served by this process
/// ([`serve`]), or a URL as it is; admitted by the navigation filter, then navigated to.
pub async fn open(app: &AppHandle, target: &Target) -> Result<(), String> {
    let url = match target {
        Target::Url(url) => open::url_target(url)?,
        Target::Folder(folder) => serve(app, folder).await?,
    };
    let parsed = Url::parse(&url).map_err(|e| format!("{url}: {e}"))?;
    let w = app
        .get_webview_window(WINDOW)
        .ok_or_else(|| "the window is gone".to_string())?;
    shell::shell(app).add_canvas(parsed.clone());
    w.navigate(parsed).map_err(|e| format!("{url}: {e}"))?;
    eprintln!("fantastic-app: the canvas: {url}");
    Ok(())
}

/// `folder`'s canvas URL, its kernel running in this process: the one already served
/// when it is that folder; else the held kernel stops and `folder`'s boots. Not a
/// folder is refused before anything stops.
async fn serve(app: &AppHandle, folder: &std::path::Path) -> Result<String, String> {
    let folder = open::folder_of(folder)?;
    let shell = shell::shell(app);
    let mut held = shell.served.lock().await;
    if let Some(s) = held.as_ref().filter(|s| s.folder == folder) {
        return Ok(s.url.clone());
    }
    // each folder's port, kept in the app's own data folder (`ports.rs`)
    let memory = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("the app's data folder: {e}"))?
        .join(ports::FILE);
    if let Some(old) = held.take() {
        kernel::stop(old).await;
    }
    let served = kernel::serve(&folder, &memory).await?;
    let url = served.url.clone();
    *held = Some(served);
    Ok(url)
}

/// At the app's exit: stop the kernel this process runs, if any. A folder's boot still
/// in flight holds the kernel slot: the quit waits for it at most [`kernel::STOP_GRACE`],
/// then ends without the orderly stop (the main thread never blocks for a whole boot).
pub async fn close(app: &AppHandle) {
    let shell = shell::shell(app);
    let Ok(mut slot) = tokio::time::timeout(kernel::STOP_GRACE, shell.served.lock()).await else {
        eprintln!("fantastic-app: a canvas was still starting at the quit; not stopped in order");
        return;
    };
    if let Some(s) = slot.take() {
        kernel::stop(s).await;
    }
}

/// The first of `paths` the OS handed the app; a refusal is a warning.
pub fn open_paths(app: &AppHandle, paths: Vec<PathBuf>) {
    let Some(first) = paths.into_iter().next() else {
        return;
    };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(e) = open(&app, &Target::Folder(first)).await {
            shell::warn(&app, &e);
        }
    });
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
