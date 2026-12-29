//! THE CANVAS KERNEL, IN THIS PROCESS: the app runs the chosen folder's kernel itself,
//! linked from the fantastic crates (`fantastic_tui`'s embedder API): no `fantastic`
//! subprocess, no CLI. The same seed, boot and stop the CLI's modes run.
//!
//! ```text
//!   serve(folder) ──seed_dir_with · the port picked (`ports`) · boot_kernel(port, loopback)
//!                 ──▶ the web served ──▶ the main canvas's page on that port; the port remembered
//!   stop(served)  ──the port remembered · stop_kernel (bounded)
//! ```
//!
//! THE APP DECIDES THE ADDRESS: it picks the port and boots the web host on it, on the
//! loopback, through the options `--port`/`--host` pass; it reads no record or file of the
//! folder to learn where its canvas is, and asks no agent for it.
//!
//! One kernel per process (kernels are flat peers, never several in one process): the
//! shell stops the one it holds before it serves another folder.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use fantastic_tui::fantastic_kernel::Kernel;
use fantastic_tui::find;

use crate::{open, ports};

/// The longest the kernel's orderly stop may take at a quit or a switch; past it, the
/// process exit releases the lock.
pub const STOP_GRACE: Duration = fantastic_tui::fantastic_kernel::kernel::STOP_BUDGET;

/// How long a quit or a folder switch waits for running calls before the stop hurries: a
/// person is waiting (#1153). The rows are still flushed.
pub const QUIT_QUIET: Duration = fantastic_tui::fantastic_kernel::kernel::INTERACTIVE_QUIET;

/// A folder whose canvas this process serves.
pub struct Served {
    /// The folder, as it was opened.
    pub folder: PathBuf,
    /// Its main canvas's page.
    pub url: String,
    /// The port its web host serves on, the app's pick.
    port: u16,
    /// Where the app keeps each folder's port (`ports.rs`).
    memory: PathBuf,
    kernel: Arc<Kernel>,
}

/// Seed `folder` when it is fresh (the stock tree), pick its port (the one `memory` keeps
/// for it when it is free on the loopback, else a free one), boot its kernel in this
/// process with its web host on the loopback at that port, and, once the web's boot
/// settled, name its main canvas's page there; the port is remembered then. A folder
/// another kernel holds is refused with the lock error; every refusal names the folder.
pub async fn serve(folder: &Path, memory: &Path) -> Result<Served, String> {
    let named = |e: String| format!("{}: {e}", folder.display());
    let state = open::state_dir(folder);
    fantastic_tui::seed_dir_with(&state, &[]).map_err(named)?;
    let port = ports::pick(open::LOOPBACK, ports::remembered(memory, folder)).map_err(named)?;
    // THE KERNEL UP, THEN THE WEB SERVED: the boot waits for neither (#920); each is a
    // message, and this window has nothing to show before both
    let (up_tx, up_rx) = tokio::sync::oneshot::channel();
    let started = fantastic_tui::done(move |r: Result<Arc<Kernel>, String>| async move {
        let _ = up_tx.send(r);
    });
    let (tx, rx) = tokio::sync::oneshot::channel();
    let served = fantastic_tui::done(move |r: Result<(), String>| async move {
        let _ = tx.send(r);
    });
    fantastic_tui::boot_kernel(
        &state,
        folder,
        &[],
        Some(port),
        Some(open::LOOPBACK.to_string()),
        started,
        served,
    )
    .await;
    let kernel = up_rx
        .await
        .map_err(|_| "the boot never said it started".to_string())
        .and_then(|r| r)
        .map_err(named)?;
    let url = rx
        .await
        .map_err(|_| "the web never said it served".to_string())
        .and_then(|r| r)
        .and_then(|()| main_page(&kernel, port));
    let url = match url {
        Ok(u) => u,
        Err(e) => {
            fantastic_tui::stop_kernel(&kernel, QUIT_QUIET).await;
            return Err(named(e));
        }
    };
    // the port served on, remembered off this flow: the window opens without waiting for the disk
    let (m, f) = (memory.to_path_buf(), folder.to_path_buf());
    tokio::task::spawn_blocking(move || remember(&m, &f, port));
    Ok(Served {
        folder: folder.to_path_buf(),
        url,
        port,
        memory: memory.to_path_buf(),
        kernel,
    })
}

/// The main canvas's page on `port` (#920): the canvas found by its bundle (a `main` one
/// first) on the canvas page a web host holds, found by its bundle too. No record of the
/// web host is read, and no agent is asked: the app picked the port.
fn main_page(kernel: &Kernel, port: u16) -> Result<String, String> {
    let canvas = find::canvas(kernel)?;
    let page = find::by_bundle(kernel, find::WEB)
        .iter()
        .find_map(|w| find::under(kernel, w, find::PAGE).into_iter().next())
        .ok_or_else(|| format!("no web host holds a canvas page (`{}`)", find::PAGE))?;
    Ok(open::canvas_page(port, &page, &canvas))
}

/// Keep `port` as `folder`'s in `memory`; a failure is said on stderr (the next start picks
/// a free port).
fn remember(memory: &Path, folder: &Path, port: u16) {
    if let Err(e) = ports::remember(memory, folder, port) {
        eprintln!(
            "fantastic-app: {}: its port {port} is not remembered: {e}",
            folder.display()
        );
    }
}

/// Stop `served`'s kernel in the kernel's order (bounded by [`STOP_GRACE`]), running calls
/// given [`QUIT_QUIET`]. Its port is remembered first, in this flow: the process may end
/// right after the stop.
pub async fn stop(served: Served) {
    remember(&served.memory, &served.folder, served.port);
    if tokio::time::timeout(
        STOP_GRACE,
        fantastic_tui::stop_kernel(&served.kernel, QUIT_QUIET),
    )
    .await
    .is_err()
    {
        eprintln!(
            "fantastic-app: the kernel of {} did not stop within {} s",
            served.folder.display(),
            STOP_GRACE.as_secs()
        );
    }
}
