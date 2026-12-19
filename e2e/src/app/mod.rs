//! THE DESKTOP APP'S E2E (#779 wave 6) — the two CI drivers of the built app, as
//! `fantastic-e2e` subcommands (they are not suite tests: CI runs them on the app it
//! just built or installed, on every OS):
//!
//! * [`e2e`] — `app-e2e --app <fantastic-app>`: the built app on a folder's canvas, end
//!   to end. Linux drives the window with WebDriver (`tauri-driver` over WebKitWebDriver,
//!   [`crate::webdriver`]); macOS and Windows launch the app as a plain process and read
//!   its stderr;
//! * [`smoke`] — `app-smoke --root <dir> -- <command>`: an INSTALLED app opens a folder's
//!   canvas.
//!
//! The app runs the folder's canvas kernel in its own process (no subprocess, no CLI) and
//! writes the folder's run file (`<folder>/.fantastic/cli/canvas.yaml`, `{pid, port, url}`)
//! while it serves. What both drivers share: the run-file reader, the wait for the app's
//! canvas ([`served`]) and for its stop ([`stopped`]), the process helpers (a zombie is not
//! alive), a bounded `until`, and the loopback `http_ok`.

pub mod e2e;
pub mod smoke;

use serde_json::{Map, Value};
use std::future::Future;
use std::path::Path;
use std::time::{Duration, Instant};

/// `folder`'s canvas run file (`<folder>/.fantastic/cli/canvas.yaml`), or `None`.
#[must_use]
pub fn canvas_run(folder: &Path) -> Option<Map<String, Value>> {
    flat_yaml(&folder.join(".fantastic").join("cli").join("canvas.yaml"))
}

/// The canvas the app `app_pid` serves for `folder`, within 60 s: its run file names that
/// pid (the app itself: no subprocess) and its `url` answers 200.
///
/// # Errors
/// No run file naming the app within 60 s, or its url does not answer within 30 s.
pub async fn served(folder: &Path, app_pid: u32) -> crate::Result<Map<String, Value>> {
    let name = folder
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let run = until(
        &format!("{name}'s run file naming the app {app_pid}"),
        || async {
            Ok(canvas_run(folder)
                .filter(|r| r.get("pid").and_then(Value::as_u64) == Some(u64::from(app_pid))))
        },
        60.0,
    )
    .await?;
    let url = run
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    until(
        &format!("{name}'s canvas {url} answers 200"),
        || async { Ok(http_ok(&url).await.then_some(())) },
        30.0,
    )
    .await?;
    Ok(run)
}

/// The canvas `run` (a run file the app wrote) stopped with the app, within 20 s: its url
/// no longer answers and, when the quit was orderly, `folder`'s run file is gone.
///
/// # Errors
/// The canvas still answers, or (orderly) the run file is still there.
pub async fn stopped(folder: &Path, run: &Map<String, Value>, orderly: bool) -> crate::Result<()> {
    let url = run
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    until(
        &format!("the canvas {url} stops with the app"),
        || async { Ok((!http_ok(&url).await).then_some(())) },
        20.0,
    )
    .await?;
    if orderly {
        until(
            "the run file removed at the orderly quit",
            || async { Ok(canvas_run(folder).is_none().then_some(())) },
            20.0,
        )
        .await?;
    }
    Ok(())
}

/// A flat `key: value` YAML file (a run file), or `None` while it is absent. A value of
/// digits is a number, a quoted one is unquoted; indented, comment and list lines are skipped.
#[must_use]
pub fn flat_yaml(p: &Path) -> Option<Map<String, Value>> {
    let text = std::fs::read(p).ok()?;
    Some(flat_of(&String::from_utf8_lossy(&text)))
}

/// [`flat_yaml`] of a text.
#[must_use]
pub fn flat_of(text: &str) -> Map<String, Value> {
    let mut out = Map::new();
    for line in text.lines() {
        if !line.contains(':') || line.starts_with([' ', '#', '-']) {
            continue;
        }
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let mut v = v.trim();
        let b = v.as_bytes();
        if b.len() >= 2 && b[0] == b[b.len() - 1] && (b[0] == b'\'' || b[0] == b'"') {
            v = &v[1..v.len() - 1];
        }
        let digits = !v.is_empty() && v.bytes().all(|c| c.is_ascii_digit());
        let val = if digits {
            v.parse::<u64>()
                .map_or_else(|_| Value::String(v.to_string()), Value::from)
        } else {
            Value::String(v.to_string())
        };
        out.insert(k.trim().to_string(), val);
    }
    out
}

/// `check()` until it answers `Some`, at most `timeout` s, polling every half second; its
/// value. A wait that runs out is an error naming `what`.
///
/// # Errors
/// What `check` fails with, or the deadline.
pub async fn until<T, F, Fut>(what: &str, mut check: F, timeout: f64) -> crate::Result<T>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = crate::Result<Option<T>>>,
{
    let end = Instant::now() + Duration::from_secs_f64(timeout);
    loop {
        if let Some(v) = check().await? {
            return Ok(v);
        }
        if Instant::now() > end {
            return Err(format!("{what}: not within {timeout:.0} s").into());
        }
        // NO EVENT: `check` reads the app's state (a process, a file, a call) with no push to the run
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// `Err(what)` unless `ok`.
///
/// # Errors
/// When `ok` is false.
pub fn need(ok: bool, what: impl Into<String>) -> crate::Result<()> {
    if ok {
        Ok(())
    } else {
        Err(what.into().into())
    }
}

/// Does `url` (the loopback http face of a run file) answer 200? Never through a proxy:
/// the client speaks to 127.0.0.1 only.
pub async fn http_ok(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let (host, path) = rest
        .split_once('/')
        .map_or((rest, "/".to_string()), |(h, p)| (h, format!("/{p}")));
    let Some((name, port)) = host.rsplit_once(':') else {
        return false;
    };
    if name != "127.0.0.1" && name != "localhost" {
        return false;
    }
    let Ok(port) = port.parse::<u16>() else {
        return false;
    };
    crate::http::request(port, "GET", &path, &[], b"", Duration::from_secs(5))
        .await
        .is_ok_and(|r| r.status == 200)
}

/// A live process: a zombie (exited, not yet reaped) is not one.
#[must_use]
pub fn pid_alive(pid: u32) -> bool {
    #[cfg(target_os = "linux")]
    {
        proc_stat(pid).is_some_and(|(state, _)| state != 'Z' && state != 'X')
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        ps(pid, "stat").is_some_and(|s| !s.starts_with('Z'))
    }
    #[cfg(windows)]
    {
        crate::oslayer::pid_alive(pid)
    }
}

/// Linux: `(state, ppid)` from `/proc`, or `None` when there is no such process.
#[must_use]
pub fn proc_stat(pid: u32) -> Option<(char, u32)> {
    let raw = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    parse_stat(&raw)
}

/// `(state, ppid)` of a `/proc/<pid>/stat` line (the command may hold spaces and parens).
#[must_use]
pub fn parse_stat(raw: &str) -> Option<(char, u32)> {
    let rest = &raw[raw.rfind(')')? + 2..];
    let mut f = rest.split_whitespace();
    Some((f.next()?.chars().next()?, f.next()?.parse().ok()?))
}

/// macOS: one `ps` field of `pid`, or `None` when there is no such process.
#[must_use]
pub fn ps(pid: u32, field: &str) -> Option<String> {
    let out = std::process::Command::new("ps")
        .args(["-o", &format!("{field}="), "-p", &pid.to_string()])
        .output()
        .ok()?;
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!s.is_empty()).then_some(s)
}

/// `pid` is `root` or one of its descendants (POSIX).
#[must_use]
pub fn descends_from(mut pid: u32, root: u32) -> bool {
    for _ in 0..64 {
        if pid == root {
            return true;
        }
        if pid <= 1 {
            return false;
        }
        #[cfg(target_os = "linux")]
        let parent = proc_stat(pid).map(|s| s.1);
        #[cfg(not(target_os = "linux"))]
        let parent = ps(pid, "ppid").and_then(|s| s.parse::<u32>().ok());
        match parent {
            Some(p) => pid = p,
            None => return false,
        }
    }
    false
}

/// Kill `pid` now (and its tree on Windows). A process already gone is not an error.
pub fn kill(pid: u32) {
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
            .args(["/F", "/T", "/PID", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
}

/// Quit the app the way its OS does: SIGTERM (systemd, `cage`, a logout) on POSIX; on
/// Windows WM_CLOSE to its windows (the title bar's close). WebDriver's own close is no
/// quit: WebKitWebDriver kills the app with no signal it can answer.
///
/// # Errors
/// On Windows: the app has no visible window.
pub fn quit_app(pid: u32) -> crate::Result<()> {
    #[cfg(unix)]
    {
        crate::oslayer::stop_one(pid);
        Ok(())
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{HWND, LPARAM};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            EnumWindows, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE,
        };
        struct Seen {
            pid: u32,
            found: Vec<HWND>,
        }
        unsafe extern "system" fn each(hwnd: HWND, lparam: LPARAM) -> i32 {
            // SAFETY: `lparam` is the `Seen` passed to EnumWindows below, alive for the call.
            let seen = unsafe { &mut *(lparam as *mut Seen) };
            let mut owner = 0u32;
            // SAFETY: a window handle the enumeration gave, and a local out-parameter.
            unsafe { GetWindowThreadProcessId(hwnd, &mut owner) };
            // SAFETY: as above.
            if owner == seen.pid && unsafe { IsWindowVisible(hwnd) } != 0 {
                seen.found.push(hwnd);
            }
            1
        }
        let mut seen = Seen {
            pid,
            found: Vec::new(),
        };
        // SAFETY: the callback only reads `seen`, which outlives the call.
        unsafe { EnumWindows(Some(each), std::ptr::addr_of_mut!(seen) as LPARAM) };
        need(
            !seen.found.is_empty(),
            format!("no window of the app {pid}"),
        )?;
        for h in seen.found {
            // SAFETY: a post of WM_CLOSE to a window handle just enumerated.
            unsafe { PostMessageW(h, WM_CLOSE, 0, 0) };
        }
        Ok(())
    }
}

/// How a process ended, as a person reads it (a Windows NTSTATUS in hex).
#[must_use]
pub fn exit_status(code: Option<i32>) -> String {
    match code {
        None => "still running".into(),
        Some(c) if cfg!(windows) && !(0..256).contains(&c) => {
            format!("with {c} (0x{:08X})", c as u32)
        }
        Some(c) => format!("with {c}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flat_run_file_reads_numbers_and_quotes() {
        let m = flat_of("pid: 4242\nurl: \"http://127.0.0.1:5000/\"\nname: 'a b'\n  nested: 1\n# c\n- x\nport: 0x\nempty:\n");
        assert_eq!(m["pid"], 4242);
        assert_eq!(m["url"], "http://127.0.0.1:5000/");
        assert_eq!(m["name"], "a b");
        assert_eq!(m["port"], "0x");
        assert_eq!(m["empty"], "");
        assert!(!m.contains_key("nested") && !m.contains_key("- x"));
        assert!(flat_yaml(Path::new("/no/such/run.yaml")).is_none());
    }

    #[test]
    fn a_proc_stat_line_gives_state_and_parent_past_a_command_with_parens() {
        assert_eq!(
            parse_stat("123 (fantastic (app)) S 77 1 2"),
            Some(('S', 77))
        );
        assert_eq!(parse_stat("9 (x) Z 3 3"), Some(('Z', 3)));
        assert_eq!(parse_stat("garbage"), None);
    }

    #[test]
    fn exits_read_as_a_person_reads_them() {
        assert_eq!(exit_status(None), "still running");
        assert_eq!(exit_status(Some(2)), "with 2");
    }

    #[tokio::test]
    async fn only_a_loopback_200_is_ok() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut b = [0u8; 1024];
            let _ = s.read(&mut b).await;
            let _ = s
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n")
                .await;
        });
        assert!(http_ok(&format!("http://127.0.0.1:{port}/")).await);
        assert!(!http_ok("http://example.com:80/").await);
        assert!(!http_ok("not a url").await);
    }

    #[tokio::test]
    async fn until_names_what_it_waited_for() {
        let e = until(
            "the thing",
            || async { Ok::<Option<()>, crate::Error>(None) },
            0.0,
        )
        .await
        .unwrap_err()
        .to_string();
        assert_eq!(e, "the thing: not within 0 s");
        assert_eq!(until("x", || async { Ok(Some(5)) }, 1.0).await.unwrap(), 5);
    }
}
