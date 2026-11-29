//! THE HARNESS'S OS BOUNDARY — every OS-specific call, one small named function.
//!
//! A spawned kernel (or a lane) is stopped WHOLE: it and everything it started. On
//! POSIX the child leads its own process group and the group is signalled
//! (`killpg`). On Windows the child leads its own process group
//! (`CREATE_NEW_PROCESS_GROUP`): a polite stop is a CTRL_BREAK to that group,
//! which every kernel treats as its SIGTERM, and a kill takes the whole tree
//! (`taskkill /T /F`). Callers never branch on the OS.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// A built binary's file: `fantastic` is `fantastic.exe` on Windows.
#[must_use]
pub fn exe(path: &Path) -> PathBuf {
    if cfg!(windows) {
        let mut name = path.file_name().unwrap_or_default().to_os_string();
        name.push(".exe");
        path.with_file_name(name)
    } else {
        path.to_path_buf()
    }
}

#[cfg(windows)]
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

/// The child leads its own process group, so it can be stopped whole.
pub fn group_std(cmd: &mut std::process::Command) -> &mut std::process::Command {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0)
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NEW_PROCESS_GROUP)
    }
}

/// [`group_std`] for a tokio command (a lane).
pub fn group_tokio(cmd: &mut tokio::process::Command) -> &mut tokio::process::Command {
    #[cfg(unix)]
    {
        cmd.process_group(0)
    }
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NEW_PROCESS_GROUP)
    }
}

/// Ask the group `pid` leads to stop: SIGTERM, or CTRL_BREAK on Windows. A group
/// already gone is not an error.
pub fn stop_group(pid: u32) {
    #[cfg(unix)]
    {
        if let Ok(p) = libc::pid_t::try_from(pid) {
            // SAFETY: killpg on a pid we spawned as a group leader; no memory involved.
            unsafe {
                libc::killpg(p, libc::SIGTERM);
            }
        }
    }
    #[cfg(windows)]
    {
        // SAFETY: a console control event to a process group id; no memory involved.
        unsafe {
            windows_sys::Win32::System::Console::GenerateConsoleCtrlEvent(
                windows_sys::Win32::System::Console::CTRL_BREAK_EVENT,
                pid,
            );
        }
    }
}

/// Kill the group `pid` leads — and every process under it — now.
pub fn kill_group(pid: u32) {
    #[cfg(unix)]
    {
        if let Ok(p) = libc::pid_t::try_from(pid) {
            // SAFETY: as in stop_group.
            unsafe {
                libc::killpg(p, libc::SIGKILL);
            }
        }
    }
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("taskkill")
            .args(["/T", "/F", "/PID", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
}

/// Is process `pid` alive (ours or not)?
#[must_use]
pub fn pid_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        let Ok(p) = libc::pid_t::try_from(pid) else { return false };
        // SAFETY: signal 0 probes existence only.
        let r = unsafe { libc::kill(p, 0) };
        r == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ACCESS_DENIED};
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        // SAFETY: a handle opened, read and closed here.
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return GetLastError() == ERROR_ACCESS_DENIED;
            }
            let mut code = 0u32;
            let ok = GetExitCodeProcess(h, &mut code);
            CloseHandle(h);
            ok != 0 && code == 259 // STILL_ACTIVE
        }
    }
}

/// Has our child `pid` exited? Reaps it if so (a zombie counts as gone, which
/// [`pid_alive`] cannot tell), without waiting. A pid that is not our child is gone.
#[must_use]
pub fn reaped(pid: u32) -> bool {
    #[cfg(unix)]
    {
        let Ok(p) = libc::pid_t::try_from(pid) else { return true };
        let mut status = 0;
        // SAFETY: a non-blocking wait on one pid; `status` is a local.
        let r = unsafe { libc::waitpid(p, &mut status, libc::WNOHANG) };
        r != 0
    }
    #[cfg(windows)]
    {
        !pid_alive(pid)
    }
}

/// Resolves when this process is asked to stop: SIGTERM (POSIX) or CTRL_BREAK
/// (Windows, how [`stop_group`] asks).
///
/// # Panics
/// When the signal handler cannot be installed.
pub async fn stop_requested() {
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("install the SIGTERM handler");
        term.recv().await;
    }
    #[cfg(windows)]
    {
        let mut brk = tokio::signal::windows::ctrl_break().expect("install the CTRL_BREAK handler");
        brk.recv().await;
    }
}

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// A fresh directory under the system temp dir, `<prefix><unique>` — kept: the
/// caller removes it (a probe's scratch tree), or a run keeps it as evidence.
///
/// # Errors
/// When the directory cannot be made.
pub fn mkdtemp(prefix: &str) -> std::io::Result<PathBuf> {
    let base = std::env::temp_dir();
    loop {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let n = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let d = base.join(format!("{prefix}{}{nanos:08x}{n}", std::process::id()));
        match std::fs::create_dir(&d) {
            Ok(()) => return d.canonicalize(),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
}

/// A symbolic link at `link` naming `target` (relative or absolute, as given).
///
/// # Errors
/// The OS's refusal.
pub fn symlink(target: &Path, link: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link)
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_file(target, link)
    }
}

/// Hold an exclusive lock on the file at `path` while the returned file lives
/// (blocking until it is free).
///
/// # Errors
/// When the file cannot be opened or locked.
pub fn exclusive_lock(path: &Path) -> std::io::Result<File> {
    let f = File::options().create(true).truncate(false).write(true).open(path)?;
    f.lock()?;
    Ok(f)
}

/// The local time as a run dir's name: `%Y%m%d-%H%M%S`.
#[must_use]
pub fn stamp() -> String {
    chrono::Local::now().format("%Y%m%d-%H%M%S").to_string()
}

/// Every entry under `dir` (files, dirs, links — links not followed), sorted.
#[must_use]
pub fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                todo.push(p.clone());
            }
            out.push(p);
        }
    }
    out.sort();
    out
}

/// `d` made owner-only (`0700`), as the kernels' `sys` modules judge a home: the
/// user-home store refuses one that is not.
///
/// # Errors
/// The OS's refusal (or, on Windows, `icacls`').
pub fn make_private(d: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if d.is_dir() { 0o700 } else { 0o600 };
        std::fs::set_permissions(d, std::fs::Permissions::from_mode(mode))?;
        Ok(())
    }
    #[cfg(windows)]
    {
        let who = std::process::Command::new("whoami").args(["/user", "/fo", "csv", "/nh"]).output()?;
        let who = String::from_utf8_lossy(&who.stdout);
        let sid = who.trim().rsplit(',').next().unwrap_or("").trim_matches('"').to_string();
        let grant = if d.is_dir() { format!("*{sid}:(OI)(CI)F") } else { format!("*{sid}:F") };
        let ok = std::process::Command::new("icacls")
            .arg(d)
            .args(["/inheritance:r", "/grant:r", &grant])
            .output()?
            .status
            .success();
        if ok {
            Ok(())
        } else {
            Err(std::io::Error::other(format!("icacls refused {}", d.display())))
        }
    }
}

/// `d` and every missing parent made owner-only, as the home store wants every level.
///
/// # Errors
/// The OS's refusal.
pub fn private_dirs(d: &Path) -> std::io::Result<()> {
    let mut missing: Vec<PathBuf> = Vec::new();
    let mut at = d.to_path_buf();
    while !at.exists() {
        missing.push(at.clone());
        match at.parent() {
            Some(p) => at = p.to_path_buf(),
            None => break,
        }
    }
    for m in missing.iter().rev() {
        std::fs::create_dir(m)?;
        make_private(m)?;
    }
    Ok(())
}

/// A throwaway `FANTASTIC_HOME`: a binary's user-home template store reads it, else
/// `~/.fantastic`, and a test must never touch the owner's real home.
///
/// # Errors
/// When the dir cannot be made owner-only.
pub fn throwaway_home() -> std::io::Result<PathBuf> {
    let h = mkdtemp("fc-e2e-home-")?;
    make_private(&h)?;
    Ok(h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temp_dirs_are_fresh_and_walked() {
        let a = mkdtemp("e2e-unit-").unwrap();
        let b = mkdtemp("e2e-unit-").unwrap();
        assert_ne!(a, b);
        std::fs::create_dir(a.join("d")).unwrap();
        std::fs::write(a.join("d/f"), "x").unwrap();
        let names: Vec<_> = walk(&a).iter().map(|p| p.strip_prefix(&a).unwrap().to_path_buf()).collect();
        assert_eq!(names, [PathBuf::from("d"), PathBuf::from("d/f")]);
        std::fs::remove_dir_all(&a).unwrap();
        std::fs::remove_dir_all(&b).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_group_is_stopped_whole() {
        let mut cmd = std::process::Command::new("sh");
        cmd.args(["-c", "sleep 30 & sleep 30; wait"]);
        let mut child = group_std(&mut cmd).spawn().unwrap();
        let pid = child.id();
        assert!(pid_alive(pid));
        assert!(!reaped(pid));
        stop_group(pid);
        let st = child.wait().unwrap();
        assert!(!st.success());
        kill_group(pid);
        // a zombie is gone to `reaped`, while `pid_alive` still sees it
        let mut cmd = std::process::Command::new("sh");
        cmd.args(["-c", "exit 0"]);
        let mut z = group_std(&mut cmd).spawn().unwrap();
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !reaped(z.id()) {
            assert!(std::time::Instant::now() < end, "never reaped");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(z.wait().is_err(), "already reaped: nothing left to wait for");
    }

    #[test]
    fn a_lock_is_held_and_released() {
        let d = mkdtemp("e2e-unit-lock-").unwrap();
        let p = d.join("l");
        {
            let _held = exclusive_lock(&p).unwrap();
            let other = File::options().write(true).open(&p).unwrap();
            assert!(other.try_lock().is_err());
        }
        let other = File::options().write(true).open(&p).unwrap();
        assert!(other.try_lock().is_ok());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn stamps_name_a_second() {
        let s = stamp();
        assert_eq!(s.len(), 15);
        assert_eq!(&s[8..9], "-");
    }
}
