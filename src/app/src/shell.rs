//! THE SHELL'S STATE, managed by Tauri: the canvases the window may show, the
//! folder whose kernel this process runs, the applied menu, the one failure; and
//! the warning every refusal shows.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use tauri::{AppHandle, Manager, Url};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};

use crate::kernel::Served;
use crate::menu;

/// Every dialog's title, and the window's.
pub const TITLE: &str = "Aisixteen Fantastic";

/// The one window.
pub const WINDOW: &str = "main";

/// The shell's state.
pub struct Shell {
    pub fullscreen: bool,
    /// The canvas URLs the window opened: their origins it may show.
    canvases: Mutex<Vec<Url>>,
    /// The one kernel this process runs, while it serves a folder. Async: a switch
    /// stops it and boots the next one under the lock, so opens never overlap.
    pub(crate) served: tokio::sync::Mutex<Option<Served>>,
    failed: AtomicBool,
    pub(crate) menu: menu::Applied,
}

impl Shell {
    pub fn new(fullscreen: bool) -> Shell {
        Shell {
            fullscreen,
            canvases: Mutex::new(Vec::new()),
            served: tokio::sync::Mutex::new(None),
            failed: AtomicBool::new(false),
            menu: menu::Applied::default(),
        }
    }

    /// The canvases opened so far.
    pub fn canvases(&self) -> Vec<Url> {
        self.canvases
            .lock()
            .expect("the canvases are poisoned")
            .clone()
    }

    /// One more canvas the window may show.
    pub(crate) fn add_canvas(&self, url: Url) {
        self.canvases
            .lock()
            .expect("the canvases are poisoned")
            .push(url);
    }

    /// The first failure: true once, false after.
    pub(crate) fn fail(&self) -> bool {
        !self.failed.swap(true, Ordering::SeqCst)
    }
}

/// The shell's state.
pub fn shell(app: &AppHandle) -> Arc<Shell> {
    Arc::clone(&app.state::<Arc<Shell>>())
}

/// A refusal of the shell's own: a warning dialog, or stderr in fullscreen mode.
pub fn warn(app: &AppHandle, text: &str) {
    if shell(app).fullscreen {
        eprintln!("fantastic-app: {text}");
        return;
    }
    app.dialog()
        .message(text)
        .kind(MessageDialogKind::Warning)
        .title(TITLE)
        .show(|_| {});
}
