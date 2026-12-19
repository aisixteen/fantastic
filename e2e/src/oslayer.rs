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

/// `program` on the `PATH`, by its full path (`.exe` on Windows) — the one lookup.
#[must_use]
pub fn which(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| exe(&d.join(program)))
        .find(|p| p.is_file())
}

/// `p` as an absolute path, links resolved on POSIX; on Windows only made absolute, never the
/// `\\?\` form `canonicalize` gives (a child's `current_dir()` and a kernel's registry say it plain).
#[must_use]
pub fn absolute(p: &Path) -> PathBuf {
    let r = if cfg!(windows) {
        std::path::absolute(p).ok()
    } else {
        p.canonicalize().ok()
    };
    r.unwrap_or_else(|| p.to_path_buf())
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

/// [`group_tokio`] for a lane: on Linux the child is also a child subreaper
/// (`PR_SET_CHILD_SUBREAPER`, kept across `exec`), so a process below it whose parent
/// exits is re-parented to the lane, not to pid 1, while the lane lives.
pub fn lane_tokio(cmd: &mut tokio::process::Command) -> &mut tokio::process::Command {
    #[cfg(target_os = "linux")]
    // SAFETY: the closure runs in the forked child before exec and makes one
    // async-signal-safe syscall; it touches no memory of the parent.
    unsafe {
        cmd.pre_exec(|| {
            if libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    group_tokio(cmd)
}

/// Make this process a child subreaper (Linux): an orphan below it is re-parented to
/// it, not to pid 1. Elsewhere a no-op.
///
/// # Errors
/// The `prctl` was refused.
pub fn become_subreaper() -> std::io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        // SAFETY: a process attribute set by syscall; no memory involved.
        if unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) } == -1 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

/// KILL WHAT A FINISHED LANE LEFT: every child of this process whose pid is not in
/// `keep`, and every process below it, by SIGKILL; each child is reaped. With this
/// process a subreaper ([`become_subreaper`]) and each lane one ([`lane_tokio`]), the
/// processes a lane started become children of this process when the lane exits,
/// whatever group or session they moved to. Linux only (`/proc`); elsewhere a no-op.
/// Returns how many processes were signalled.
pub fn kill_strays(keep: &std::collections::HashSet<u32>) -> usize {
    #[cfg(target_os = "linux")]
    {
        let me = std::process::id();
        let mut signalled = 0;
        loop {
            let parents: Vec<(u32, u32)> = std::fs::read_dir("/proc")
                .map(|d| {
                    d.flatten()
                        .filter_map(|e| e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()))
                        .filter_map(|p| crate::app::proc_stat(p).map(|(_, pp)| (p, pp)))
                        .collect()
                })
                .unwrap_or_default();
            let top: Vec<u32> = parents
                .iter()
                .filter(|(p, pp)| *pp == me && !keep.contains(p))
                .map(|(p, _)| *p)
                .collect();
            if top.is_empty() {
                return signalled;
            }
            // the whole tree read in this pass is signalled; a process forked after the
            // read is re-parented to this process when its parent dies, and the next pass
            // finds it
            let mut tree = top.clone();
            let mut i = 0;
            while i < tree.len() {
                let p = tree[i];
                tree.extend(parents.iter().filter(|(_, pp)| *pp == p).map(|(c, _)| *c));
                i += 1;
            }
            for p in &tree {
                kill_one(*p);
            }
            signalled += tree.len();
            for p in &top {
                if let Ok(p) = libc::pid_t::try_from(*p) {
                    let mut status = 0;
                    // SAFETY: a wait on one pid that is this process's child; `status` is a local.
                    unsafe {
                        libc::waitpid(p, &mut status, 0);
                    }
                }
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = keep;
        0
    }
}

/// Ask the group `pid` leads to stop: SIGTERM, or CTRL_BREAK on Windows. A group
/// already gone is not an error.
pub fn stop_group(pid: u32) {
    if pid == 0 {
        return; // a reaped leader: killpg(0) would take this process's own group
    }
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
    if pid == 0 {
        return;
    }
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

/// A CHILD-EXIT WAKE: armed BEFORE a child's `try_wait`, [`ChildExits::next`] returns on
/// the next SIGCHLD (a child of this process ended) — the exit is the event, never a
/// poll. One armed before the check keeps a signal that lands between the check and the
/// wait. The bound is only the failure guard.
pub struct ChildExits {
    #[cfg(unix)]
    sig: Option<tokio::signal::unix::Signal>,
}

impl ChildExits {
    /// Arm the wake (a Tokio runtime with its signal driver is needed on POSIX; without
    /// one the wake is the guard alone).
    #[must_use]
    pub fn arm() -> Self {
        #[cfg(unix)]
        {
            Self {
                sig: tokio::signal::unix::signal(tokio::signal::unix::SignalKind::child()).ok(),
            }
        }
        #[cfg(windows)]
        {
            Self {}
        }
    }

    /// The next child exit, at most `bound`.
    pub async fn next(&mut self, bound: std::time::Duration) {
        #[cfg(unix)]
        {
            match self.sig.as_mut() {
                Some(s) => {
                    let _ = tokio::time::timeout(bound, s.recv()).await;
                }
                None => tokio::time::sleep(bound).await,
            }
        }
        #[cfg(windows)]
        {
            // NO EVENT: Windows has no SIGCHLD; the exit is read on this grain
            tokio::time::sleep(bound.min(std::time::Duration::from_millis(50))).await;
        }
    }
}

/// Is process `pid` alive (ours or not)?
#[must_use]
pub fn pid_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        let Ok(p) = libc::pid_t::try_from(pid) else {
            return false;
        };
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
        let Ok(p) = libc::pid_t::try_from(pid) else {
            return true;
        };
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
    let f = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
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
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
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
        let who = std::process::Command::new("whoami")
            .args(["/user", "/fo", "csv", "/nh"])
            .output()?;
        let who = String::from_utf8_lossy(&who.stdout);
        let sid = who
            .trim()
            .rsplit(',')
            .next()
            .unwrap_or("")
            .trim_matches('"')
            .to_string();
        let grant = if d.is_dir() {
            format!("*{sid}:(OI)(CI)F")
        } else {
            format!("*{sid}:F")
        };
        let ok = std::process::Command::new("icacls")
            .arg(d)
            .args(["/inheritance:r", "/grant:r", &grant])
            .output()?
            .status
            .success();
        if ok {
            Ok(())
        } else {
            Err(std::io::Error::other(format!(
                "icacls refused {}",
                d.display()
            )))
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

/// A directory copied whole, `__pycache__` left out (a bundle the page loader reads).
///
/// # Errors
/// The OS's refusal.
pub fn copy_tree(src: &Path, dst: &Path) -> std::io::Result<()> {
    copy_tree_skipping(src, dst, &["__pycache__"])
}

/// A directory copied whole, every entry named in `skip` left out (none: a verbatim copy).
///
/// # Errors
/// The OS's refusal.
pub fn copy_tree_skipping(src: &Path, dst: &Path, skip: &[&str]) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for e in std::fs::read_dir(src)?.flatten() {
        if skip.iter().any(|n| e.file_name() == *n) {
            continue;
        }
        let to = dst.join(e.file_name());
        if e.file_type()?.is_dir() {
            copy_tree_skipping(&e.path(), &to, skip)?;
        } else {
            std::fs::copy(e.path(), &to)?;
        }
    }
    Ok(())
}

/// A scenario value that differs by OS — a map `{posix: …, nt: …}` (a shell line: sh's
/// `$((6*7))` and `export` are cmd.exe's `set /a` and `set`) — as this OS's; any other
/// value as it is.
#[must_use]
pub fn for_os(value: &serde_json::Value) -> serde_json::Value {
    if let Some(m) = value.as_object() {
        if m.len() == 2 && m.contains_key("posix") && m.contains_key("nt") {
            return m[if cfg!(windows) { "nt" } else { "posix" }].clone();
        }
    }
    value.clone()
}

/// A file another process may be replacing at this moment (a kernel's atomic save).
/// Windows refuses the open while the writer's rename lands — a sharing violation — so
/// it is opened again; POSIX never refuses.
///
/// # Errors
/// The file cannot be read.
pub fn read_text(path: &Path) -> std::io::Result<String> {
    for _ in 0..100 {
        match std::fs::read_to_string(path) {
            // NO EVENT: a Windows sharing violation clears with no notice; the read is retried
            Err(e) if cfg!(windows) && e.kind() == std::io::ErrorKind::PermissionDenied => {
                std::thread::sleep(std::time::Duration::from_millis(20))
            }
            r => return r,
        }
    }
    std::fs::read_to_string(path)
}

/// A file's text as lossy UTF-8; empty when it cannot be read.
#[must_use]
pub fn read_lossy(path: &Path) -> String {
    std::fs::read(path)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
}

/// Kill ONE process (not its group, not its tree) now: SIGKILL, or `TerminateProcess` on
/// Windows (`taskkill /F` with no `/T`). Pid 0 and a process already gone are no-ops.
pub fn kill_one(pid: u32) {
    if pid == 0 {
        return;
    }
    #[cfg(unix)]
    {
        if let Ok(p) = libc::pid_t::try_from(pid) {
            // SAFETY: SIGKILL to one pid; no memory involved.
            unsafe {
                libc::kill(p, libc::SIGKILL);
            }
        }
    }
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("taskkill")
            .args(["/F", "/PID", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
}

/// Ask ONE process (not its group) to stop cleanly: its SIGTERM.
pub fn stop_one(pid: u32) {
    #[cfg(unix)]
    {
        if let Ok(p) = libc::pid_t::try_from(pid) {
            // SAFETY: signalling a child we spawned, by pid.
            unsafe {
                libc::kill(p, libc::SIGTERM);
            }
        }
    }
    #[cfg(not(unix))]
    stop_group(pid);
}

/// A stand-in program `name` in `directory` that prints `mark`, then echoes its input
/// back line by line until EOF — found on PATH like the real one (a `sh` script on POSIX,
/// a `.cmd` running the harness's python on Windows). Returns the file it made.
///
/// # Errors
/// The file cannot be written.
pub fn fake_command(directory: &Path, name: &str, mark: &str) -> crate::Result<PathBuf> {
    if cfg!(windows) {
        let echo = "import sys; [print(l, end='', flush=True) for l in sys.stdin]";
        let fake = directory.join(format!("{name}.cmd"));
        std::fs::write(
            &fake,
            format!(
                "@echo off\r\necho {mark}\r\n\"{}\" -u -c \"{echo}\"\r\n",
                crate::pyexec::python()?.display()
            ),
        )?;
        return Ok(fake);
    }
    let fake = directory.join(name);
    std::fs::write(&fake, format!("#!/bin/sh\necho {mark}\nexec cat\n"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(fake)
}

/// `%CPU` (one core = 100) summed over the rows of a `ps -A -o pcpu=,args=` listing whose
/// command line holds every needle.
#[must_use]
pub fn cpu_sum(ps: &str, needles: &[&str]) -> f64 {
    ps.lines()
        .filter(|r| !r.trim().is_empty() && needles.iter().all(|n| r.contains(n)))
        .filter_map(|r| r.split_whitespace().next()?.parse::<f64>().ok())
        .sum()
}

/// `%CPU` summed over every process whose command line holds all of `needles`, read
/// without blocking the runtime (`ps` through tokio, bounded); 0 on Windows.
pub async fn cpu_percent(needles: &[&str]) -> f64 {
    if cfg!(windows) {
        return 0.0;
    }
    let run = tokio::process::Command::new("ps")
        .args(["-A", "-o", "pcpu=,args="])
        .kill_on_drop(true)
        .output();
    match tokio::time::timeout(std::time::Duration::from_secs(10), run).await {
        Ok(Ok(o)) => cpu_sum(&String::from_utf8_lossy(&o.stdout), needles),
        _ => 0.0,
    }
}

/// Every one of `rels` is a file under `state`.
#[must_use]
pub fn has_all(state: &Path, rels: &[&str]) -> bool {
    rels.iter().all(|r| state.join(r).is_file())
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
        let names: Vec<_> = walk(&a)
            .iter()
            .map(|p| p.strip_prefix(&a).unwrap().to_path_buf())
            .collect();
        assert_eq!(names, [PathBuf::from("d"), PathBuf::from("d/f")]);
        std::fs::remove_dir_all(&a).unwrap();
        std::fs::remove_dir_all(&b).unwrap();
    }

    #[test]
    fn a_tree_is_copied_without_pycache() {
        let a = mkdtemp("e2e-unit-cp-").unwrap();
        let b = mkdtemp("e2e-unit-cp-").unwrap();
        std::fs::create_dir_all(a.join("d/__pycache__")).unwrap();
        std::fs::write(a.join("d/f"), "x").unwrap();
        std::fs::write(a.join("d/__pycache__/c"), "y").unwrap();
        copy_tree(&a, &b.join("o")).unwrap();
        assert!(b.join("o/d/f").is_file() && !b.join("o/d/__pycache__").exists());
        copy_tree_skipping(&a, &b.join("v"), &[]).unwrap();
        assert!(b.join("v/d/__pycache__/c").is_file());
        let _ = (std::fs::remove_dir_all(a), std::fs::remove_dir_all(b));
    }

    #[test]
    fn the_os_value_cpu_and_fake_command_helpers() {
        let v = serde_json::json!({"posix": "a", "nt": "b"});
        assert_eq!(
            for_os(&v),
            serde_json::json!(if cfg!(windows) { "b" } else { "a" })
        );
        assert_eq!(for_os(&serde_json::json!("x")), serde_json::json!("x"));
        assert_eq!(cpu_sum(" 1.5 chrome --type=gpu-process headless\n 2.0 chrome --type=renderer headless\n 3.0 x --type=gpu-process headless\n", &["--type=gpu-process", "headless"]), 4.5);
        let d = mkdtemp("e2e-unit-fake-").unwrap();
        let f = fake_command(&d, "claude", "MARK").unwrap();
        assert!(std::fs::read_to_string(f).unwrap().contains("echo MARK"));
        assert_eq!(read_lossy(&d.join("none")), "");
        let _ = std::fs::remove_dir_all(d);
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
            // NO EVENT: this test reads `reaped` itself, the subject, on its grain
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            z.wait().is_err(),
            "already reaped: nothing left to wait for"
        );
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
