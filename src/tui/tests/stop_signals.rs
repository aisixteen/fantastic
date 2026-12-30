//! HOW THE PROCESS ENDS (#1318), through the real binary: a refused start exits with 2, and a
//! signal stops the kernel in its own order whenever it comes, a hangup included. A clean stop
//! is seen by the state folder's lock file, which only it removes.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

const MODES: [&str; 2] = ["--headless", "mcp"];

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("fc-stop-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    for sub in ["home", "w"] {
        std::fs::create_dir_all(d.join(sub)).unwrap();
    }
    d
}

/// `fantastic MODE` in `t/w`, through `sh -c`: `before` runs first in the same process.
fn start(t: &Path, before: &str, mode: &str) -> Child {
    Command::new("sh")
        .args(["-c", &format!("{before} exec \"$0\" \"$1\"")])
        .args([env!("CARGO_BIN_EXE_fantastic"), mode])
        .current_dir(t.join("w"))
        .env("FANTASTIC_HOME", t.join("home"))
        // held open: `mcp` ends with its stdin
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("the host starts")
}

fn signal(p: &Child, name: &str) {
    let to = p.id().to_string();
    assert!(Command::new("kill")
        .args([name, &to])
        .status()
        .unwrap()
        .success());
}

/// Wait for `ready`, the binary still running.
fn until(p: &mut Child, what: &str, ready: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(60);
    while !ready() {
        if Instant::now() > end || p.try_wait().unwrap().is_some() {
            let _ = p.kill();
            panic!("{what} never came");
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn ended(p: &mut Child) -> ExitStatus {
    let end = Instant::now() + Duration::from_secs(60);
    loop {
        if let Some(s) = p.try_wait().unwrap() {
            return s;
        }
        if Instant::now() > end {
            let _ = p.kill();
            let _ = p.wait();
            panic!("the process never ended");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn lock(t: &Path) -> PathBuf {
    t.join("w/.fantastic/lock.yaml")
}

/// The kernel is up: its MCP channel listens (the last step of a start).
fn up(t: &Path) -> bool {
    fantastic_tui::local::address(&t.join("w/.fantastic/cli"), fantastic_tui::local::MCP).exists()
}

/// The pid the state folder's lock file names.
fn holder(t: &Path) -> Option<u32> {
    let text = std::fs::read_to_string(lock(t)).ok()?;
    text.trim().strip_prefix("pid:")?.trim().parse().ok()
}

/// The MCP channel takes a connection: a dead kernel leaves its socket file, which refuses one.
fn answers(t: &Path) -> bool {
    let at = fantastic_tui::local::address(&t.join("w/.fantastic/cli"), fantastic_tui::local::MCP);
    std::os::unix::net::UnixStream::connect(at).is_ok()
}

/// #1153: a kernel that dies hard (SIGKILL, a power loss) leaves its lock file and its sockets;
/// the next start in the folder takes them over and comes up.
#[test]
fn a_start_after_a_hard_kill_takes_the_folder_over() {
    for mode in MODES {
        let t = scratch(&format!("killed{mode}"));
        let mut dead = start(&t, "", "--headless");
        until(&mut dead, "the kernel", || up(&t));
        signal(&dead, "-KILL");
        ended(&mut dead);
        assert_eq!(holder(&t), Some(dead.id()), "a hard end leaves its lock");

        let mut p = start(&t, "", mode);
        let me = p.id();
        until(&mut p, "the next kernel", || {
            holder(&t) == Some(me) && answers(&t)
        });
        signal(&p, "-TERM");
        let status = ended(&mut p);
        let left = lock(&t).exists();
        let _ = std::fs::remove_dir_all(&t);
        assert_eq!(status.code(), Some(0), "{mode}: {status}");
        assert!(!left, "{mode}: the lock file stayed: no clean stop");
    }
}

#[test]
fn a_refused_headless_start_exits_with_2() {
    let t = scratch("refused");
    std::fs::create_dir_all(t.join("w/.fantastic")).unwrap();
    std::fs::write(t.join("w/.fantastic/root_fields.yaml"), "[not, fields").unwrap();
    let status = ended(&mut start(&t, "", "--headless"));
    let _ = std::fs::remove_dir_all(&t);
    assert_eq!(status.code(), Some(2), "{status}");
}

#[test]
fn a_signal_during_the_boot_stops_what_it_started() {
    for mode in MODES {
        let t = scratch(&format!("boot{mode}"));
        let mut p = start(&t, "", mode);
        until(&mut p, "the boot", || lock(&t).exists());
        signal(&p, "-TERM");
        let status = ended(&mut p);
        let left = lock(&t).exists();
        let _ = std::fs::remove_dir_all(&t);
        assert_eq!(status.code(), Some(0), "{mode}: {status}");
        assert!(!left, "{mode}: the lock file stayed: no clean stop");
    }
}

#[test]
fn a_hangup_is_a_clean_stop_unless_it_was_ignored() {
    for mode in MODES {
        let t = scratch(&format!("hup{mode}"));
        let mut p = start(&t, "", mode);
        until(&mut p, "the kernel", || up(&t));
        signal(&p, "-HUP");
        let status = ended(&mut p);
        let left = lock(&t).exists();
        assert_eq!(status.code(), Some(0), "{mode}: {status}");
        assert!(!left, "{mode}: the lock file stayed: no clean stop");

        // as `nohup` starts it: the kernel outlives its terminal
        let mut p = start(&t, "trap '' HUP;", mode);
        until(&mut p, "the kernel", || up(&t));
        signal(&p, "-HUP");
        std::thread::sleep(Duration::from_millis(500));
        assert!(
            p.try_wait().unwrap().is_none(),
            "{mode}: an ignored hangup ended it"
        );
        signal(&p, "-TERM");
        assert_eq!(ended(&mut p).code(), Some(0), "{mode}");
        let _ = std::fs::remove_dir_all(&t);
    }
}
