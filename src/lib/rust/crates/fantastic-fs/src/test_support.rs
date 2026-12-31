//! Test-only support — NOT part of the stable API (`#[doc(hidden)]`).
//!
//! The private-file fixtures, on every OS: a test of [`crate::read_private`]
//! (or of a caller of it, as `credential_store`'s file backend) sets a file's
//! mode, reads it back and names this process's uid through here, and the OS
//! half lives in the crate's `sys` — on Windows a "mode" is the file's DACL.

use std::path::Path;

/// `chmod(path, mode)`. On Windows a mode with no group/other bits sets the
/// private DACL [`crate::write_bytes`] gives a `0o600` file; any other mode
/// also grants Everyone read (read back as `0o644`).
///
/// # Errors
/// The OS error.
pub fn set_mode(path: impl AsRef<Path>, mode: u32) -> std::io::Result<()> {
    crate::sys::set_mode(path.as_ref(), mode)
}

/// The permission bits of `path` (symlinks followed), as
/// [`crate::NotPrivate::mode`] reports them.
///
/// # Errors
/// The OS error.
pub fn mode_of(path: impl AsRef<Path>) -> std::io::Result<u32> {
    crate::sys::mode_of(path.as_ref())
}

/// The uid a file this process creates is owned by, as
/// [`crate::NotPrivate::uid`] reports it.
#[must_use]
pub fn own_uid() -> u32 {
    crate::sys::own_uid()
}

/// A named pipe in a file's place: whoever opens it waits until [`Self::free`] — a disk
/// that does not answer. Nobody frees it in time: it frees itself, and `free` says so.
#[cfg(unix)]
pub struct Stuck {
    path: std::path::PathBuf,
    held: Option<std::sync::mpsc::Sender<()>>,
    end: Option<std::thread::JoinHandle<bool>>,
}

#[cfg(unix)]
impl Stuck {
    /// The pipe at `path`.
    ///
    /// # Panics
    /// The OS makes none there.
    #[must_use]
    pub fn at(path: impl AsRef<Path>) -> Self {
        let path = path.as_ref().to_path_buf();
        crate::sys::mkfifo(&path).expect("a pipe");
        let (held, told) = std::sync::mpsc::channel::<()>();
        let at = path.clone();
        let end = std::thread::spawn(move || {
            let in_time = told.recv_timeout(std::time::Duration::from_secs(3)).is_ok();
            // both ends: every opener that waits goes on, a reader reads an end; the name
            // goes first, so nobody opens it again
            let both = std::fs::OpenOptions::new().read(true).write(true).open(&at);
            let _ = std::fs::remove_file(&at);
            std::thread::sleep(std::time::Duration::from_millis(20));
            drop(both);
            in_time
        });
        Self {
            path,
            held: Some(held),
            end: Some(end),
        }
    }

    /// Where it is.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Let the openers go on. `false`: it had freed itself before.
    ///
    /// # Panics
    /// Its thread did.
    #[must_use]
    pub fn free(mut self) -> bool {
        let told = self.held.take().is_some_and(|h| h.send(()).is_ok());
        let in_time = self.end.take().expect("freed once").join();
        told && in_time.expect("the pipe's thread")
    }
}
