//! THE INSTALLER SMOKE: an INSTALLED desktop app boots its kernel, and its bundled sidecar
//! starts a canvas (`smoke.py`). `installers.yml`'s verify jobs run it on every OS, on a
//! fresh runner (and in `debian:trixie-slim`).
//!
//!     fantastic-e2e app-smoke --root <empty dir> -- <command that starts the app> [args…]
//!
//! The folder `<root>/alpha` is appended to the command, and the app runs with
//! `FANTASTIC_HOME=<root>/home`. The command may wrap the app (`xvfb-run -a`): the host's
//! run file must then name a descendant of it.
//!
//! 1. Within 60 s the host's run file (`<home>/app/home.yaml`) names the app's pid, and its
//!    `url` answers HTTP 200.
//! 2. Within 60 s more, `alpha/.fantastic/cli/canvas.yaml` names a live pid whose `url`
//!    answers 200: the home agent ran the bundled `fantastic canvas`.
//! 3. Linux only: within 60 s more the canvas PAGE loads inside the app's window (the Home
//!    page frames every running canvas): `alpha/.fantastic/web/agents/canvas/agent.yaml`
//!    appears with a non-empty `guid`, and a `fantastic send` run in alpha to
//!    `<guid>|view_root` answers, not `unknown_agent`. WebKitGTK once refused the canvas
//!    frame (only the home's port was admitted), so the sidecar served but no page ever
//!    connected. WKWebView and WebView2 never refused it and have no such regression to
//!    catch, so macOS and Windows skip this step rather than add a flake.
//! 4. The app stops. macOS and Linux: SIGTERM, the orderly quit, so the run file must be
//!    gone within 20 s. Windows: TerminateProcess (`Stop-Process`'s), and the pid must be
//!    gone within 10 s.
//! 5. The canvas is still alive and answers; then it is stopped (SIGTERM, or `taskkill /T
//!    /F` on Windows).
//!
//! Prints `SMOKE: PASS` or `SMOKE: FAIL: <why>` (exit 1). A failure also prints, while the
//! app still runs: the home's state for alpha (its row and the home's problem, asked over
//! the home's socket as the Home page asks), the tail of each launch log in
//! `<home>/logs/`, the `fantastic*` files beside the app's executable, and the app's own
//! output.

use super::{descends_from, exe_of, flat_yaml, http_ok, kill, need, pid_alive, until};
use crate::browser::canvas::host_call;
use crate::browser::host_proc::Proc;
use crate::Result;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::process::Command;

const LINUX: bool = cfg!(target_os = "linux");
const WINDOWS: bool = cfg!(windows);
/// Seconds the canvas page gets to connect.
const PAGE_WAIT: f64 = 60.0;

fn say(msg: &str) {
    println!("[smoke] {msg}");
}

fn pid_of(m: &Map<String, Value>) -> Option<u32> {
    m.get("pid").and_then(Value::as_u64).and_then(|p| u32::try_from(p).ok())
}

fn url_of(m: &Map<String, Value>) -> String {
    m.get("url").and_then(Value::as_str).unwrap_or("").to_string()
}

/// `fantastic send` run in `cwd`: the reply as an object, or `{"error": <output tail>}`.
async fn sidecar_send(sidecar: &Path, cwd: &Path, home: &Path, target: &str, payload: &Value) -> Value {
    let mut c = Command::new(sidecar);
    c.args(["send", &json!({"target": target, "payload": payload}).to_string()]).current_dir(cwd).env("FANTASTIC_HOME", home).kill_on_drop(true);
    let out = match tokio::time::timeout(Duration::from_secs(20), c.output()).await {
        Ok(Ok(o)) => o,
        Ok(Err(e)) => return json!({"error": e.to_string()}),
        Err(_) => return json!({"error": "fantastic send: no answer in 20 s"}),
    };
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    match serde_json::from_str::<Value>(&stdout) {
        Ok(v) if v.is_object() => v,
        Ok(_) => json!({"error": format!("not an object: {}", last_chars(&stdout, 500))}),
        Err(_) => {
            let both = format!("{stdout}{}", String::from_utf8_lossy(&out.stderr));
            json!({"error": if both.is_empty() { format!("exit {:?}, no output", out.status.code()) } else { last_chars(&both, 500) }})
        }
    }
}

fn last_chars(s: &str, n: usize) -> String {
    let c: Vec<char> = s.chars().collect();
    c[c.len().saturating_sub(n)..].iter().collect()
}

/// What a failed smoke prints while the app still runs.
async fn diagnose(home: &Path, alpha: &Path, app_exe: Option<&Path>) {
    println!("--- the home's state for alpha ---");
    let run_file = home.join("app").join("home.yaml");
    match flat_yaml(&run_file).and_then(|h| h.get("port").and_then(Value::as_u64)).and_then(|p| u16::try_from(p).ok()) {
        None => println!("(no run file at {})", run_file.display()),
        Some(port) => match host_call(port, "home", json!({"type": "list"})).await {
            Ok(state) => {
                let want = [alpha.display().to_string(), crate::oslayer::absolute(alpha).display().to_string()];
                let rows: Vec<&Value> = state["rows"]
                    .as_array()
                    .map(|rs| {
                        rs.iter()
                            .filter(|r| want.iter().any(|w| r["path"] == w.as_str()) || r["id"].as_str().is_some_and(|i| i.ends_with(&want[0])))
                            .collect()
                    })
                    .unwrap_or_default();
                let mut rest = state.clone();
                if let Some(o) = rest.as_object_mut() {
                    o.remove("rows");
                }
                let shown = serde_json::to_string_pretty(&json!({"alpha's rows": rows, "the home": rest})).unwrap_or_default();
                println!("{}", shown.chars().take(6000).collect::<String>());
            }
            Err(e) => println!("(the home did not answer: {e})"),
        },
    }
    let mut logs: Vec<PathBuf> = std::fs::read_dir(home.join("logs")).map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "log")).collect()).unwrap_or_default();
    logs.sort();
    for f in logs {
        println!("--- {} (tail) ---", f.display());
        let t = last_chars(&String::from_utf8_lossy(&std::fs::read(&f).unwrap_or_default()), 1500);
        println!("{}", if t.is_empty() { "(empty)" } else { &t });
    }
    if let Some(exe) = app_exe {
        println!("--- fantastic* beside {} ---", exe.display());
        let mut files: Vec<PathBuf> = exe
            .parent()
            .and_then(|d| std::fs::read_dir(d).ok())
            .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("fantastic"))).collect())
            .unwrap_or_default();
        files.sort();
        for f in files {
            println!("{:>12}  {}", std::fs::metadata(&f).map_or(0, |m| m.len()), f.display());
        }
    }
}

/// The steps; `started` collects every pid to stop hard at the end.
async fn steps(root: &Path, command: &[String], launched: &mut Proc, started: &mut Vec<u32>, app_exe: &mut Option<PathBuf>) -> Result<()> {
    let home = root.join("home");
    let alpha = root.join("alpha");
    let run_file = home.join("app").join("home.yaml");
    let launched = std::cell::RefCell::new(launched);
    let canvas_file = alpha.join(".fantastic").join("cli").join("canvas.yaml");

    say("1. the host's run file names the app, and its url answers");
    let h = until(
        &format!("the run file {}", run_file.display()),
        || async {
            if let Some(code) = launched.borrow_mut().exited() {
                return Err(format!("the app exited {code} before its run file").into());
            }
            Ok(flat_yaml(&run_file).filter(|h| pid_of(h).is_some() && !url_of(h).is_empty()))
        },
        60.0,
    )
    .await?;
    let app_pid = pid_of(&h).unwrap_or(0);
    started.push(app_pid);
    *app_exe = exe_of(app_pid, command);
    if WINDOWS {
        need(app_pid == launched.borrow().pid(), format!("the run file names pid {app_pid}, the app is {}", launched.borrow().pid()))?;
    } else {
        need(descends_from(app_pid, launched.borrow().pid()), format!("the run file names pid {app_pid}, not the launched {} or its child", launched.borrow().pid()))?;
    }
    let home_url = url_of(&h);
    until(&format!("the home {home_url} answers 200"), || async { Ok(http_ok(&home_url).await.then_some(())) }, 30.0).await?;
    say(&format!("   app pid {app_pid}, home {home_url}"));

    say("2. the bundled sidecar started alpha's canvas");
    let c = until(&format!("the canvas run file {}", canvas_file.display()), || async { Ok(flat_yaml(&canvas_file).filter(|c| pid_of(c).is_some() && !url_of(c).is_empty())) }, 60.0).await?;
    let canvas_pid = pid_of(&c).unwrap_or(0);
    started.push(canvas_pid);
    let canvas_url = url_of(&c);
    until(&format!("the canvas {canvas_url} answers 200"), || async { Ok(http_ok(&canvas_url).await.then_some(())) }, 30.0).await?;
    say(&format!("   canvas pid {canvas_pid}, {canvas_url}"));

    if LINUX {
        say("3. the canvas page loads in the window and its view_root answers");
        let page_file = alpha.join(".fantastic").join("web").join("agents").join("canvas").join("agent.yaml");
        let g = until(
            &format!("the canvas page connects ({}): the window never loaded the canvas frame", page_file.display()),
            || async { Ok(flat_yaml(&page_file).filter(|g| g.get("guid").is_some_and(crate::value::truthy))) },
            PAGE_WAIT,
        )
        .await?;
        let guid = match &g["guid"] {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        let exe = app_exe.clone().ok_or("the app's executable is unknown, so the sidecar cannot be found")?;
        let sidecar = exe.parent().unwrap_or(Path::new(".")).join("fantastic");
        let last = std::sync::Mutex::new(json!({}));
        let target = format!("{guid}|view_root");
        let got = until(
            "view_root answers",
            || async {
                let r = sidecar_send(&sidecar, &alpha, &home, &target, &json!({"type": "reflect"})).await;
                *last.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = r.clone();
                Ok((r.get("error").is_none() && !r.to_string().contains("unknown_agent")).then_some(r))
            },
            30.0,
        )
        .await;
        if let Err(e) = got {
            let l = last.lock().unwrap_or_else(std::sync::PoisonError::into_inner).to_string();
            return Err(format!("{e}; last reply {}", l.chars().take(500).collect::<String>()).into());
        }
        say(&format!("   page guid {guid}, view_root answers"));
    } else {
        say("   (page check is Linux-only: skipped)");
    }

    let launched_pid = launched.borrow().pid();
    if WINDOWS {
        say("4. Stop-Process the app (TerminateProcess): gone within 10 s");
        // the app's pid ONLY (no `/T`: the tree holds the canvas, which must outlive it), and a
        // failed taskkill fails the smoke
        let st = Command::new("taskkill").args(["/PID", &app_pid.to_string(), "/F"]).output().await?;
        need(st.status.success(), format!("taskkill {app_pid}: {}", String::from_utf8_lossy(&st.stderr).trim()))?;
        until("the app gone", || async { Ok(app_gone(app_pid, launched_pid, &launched).then_some(())) }, 10.0).await?;
    } else {
        say("4. SIGTERM, the orderly quit: the app and its run file gone within 20 s");
        crate::oslayer::stop_one(app_pid);
        until("the app gone", || async { Ok(app_gone(app_pid, launched_pid, &launched).then_some(())) }, 20.0).await?;
        until("the run file removed", || async { Ok((!run_file.exists()).then_some(())) }, 20.0).await?;
    }
    let end = std::time::Instant::now() + Duration::from_secs(20);
    // the exit is a SIGCHLD: the wait moves on it; 20 s is the guard
    let mut exits = crate::oslayer::ChildExits::arm();
    let code = loop {
        let exited = launched.borrow_mut().exited();
        if let Some(c) = exited {
            break c;
        }
        let now = std::time::Instant::now();
        if now >= end {
            return Err(format!("the launch command {} outlived the app by 20 s", command[0]).into());
        }
        exits.next(end - now).await;
    };
    say(&format!("   the launch command exited {code}"));

    say("5. the canvas outlives the app, then stops");
    need(pid_alive(canvas_pid), format!("the canvas {canvas_pid} died with the app"))?;
    need(http_ok(&canvas_url).await, format!("the canvas {canvas_url} stopped answering after the app"))?;
    if WINDOWS {
        kill(canvas_pid);
    } else {
        crate::oslayer::stop_one(canvas_pid);
    }
    until("the canvas gone", || async { Ok((!pid_alive(canvas_pid)).then_some(())) }, 20.0).await
}

fn app_gone(app_pid: u32, launched_pid: u32, launched: &std::cell::RefCell<&mut Proc>) -> bool {
    if app_pid == launched_pid {
        launched.borrow_mut().exited().is_some()
    } else {
        !pid_alive(app_pid)
    }
}

async fn smoke(root: &Path, command: &[String], log: &Path) -> Result<()> {
    let home = root.join("home");
    let alpha = root.join("alpha");
    std::fs::create_dir_all(&alpha)?;
    say(&format!("launch: {} {}", command.join(" "), alpha.display()));
    let out = std::fs::File::create(log)?;
    let mut c = Command::new(&command[0]);
    c.args(&command[1..]).arg(&alpha).env("FANTASTIC_HOME", &home).stdout(out.try_clone()?).stderr(out);
    let mut launched = Proc::spawn(&mut c)?;
    let mut started: Vec<u32> = Vec::new();
    let mut app_exe: Option<PathBuf> = None;
    let res = steps(root, command, &mut launched, &mut started, &mut app_exe).await;
    if res.is_err() {
        diagnose(&home, &alpha, app_exe.as_deref()).await;
    }
    for pid in started {
        if pid_alive(pid) {
            kill(pid);
        }
    }
    if launched.exited().is_none() {
        kill(launched.pid());
    }
    res
}

/// `fantastic-e2e app-smoke --root <dir> -- <command…>`: the exit code (0 pass, 1 fail, 2 usage).
#[must_use]
pub fn main(argv: &[String]) -> i32 {
    let mut root = None;
    let mut command: Vec<String> = Vec::new();
    let mut it = argv.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--root" => root = it.next().cloned(),
            "--" => {
                command = it.by_ref().cloned().collect();
            }
            other => {
                eprintln!("app-smoke: unknown argument {other:?}");
                return usage();
            }
        }
    }
    let (Some(root), false) = (root, command.is_empty()) else { return usage() };
    let root = PathBuf::from(root);
    if root.exists() && std::fs::read_dir(&root).is_ok_and(|mut d| d.next().is_some()) {
        eprintln!("app-smoke: {} is not empty", root.display());
        return 2;
    }
    if let Err(e) = std::fs::create_dir_all(&root) {
        eprintln!("app-smoke: {}: {e}", root.display());
        return 2;
    }
    let root = crate::oslayer::absolute(&root);
    let log = root.join("app.log");
    let rt = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("app-smoke: no runtime: {e}");
            return 1;
        }
    };
    rt.block_on(async {
        match smoke(&root, &command, &log).await {
            Ok(()) => {
                println!("SMOKE: PASS");
                0
            }
            Err(e) => {
                println!("SMOKE: FAIL: {e}");
                println!("--- the app's output ---");
                println!("{}", last_chars(&String::from_utf8_lossy(&std::fs::read(&log).unwrap_or_default()), 8000));
                1
            }
        }
    })
}

fn usage() -> i32 {
    eprintln!("usage: fantastic-e2e app-smoke --root <empty dir> -- <command that starts the app> [args…]");
    2
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_is_exit_2() {
        assert_eq!(main(&[]), 2);
        assert_eq!(main(&["--root".into(), "/tmp/x".into()]), 2);
        assert_eq!(main(&["--bogus".into()]), 2);
    }

    #[test]
    fn a_non_empty_root_is_refused() {
        let d = crate::oslayer::mkdtemp("e2e-unit-smoke-").unwrap();
        std::fs::write(d.join("f"), "x").unwrap();
        assert_eq!(main(&["--root".into(), d.display().to_string(), "--".into(), "true".into()]), 2);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_tail_of_a_text_is_its_last_chars() {
        assert_eq!(last_chars("abcdef", 3), "def");
        assert_eq!(last_chars("ab", 9), "ab");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_command_that_exits_before_its_run_file_fails_with_its_output() {
        let d = crate::oslayer::mkdtemp("e2e-unit-smoke-").unwrap();
        let root = d.join("r");
        std::fs::create_dir_all(&root).unwrap();
        let log = root.join("app.log");
        let r = smoke(&root, &["sh".into(), "-c".into(), "echo boom; exit 3".into()], &log).await;
        let e = r.unwrap_err().to_string();
        assert!(e.contains("the app exited 3 before its run file"), "{e}");
        assert!(std::fs::read_to_string(&log).unwrap().contains("boom"));
        let _ = std::fs::remove_dir_all(d);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn sidecar_send_reads_an_object_or_says_why_not() {
        let d = crate::oslayer::mkdtemp("e2e-unit-smoke-").unwrap();
        let ok = d.join("ok.sh");
        std::fs::write(&ok, "#!/bin/sh\necho '{\"a\": 1}'\n").unwrap();
        let bad = d.join("bad.sh");
        std::fs::write(&bad, "#!/bin/sh\necho oops >&2\nexit 1\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        for f in [&ok, &bad] {
            std::fs::set_permissions(f, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert_eq!(sidecar_send(&ok, &d, &d, "t", &json!({})).await, json!({"a": 1}));
        assert!(sidecar_send(&bad, &d, &d, "t", &json!({})).await["error"].as_str().unwrap().contains("oops"));
        let _ = std::fs::remove_dir_all(d);
    }
}
