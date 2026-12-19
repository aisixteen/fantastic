//! THE CANVAS KERNEL, IN THIS PROCESS: the app runs the chosen folder's kernel itself,
//! linked from the fantastic crates (`fantastic_tui`'s embedder API): no `fantastic`
//! subprocess, no CLI. The same seed, boot and stop the CLI's modes run.
//!
//! ```text
//!   serve(folder) ──seed_dir_with · boot_kernel──▶ the `web` record's port ──▶ the canvas URL
//!                 ──▶ the run file `<folder>/.fantastic/cli/canvas.yaml` {pid, port, url}
//!   stop(served)  ──stop_kernel (bounded) ──▶ the run file removed
//! ```
//!
//! One kernel per process (kernels are flat peers, never several in one process): the
//! shell stops the one it holds before it serves another folder.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use fantastic_tui::fantastic_kernel::Kernel;

use crate::open;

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
    kernel: Arc<Kernel>,
}

/// Seed `folder` when it is fresh (the stock tree), boot its kernel in this process
/// (the `web` listener on the port its record holds, or a free one picked and
/// recorded), and, once the web's boot settled, write its run file. A folder another kernel holds is refused with
/// the lock error; every refusal names the folder.
pub async fn serve(folder: &Path) -> Result<Served, String> {
    let named = |e: String| format!("{}: {e}", folder.display());
    let state = open::state_dir(folder);
    fantastic_tui::seed_dir_with(&state, &[]).map_err(named)?;
    // THE KERNEL UP, THEN THE WEB SERVED: the boot waits for neither (#920); each is a
    // message, and this window has nothing to show before both
    let (up_tx, up_rx) = tokio::sync::oneshot::channel();
    let started = fantastic_tui::done(move |r: Result<Arc<Kernel>, String>| async move {
        let _ = up_tx.send(r);
    });
    let (tx, rx) = tokio::sync::oneshot::channel();
    let served = fantastic_tui::done(move |()| async move {
        let _ = tx.send(());
    });
    fantastic_tui::boot_kernel(&state, folder, &[], None, None, started, served).await;
    let kernel = up_rx
        .await
        .map_err(|_| "the boot never said it started".to_string())
        .and_then(|r| r)
        .map_err(named)?;
    let url = match rx
        .await
        .map_err(|_| "the web never said it served".to_string())
        .and_then(|()| canvas_of(&kernel))
    {
        Ok(u) => u,
        Err(e) => {
            fantastic_tui::stop_kernel(&kernel, QUIT_QUIET).await;
            return Err(named(e));
        }
    };
    Ok(Served {
        folder: folder.to_path_buf(),
        url,
        kernel,
    })
}

/// The canvas's page on the booted kernel, its run file written: the web host, the canvas
/// page and the main canvas the root names (#1125).
fn canvas_of(kernel: &Kernel) -> Result<String, String> {
    use fantastic_tui::ids;
    let web_id = fantastic_tui::root_id(kernel, ids::WEB)?;
    let page = fantastic_tui::root_id(kernel, ids::CANVAS_PAGE)?;
    let canvas = fantastic_tui::root_id(kernel, ids::CANVAS)?;
    for id in [&page, &canvas] {
        if !kernel.exists(id) {
            return Err(format!("the canvas's `{id}` is not in the tree"));
        }
    }
    let web = kernel
        .resolve_target(&web_id)
        .map(|a| a.record().meta)
        .ok_or_else(|| format!("the `{web_id}` record is not in the tree"))?;
    let (url, port) = open::canvas_url(&web, &page, &canvas)?;
    let state = kernel.state_dir()?;
    write_run_file(&state, port, &url)?;
    Ok(url)
}

/// The run file, written whole (a temporary file renamed over it).
fn write_run_file(state: &Path, port: u16, url: &str) -> Result<(), String> {
    let file = state.join(fantastic_home::RUN_FILE);
    let tmp = file.with_extension("yaml.tmp");
    let write = || -> std::io::Result<()> {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&tmp, open::run_text(std::process::id(), port, url))?;
        std::fs::rename(&tmp, &file)
    };
    write().map_err(|e| format!("the run file {}: {e}", file.display()))
}

/// Stop `served`'s kernel in the kernel's order (bounded by [`STOP_GRACE`]), running calls
/// given [`QUIT_QUIET`], then remove its run file.
pub async fn stop(served: Served) {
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
    let _ = std::fs::remove_file(open::run_file(&served.folder));
}
