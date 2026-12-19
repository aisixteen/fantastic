//! THE CANVAS KERNEL, IN THIS PROCESS: the app runs the chosen folder's kernel itself,
//! linked from the fantastic crates (`fantastic_tui`'s embedder API): no `fantastic`
//! subprocess, no CLI. The same seed, boot and stop the CLI's modes run.
//!
//! ```text
//!   serve(folder) ──seed_dir_with · boot_kernel──▶ the web served ──▶ the canvas's `reflect`: its URL
//!   stop(served)  ──stop_kernel (bounded)
//! ```
//!
//! One kernel per process (kernels are flat peers, never several in one process): the
//! shell stops the one it holds before it serves another folder.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use fantastic_tui::fantastic_kernel::{AgentId, Item, Kernel};
use serde_json::{json, Value};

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
/// recorded), and, once the web's boot settled, ask its canvas for its URL. A folder another kernel holds is
/// refused with the lock error; every refusal names the folder.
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
    {
        Ok(()) => canvas_of(&kernel).await,
        Err(e) => Err(e),
    };
    let url = match url {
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

/// The canvas's page on the booted kernel (#1271, #920): the canvas (a `main` one first) is
/// asked with a `reflect`, the shell's call, and its `url` (the one it got from the web host
/// its record names) is opened when it is on this machine's loopback ([`open::canvas_url`]).
/// No record of the web host is read here.
async fn canvas_of(kernel: &Arc<Kernel>) -> Result<String, String> {
    let canvas = fantastic_tui::find::canvas(kernel)?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    let item = Item::new(AgentId::from(canvas.as_str()), json!({"type": "reflect"}));
    fantastic_tui::fantastic_kernel::send::as_operator(kernel.call_then(
        item,
        move |out| async move {
            let _ = tx.send(out.result);
        },
    ))
    .await;
    let r = rx
        .await
        .map_err(|_| format!("the canvas `{canvas}` never answered its reflect"))?;
    if let Some(e) = r.get("error").and_then(Value::as_str) {
        return Err(format!("the canvas `{canvas}`: {e}"));
    }
    let url = r
        .get("url")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("the canvas `{canvas}` reports no URL"))?;
    open::canvas_url(url)
}

/// Stop `served`'s kernel in the kernel's order (bounded by [`STOP_GRACE`]), running calls
/// given [`QUIT_QUIET`].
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
}
