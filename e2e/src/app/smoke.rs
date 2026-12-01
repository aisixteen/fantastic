//! THE INSTALLER SMOKE: an INSTALLED desktop app opens a canvas its bundled CLI serves.
//! `installers.yml`'s verify jobs run it on every OS, on a fresh runner (and in
//! `debian:trixie-slim`).
//!
//!     fantastic-e2e app-smoke --root <empty dir> -- <command that starts the app> [args…]
//!
//! The folder `<root>/alpha` is appended to the command, and everything runs with
//! `FANTASTIC_HOME=<root>/home`. The command may wrap the app (`xvfb-run -a`): its last
//! word that is not an option is the app, found on `PATH` when it is a bare name, and the
//! bundled CLI (`fantastic[.exe]`) sits beside it.
//!
//! 1. The bundled CLI starts alpha's canvas (`fantastic canvas`): within 60 s
//!    `alpha/.fantastic/cli/canvas.yaml` names a live pid whose `url` answers 200.
//! 2. The app, launched on alpha, announces that canvas on stderr
//!    (`fantastic-app: the canvas: <url>`, the run file's url) within 60 s.
//! 3. The app stops. macOS and Linux: SIGTERM, the orderly quit, so it is gone within
//!    20 s. Windows: TerminateProcess (`Stop-Process`'s), and the pid must be gone within
//!    10 s.
//! 4. The canvas is still alive and answers; then it is stopped.
//!
//! Prints `SMOKE: PASS` or `SMOKE: FAIL: <why>` (exit 1). A failure also prints the tail of
//! the canvas's log, the `fantastic*` files beside the app's executable, and the app's
//! own output.

use super::{http_ok, need, pid_alive, start_canvas, until};
use crate::browser::host_proc::Proc;
use crate::Result;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::process::Command;

const WINDOWS: bool = cfg!(windows);
const EXE: &str = if WINDOWS { ".exe" } else { "" };

fn say(msg: &str) {
    println!("[smoke] {msg}");
}

fn last_chars(s: &str, n: usize) -> String {
    let c: Vec<char> = s.chars().collect();
    c[c.len().saturating_sub(n)..].iter().collect()
}

/// The app the command starts: its last word that is not an option, resolved on `PATH`
/// when it is a bare name.
fn app_of(command: &[String]) -> Option<PathBuf> {
    let word = command.iter().rev().find(|w| !w.starts_with('-'))?;
    let p = PathBuf::from(word);
    if p.components().count() > 1 || p.is_absolute() {
        return Some(p);
    }
    crate::oslayer::which(word).or(Some(p))
}

/// The app's pid: the launched process itself, or (a wrapper launched it) its descendant
/// running the app's executable (Linux).
fn app_pid(launched: u32, app: &Path) -> u32 {
    #[cfg(target_os = "linux")]
    {
        let want = app.canonicalize().unwrap_or_else(|_| app.to_path_buf());
        let found = std::fs::read_dir("/proc").ok().and_then(|rd| {
            rd.flatten()
                .filter_map(|e| e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()))
                .find(|pid| super::descends_from(*pid, launched) && std::fs::read_link(format!("/proc/{pid}/exe")).is_ok_and(|x| x == want))
        });
        found.unwrap_or(launched)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = app;
        launched
    }
}

/// What a failed smoke prints.
fn diagnose(canvas_log: &Path, app: Option<&Path>) {
    println!("--- the canvas's log (tail) ---");
    let t = last_chars(&String::from_utf8_lossy(&std::fs::read(canvas_log).unwrap_or_default()), 3000);
    println!("{}", if t.is_empty() { "(empty)" } else { &t });
    if let Some(exe) = app {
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

/// The announced canvas URL in the app's output, once it is there.
fn announced(text: &str) -> Option<String> {
    text.lines().find_map(|l| l.strip_prefix("fantastic-app: the canvas: ")).map(|u| u.trim().to_string())
}

async fn steps(root: &Path, command: &[String], app: &Path, log: &Path, canvas: &mut Option<Proc>) -> Result<()> {
    let home = root.join("home");
    let alpha = root.join("alpha");
    std::fs::create_dir_all(&alpha)?;
    let cli = app.parent().unwrap_or(Path::new(".")).join(format!("fantastic{EXE}"));
    need(cli.is_file(), format!("no fantastic{EXE} beside {}", app.display()))?;

    say("1. the bundled CLI starts alpha's canvas");
    let (p, run) = start_canvas(&cli, &alpha, &home, &root.join("canvas.log")).await?;
    *canvas = Some(p);
    let canvas_pid = run.get("pid").and_then(Value::as_u64).and_then(|p| u32::try_from(p).ok()).unwrap_or(0);
    let canvas_url = run.get("url").and_then(Value::as_str).unwrap_or("").to_string();
    say(&format!("   canvas pid {canvas_pid}, {canvas_url}"));

    say(&format!("2. launch: {} {}; the app announces the canvas", command.join(" "), alpha.display()));
    let out = std::fs::File::create(log)?;
    let mut c = Command::new(&command[0]);
    c.args(&command[1..]).arg(&alpha).env("FANTASTIC_HOME", &home).stdout(out.try_clone()?).stderr(out);
    let mut launched = Proc::spawn(&mut c)?;
    let r = async {
        let cell = std::cell::RefCell::new(&mut launched);
        let url = until(
            "the app's `the canvas:` line",
            || async {
                let text = String::from_utf8_lossy(&std::fs::read(log).unwrap_or_default()).into_owned();
                if let Some(code) = cell.borrow_mut().exited() {
                    return Err(format!("the app exited {code} before it opened the canvas").into());
                }
                Ok(announced(&text))
            },
            60.0,
        )
        .await?;
        need(url == canvas_url, format!("the app opened {url}, the run file says {canvas_url}"))?;
        let launched_pid = launched.pid();
        let app_pid = app_pid(launched_pid, app);
        say(&format!("   app pid {app_pid}"));
        let gone = |launched: &mut Proc| if app_pid == launched_pid { launched.exited().is_some() } else { !pid_alive(app_pid) };
        if WINDOWS {
            say("3. Stop-Process the app (TerminateProcess): gone within 10 s");
            let st = Command::new("taskkill").args(["/PID", &app_pid.to_string(), "/F"]).output().await?;
            need(st.status.success(), format!("taskkill {app_pid}: {}", String::from_utf8_lossy(&st.stderr).trim()))?;
            wait_gone(&mut launched, gone, 10.0).await?;
        } else {
            say("3. SIGTERM, the orderly quit: the app gone within 20 s");
            crate::oslayer::stop_one(app_pid);
            wait_gone(&mut launched, gone, 20.0).await?;
        }
        let code = launched.wait(20.0).await.ok_or_else(|| format!("the launch command {} outlived the app by 20 s", command[0]))?;
        say(&format!("   the launch command exited {code}"));
        Ok::<(), crate::Error>(())
    }
    .await;
    if launched.exited().is_none() {
        crate::oslayer::kill_one(launched.pid());
    }
    r?;

    say("4. the canvas outlives the app, then stops");
    need(pid_alive(canvas_pid), format!("the canvas {canvas_pid} died with the app"))?;
    need(http_ok(&canvas_url).await, format!("the canvas {canvas_url} stopped answering after the app"))?;
    if let Some(mut p) = canvas.take() {
        p.stop().await;
    }
    until("the canvas gone", || async { Ok((!pid_alive(canvas_pid)).then_some(())) }, 20.0).await
}

async fn wait_gone(launched: &mut Proc, gone: impl Fn(&mut Proc) -> bool, secs: f64) -> Result<()> {
    let end = std::time::Instant::now() + Duration::from_secs_f64(secs);
    while !gone(launched) {
        if std::time::Instant::now() >= end {
            return Err(format!("the app gone: not within {secs:.0} s").into());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Ok(())
}

async fn smoke(root: &Path, command: &[String], log: &Path) -> Result<()> {
    let app = app_of(command).ok_or("the command names no app")?;
    let mut canvas: Option<Proc> = None;
    let res = steps(root, command, &app, log, &mut canvas).await;
    if res.is_err() {
        diagnose(&root.join("canvas.log"), Some(&app));
    }
    if let Some(mut p) = canvas {
        p.stop().await;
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

    #[test]
    fn the_app_is_the_commands_last_word_not_an_option() {
        let cmd = |w: &[&str]| w.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
        assert_eq!(app_of(&cmd(&["xvfb-run", "-a", "/usr/bin/fantastic-app"])), Some(PathBuf::from("/usr/bin/fantastic-app")));
        assert_eq!(app_of(&cmd(&["/opt/x/fantastic-app", "--fullscreen"])), Some(PathBuf::from("/opt/x/fantastic-app")));
        assert_eq!(app_of(&cmd(&["--x"])), None);
    }

    #[test]
    fn the_announced_canvas_is_read_from_the_output() {
        assert_eq!(announced("noise\nfantastic-app: the canvas: http://127.0.0.1:9/x \n").as_deref(), Some("http://127.0.0.1:9/x"));
        assert_eq!(announced("fantastic-app: the backdrop: none"), None);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_missing_cli_beside_the_app_fails_naming_it() {
        let d = crate::oslayer::mkdtemp("e2e-unit-smoke-").unwrap();
        let root = d.join("r");
        std::fs::create_dir_all(&root).unwrap();
        let log = root.join("app.log");
        let app = d.join("bin").join("fantastic-app");
        let e = smoke(&root, &[app.display().to_string()], &log).await.unwrap_err().to_string();
        assert!(e.contains("no fantastic beside"), "{e}");
        let _ = std::fs::remove_dir_all(d);
    }
}
