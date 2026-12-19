//! FILE EVENTS for the run: a wait on a file the host writes (its log, a record, a
//! project file) resumes the moment the file system says something changed, never on
//! a timer.
//!
//! On Linux this is inotify: every directory under the root is watched, and a new
//! directory is watched as soon as it appears. Elsewhere the OS gives the run no file
//! notice it can take without a new dependency, so [`Watch::event`] resumes on a short
//! beat (the one place a wait is a timer, and only off Linux).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// What a file wait resumes on.
pub struct Watch {
    root: PathBuf,
    #[cfg(target_os = "linux")]
    fd: Option<tokio::io::unix::AsyncFd<std::os::fd::OwnedFd>>,
}

#[cfg(target_os = "linux")]
mod inotify {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    const MASK: u32 = libc::IN_CREATE
        | libc::IN_MODIFY
        | libc::IN_CLOSE_WRITE
        | libc::IN_MOVED_TO
        | libc::IN_MOVED_FROM
        | libc::IN_DELETE
        | libc::IN_ATTRIB;

    /// A fresh non-blocking inotify instance.
    pub fn open() -> Option<OwnedFd> {
        // SAFETY: `inotify_init1` takes flags only; a non-negative answer is a new fd we own.
        let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        // SAFETY: `fd` is a fresh, valid descriptor nothing else owns.
        (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd) })
    }

    /// Watch `dir` and every directory under it (a watch already held is kept).
    pub fn add_tree(fd: &OwnedFd, dir: &Path) {
        if let Ok(c) = CString::new(dir.as_os_str().as_bytes()) {
            // SAFETY: `c` is a NUL-terminated path that outlives the call; `fd` is a valid inotify fd.
            unsafe { libc::inotify_add_watch(fd.as_raw_fd(), c.as_ptr(), MASK) };
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                add_tree(fd, &e.path());
            }
        }
    }

    /// Drop every queued event; whether any of them made a directory.
    pub fn drain(fd: &OwnedFd) -> bool {
        let mut buf = [0u8; 8192];
        let mut dir_made = false;
        loop {
            // SAFETY: `buf` is a valid writable buffer of the length passed; `fd` is a valid fd.
            let n = unsafe { libc::read(fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
            if n <= 0 {
                return dir_made;
            }
            let mut at = 0usize;
            let n = n as usize;
            while at + 16 <= n {
                let mask = u32::from_ne_bytes([buf[at + 4], buf[at + 5], buf[at + 6], buf[at + 7]]);
                let len =
                    u32::from_ne_bytes([buf[at + 12], buf[at + 13], buf[at + 14], buf[at + 15]])
                        as usize;
                if mask & libc::IN_ISDIR != 0 && mask & (libc::IN_CREATE | libc::IN_MOVED_TO) != 0 {
                    dir_made = true;
                }
                at += 16 + len;
            }
        }
    }
}

impl Watch {
    /// Watch everything under `root` (a missing root is watched from its nearest parent
    /// that exists, so its creation is an event).
    #[must_use]
    pub fn tree(root: &Path) -> Self {
        #[cfg(target_os = "linux")]
        {
            let fd = inotify::open().and_then(|fd| {
                let mut at = root;
                while !at.exists() {
                    at = at.parent()?;
                }
                inotify::add_tree(&fd, at);
                #[allow(deprecated)]
                let w = tokio::io::unix::AsyncFd::new(fd).ok();
                w
            });
            Self {
                root: root.to_path_buf(),
                fd,
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            Self {
                root: root.to_path_buf(),
            }
        }
    }

    /// Resume at the next change under the root. A change made BEFORE this call and not
    /// yet taken counts, so a probe that checks its condition, then waits, misses none.
    pub async fn event(&self) {
        #[cfg(target_os = "linux")]
        if let Some(fd) = &self.fd {
            if let Ok(mut ready) = fd.readable().await {
                let dir_made = inotify::drain(fd.get_ref());
                ready.clear_ready();
                if dir_made {
                    inotify::add_tree(fd.get_ref(), &self.root);
                }
            }
            return;
        }
        // NO EVENT off Linux (and when inotify is refused): the OS gives this run no file notice
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Wait until `cond` holds, resuming on each change under `root`; `timeout` s is the
/// failure guard around the event wait. `cond` is read once more at the guard.
pub async fn until(root: &Path, mut cond: impl FnMut() -> bool, timeout: f64) -> bool {
    // the watch is up BEFORE the first read: a change between them is not lost
    let w = Watch::tree(root);
    let deadline = Instant::now() + Duration::from_secs_f64(timeout);
    loop {
        if cond() {
            return true;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() || tokio::time::timeout(left, w.event()).await.is_err() {
            return cond();
        }
    }
}

/// [`until`] for a file that must exist: its text, once there.
pub async fn text_of(root: &Path, file: &Path, timeout: f64) -> Option<String> {
    let mut got = None;
    until(
        root,
        || {
            got = std::fs::read_to_string(file).ok();
            got.is_some()
        },
        timeout,
    )
    .await;
    got
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_file_written_later_ends_the_wait_at_once() {
        let dir = std::env::temp_dir().join(format!("e2e-fswatch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("sub").join("a.log");
        let (d2, f2) = (dir.clone(), file.clone());
        let writer = tokio::spawn(async move {
            std::fs::create_dir_all(f2.parent().unwrap()).unwrap();
            // the watch of the new dir is added on its creation event: write once it exists
            tokio::task::yield_now().await;
            std::fs::write(&f2, "x").unwrap();
            drop(d2);
        });
        let began = Instant::now();
        let f3 = file.clone();
        assert!(until(&dir, move || f3.exists(), 10.0).await);
        assert!(
            began.elapsed() < Duration::from_secs(5),
            "{:?}",
            began.elapsed()
        );
        writer.await.unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_condition_that_never_holds_ends_at_the_guard() {
        let dir = std::env::temp_dir().join(format!("e2e-fswatch-guard-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!until(&dir, || false, 0.3).await);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
