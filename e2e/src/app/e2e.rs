//! THE APP E2E: the built desktop app on a canvas, end to end (`fantastic-e2e app-e2e`).
//!
//!     fantastic-e2e app-e2e --app <fantastic-app[.exe]>
//!
//! The app runs alpha's canvas kernel in its own process (no CLI, no subprocess): alpha's
//! lock names the app's pid. Prints `E2E-VERDICT: PASS|FAIL`; the run's files are in
//! `e2e/runs/app-e2e/<stamp>/`.
//!
//! Linux drives the window with WebDriver (`tauri-driver` over WebKitWebDriver).
//! macOS and Windows run without WebDriver: the app is launched as a plain process and
//! read on stderr (`plain`).
//!
//! * macOS has no WKWebView driver.
//! * On Windows, msedgedriver can't reach the app's WebView2. Launched by msedgedriver, the
//!   app refuses the argv it adds (exit 2; `args::parse` stays strict). Attached to, it has
//!   no debugger: WebView2's browser process never got `--remote-debugging-port`, from
//!   `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` (run 39330272032) or from the
//!   `HKCU\Software\Policies\Microsoft\Edge\WebView2\AdditionalBrowserArguments` override
//!   (run 39365531873). Its command line carried only wry's arguments, and the app has no
//!   test-only path.
//!
//! So on macOS and Windows the page itself isn't driven: the window's canvas is the one
//! the app announces on stderr, and the shell's flag and fullscreen are Linux's. The
//! canvas page's DOM is driven by the CLI e2e in Chrome. Every OS checks the refusals:
//! fullscreen with nothing to open, and a target that is not a folder, exit 1 naming why.

use super::{exit_status, need, pid_alive, quit_app, served, stopped, until};
use crate::browser::canvas::canvas_state;
use crate::browser::host_proc::Proc;
use crate::webdriver::{tail, Driver, Session};
use crate::Result;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use tokio::process::Command;

const LINUX: bool = cfg!(target_os = "linux");
const MACOS: bool = cfg!(target_os = "macos");
const WINDOWS: bool = cfg!(windows);
const DRIVER_PORT: u16 = 4444;

/// `(os, webview)` as the app's shell flag names them.
const fn os_webview() -> (&'static str, &'static str) {
    if WINDOWS {
        ("windows", "webview2")
    } else if MACOS {
        ("macos", "wkwebview")
    } else {
        ("linux", "webkitgtk")
    }
}

fn say(msg: &str) {
    println!("[app-e2e] {msg}");
}

const SHELL_JS: &str = "const f = globalThis.__FANTASTIC_SHELL__;
return f === undefined ? null : {name: f.name, os: f.os, webview: f.webview, backdrop: f.backdrop,
  frozen: Object.isFrozen(f)};";

// The canvas page has loaded: its module ran and mounted something beside its script.
const PAGE_LOADED_JS: &str = "return document.readyState === 'complete' && document.body !== null
  && [...document.body.children].some(e => e.tagName !== 'SCRIPT');";

struct Run {
    app: PathBuf,
    root: PathBuf,
    home_dir: PathBuf,
    alpha: PathBuf,
    /// A file, not a folder: the refused target.
    beta: PathBuf,
}

impl Run {
    fn new(app: PathBuf, root: PathBuf) -> Result<Self> {
        let (alpha, beta) = (root.join("alpha"), root.join("beta.txt"));
        std::fs::create_dir_all(&alpha)?;
        std::fs::write(&beta, "not a folder")?;
        Ok(Self {
            app,
            home_dir: root.join("home"),
            root,
            alpha,
            beta,
        })
    }

    fn cmd(&self, program: &Path) -> Command {
        let mut c = Command::new(program);
        c.env("FANTASTIC_HOME", &self.home_dir);
        c
    }

    /// The canvas the app serves answers: its canvas agent's state.
    async fn canvas_answers(run: &Map<String, Value>) -> Result<()> {
        let port = u16::try_from(run["port"].as_u64().unwrap_or(0))?;
        let r = canvas_state(port, crate::browser::canvas::CANVAS).await?;
        need(
            r.is_object() && r.get("error").is_none(),
            format!("its canvas's state: {r}"),
        )
    }
}

/// The launches every OS refuses: `--fullscreen` with nothing to open, and a target that is
/// not a folder. Each exits 1 within 20 s and names why on stderr.
async fn refusals(run: &Run) -> Result<()> {
    let beta = run.beta.display().to_string();
    for (name, args, why) in [
        (
            "nothing",
            vec!["--fullscreen".to_string()],
            "nothing to open".to_string(),
        ),
        (
            "not-a-folder",
            vec!["--fullscreen".to_string(), beta.clone()],
            format!("{beta} is not a folder"),
        ),
    ] {
        let (mut p, err) = launch(run, &args, name)?;
        let code = p.wait(20.0).await;
        let text = std::fs::read_to_string(&err).unwrap_or_default();
        if code.is_none() {
            crate::oslayer::kill_one(p.pid());
        }
        need(
            code == Some(1),
            format!(
                "{name}: the app exited {}, not 1: {text}",
                exit_status(code)
            ),
        )?;
        need(
            text.contains(&why),
            format!("{name}: stderr does not name {why:?}: {text}"),
        )?;
    }
    Ok(())
}

// ── WebDriver (Linux) ────────────────────────────────────────────────────────

/// The window shows `want` and the canvas page loaded, within 60 s.
async fn on_canvas(wd: &Session, want: &str) -> Result<()> {
    until(
        &format!("the window on {want}"),
        || async { Ok((wd.url().await? == want).then_some(())) },
        60.0,
    )
    .await?;
    until(
        "the canvas page loads",
        || async {
            let v = wd.read(PAGE_LOADED_JS).await?;
            Ok(crate::value::truthy(&v).then_some(()))
        },
        30.0,
    )
    .await
}

/// The app's pid under the driver: the live process running the app's executable.
#[cfg(target_os = "linux")]
fn app_pid(app: &Path) -> Option<u32> {
    let want = app.canonicalize().ok()?;
    std::fs::read_dir("/proc")
        .ok()?
        .flatten()
        .filter_map(|e| e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()))
        .find(|pid| {
            std::fs::read_link(format!("/proc/{pid}/exe")).is_ok_and(|x| x == want)
                && pid_alive(*pid)
        })
}

#[cfg(not(target_os = "linux"))]
fn app_pid(_app: &Path) -> Option<u32> {
    None
}

/// Linux: the steps through tauri-driver over WebKitWebDriver.
async fn webdriver(run: &Run) -> Result<()> {
    let log = run.root.join("tauri-driver.log");
    let argv = vec![
        "tauri-driver".to_string(),
        "--port".to_string(),
        DRIVER_PORT.to_string(),
    ];
    let envs = vec![
        (
            "FANTASTIC_HOME".to_string(),
            run.home_dir.display().to_string(),
        ),
        // as the WebKitGTK window's: GTK's accessibility bridge crashes the app when its bus goes,
        // and a display started for the run has none that stays
        ("NO_AT_BRIDGE".to_string(), "1".to_string()),
    ];
    let mut driver = Driver::spawn(&argv, DRIVER_PORT, &envs, &[], &log, 30.0).await?;
    let mut wd = Session::new(DRIVER_PORT);
    let res = sessions(run, &mut wd).await;
    if res.is_err() {
        say("the driver's log, last 80 lines (the app's stderr is in it):");
        println!("{}", tail(&log, 80));
    }
    if let Some(e) = wd.end().await {
        say(&e);
    }
    driver.stop().await;
    res
}

async fn start_app(wd: &mut Session, app: &Path, args: &[String]) -> Result<()> {
    wd.start(json!({"tauri:options": {"application": app.display().to_string(), "args": args}}))
        .await
}

/// SIGTERM the app the driver started; it goes within 20 s.
async fn quit_driven(app: &Path) -> Result<()> {
    let pid = until("the app's pid", || async { Ok(app_pid(app)) }, 10.0).await?;
    quit_app(pid)?;
    until(
        "the app gone",
        || async { Ok((!pid_alive(pid)).then_some(())) },
        20.0,
    )
    .await
}

/// A folder opened again is served at the url it had: what the browser keeps for the page (the
/// view, the lists' widths) belongs to that origin.
fn same_url(first: &str, again: &Map<String, Value>) -> Result<()> {
    need(
        !first.is_empty() && again["url"] == first,
        format!("opened again at {}, not at {first}", again["url"]),
    )
}

/// The steps, on one driver.
async fn sessions(run: &Run, wd: &mut Session) -> Result<()> {
    let (os, webview) = os_webview();
    let app = run.app.clone();

    say("1. a session with alpha: the app serves its canvas in its own process; the window shows it");
    start_app(wd, &app, &[run.alpha.display().to_string()]).await?;
    let pid = until("the app's pid", || async { Ok(app_pid(&app)) }, 10.0).await?;
    let p = served(&run.alpha, pid).await?;
    let url = p["url"].as_str().unwrap_or("").to_string();
    on_canvas(wd, &url).await?;
    Run::canvas_answers(&p).await?;

    say("2. the shell's flag");
    let flag = wd.read(SHELL_JS).await?;
    need(
        flag == json!({"name": "tauri", "os": os, "webview": webview, "backdrop": "web", "frozen": true}),
        format!("the flag: {flag}"),
    )?;

    say("3. the orderly quit: SIGTERM; the canvas stops with the app");
    quit_driven(&app).await?;
    stopped(&run.alpha, &p, true).await?;
    let _ = wd.end().await;

    say("4. fullscreen mode on alpha, opened again: the same port, which is part of the page's origin");
    start_app(
        wd,
        &app,
        &["--fullscreen".to_string(), run.alpha.display().to_string()],
    )
    .await?;
    let pid = until("the app's pid", || async { Ok(app_pid(&app)) }, 10.0).await?;
    let p = served(&run.alpha, pid).await?;
    same_url(&url, &p)?;
    on_canvas(wd, &url).await?;
    let rect = until(
        "a fullscreen window",
        || async {
            let r = wd.rect().await?;
            Ok((r["width"] == 1280 && r["height"] == 800).then_some(r))
        },
        20.0,
    )
    .await?;
    say(&format!("   the window: {rect}"));
    let flag = wd.read(SHELL_JS).await?;
    need(
        flag.is_object() && flag["frozen"] == true,
        format!("the fullscreen flag: {flag}"),
    )?;
    quit_driven(&app).await?;
    let _ = wd.end().await;

    say("5. the refusals: nothing to open, a target that is not a folder");
    refusals(run).await
}

// ── macOS and Windows (no WebDriver) ─────────────────────────────────────────

fn launch(run: &Run, args: &[String], name: &str) -> Result<(Proc, PathBuf)> {
    let err = run.root.join(format!("{name}.stderr"));
    let mut c = run.cmd(&run.app);
    c.args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::fs::File::create(&err)?);
    Ok((Proc::spawn(&mut c)?, err))
}

/// The two lines the app prints on stderr: `fantastic-app: the canvas: <url>` and
/// `fantastic-app: the backdrop: <name>`.
fn announcements(text: &str) -> Map<String, Value> {
    let mut got = Map::new();
    for line in text.lines() {
        for key in ["canvas", "backdrop"] {
            if let Some(v) = line.strip_prefix(&format!("fantastic-app: the {key}: ")) {
                got.insert(key.to_string(), json!(v.trim()));
            }
        }
    }
    got
}

async fn announced(p: &mut Proc, err: &Path) -> Result<Map<String, Value>> {
    let p = std::cell::RefCell::new(p);
    until(
        "the app's announcements",
        || async {
            let text = std::fs::read_to_string(err).unwrap_or_default();
            if let Some(code) = p.borrow_mut().exited() {
                return Err(format!("the app exited {code}: {text}").into());
            }
            let got = announcements(&text);
            Ok((got.len() == 2).then_some(got))
        },
        60.0,
    )
    .await
}

/// The backdrop the app announces on this OS (`sys::backdrop`).
async fn backdrop_wanted() -> String {
    if MACOS {
        let v = Command::new("sw_vers")
            .arg("-productVersion")
            .output()
            .await
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default();
        let major: u32 = v
            .split('.')
            .next()
            .and_then(|m| m.parse().ok())
            .unwrap_or(0);
        return if major >= 26 {
            "liquid-glass"
        } else {
            "vibrancy"
        }
        .to_string();
    }
    if windows_build().await >= 22000 {
        "mica"
    } else {
        "none"
    }
    .to_string()
}

/// The Windows build number, from `ver` (0 elsewhere).
async fn windows_build() -> u32 {
    if !WINDOWS {
        return 0;
    }
    let out = Command::new("cmd")
        .args(["/C", "ver"])
        .output()
        .await
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    build_of(&out)
}

/// The build in `Microsoft Windows [Version 10.0.22631.4317]`.
fn build_of(ver: &str) -> u32 {
    ver.split("Version")
        .nth(1)
        .and_then(|v| v.trim().trim_end_matches(']').split('.').nth(2))
        .and_then(|b| b.trim().parse().ok())
        .unwrap_or(0)
}

/// The orderly quit the OS sends: SIGTERM on macOS, WM_CLOSE on Windows.
fn quit_plain(app: &Proc) -> Result<()> {
    quit_app(app.pid())
}

/// macOS and Windows: the steps without WebDriver (see the module docs): argv, the app's
/// stderr announcements and its exit.
async fn plain(run: &Run) -> Result<()> {
    say("1. launch with alpha: the app serves its canvas in its own process; the canvas and the backdrop on stderr");
    let (mut app, err) = launch(run, &[run.alpha.display().to_string()], "first")?;
    let first: Result<String> = async {
        let got = announced(&mut app, &err).await?;
        let p = served(&run.alpha, app.pid()).await?;
        need(
            got["canvas"] == p["url"],
            format!(
                "announced {}, its web record says {}",
                got["canvas"], p["url"]
            ),
        )?;
        Run::canvas_answers(&p).await?;
        let want = backdrop_wanted().await;
        need(
            got["backdrop"] == want,
            format!("the backdrop: {}, want {want}", got["backdrop"]),
        )?;

        say("2. the orderly quit: the OS's own (SIGTERM on macOS, WM_CLOSE on Windows)");
        quit_plain(&app)?;
        let code = app.wait(20.0).await;
        need(
            code == Some(0),
            format!(
                "the app exited {} on the quit: {}",
                exit_status(code),
                std::fs::read_to_string(&err).unwrap_or_default()
            ),
        )?;
        stopped(&run.alpha, &p, true).await?;
        Ok(p["url"].as_str().unwrap_or("").to_string())
    }
    .await;
    if app.exited().is_none() {
        crate::oslayer::kill_one(app.pid());
    }
    let url = first?;

    say("3. alpha opened again: the same port, which is part of the page's origin");
    let (mut app, err) = launch(run, &[run.alpha.display().to_string()], "again")?;
    let again = async {
        announced(&mut app, &err).await?;
        let p = served(&run.alpha, app.pid()).await?;
        same_url(&url, &p)?;
        quit_plain(&app)?;
        app.wait(20.0).await;
        stopped(&run.alpha, &p, true).await
    }
    .await;
    if app.exited().is_none() {
        crate::oslayer::kill_one(app.pid());
    }
    again?;

    say("4. the refusals: nothing to open, a target that is not a folder");
    refusals(run).await
}

/// `fantastic-e2e app-e2e --app <path>`: the exit code (0 pass, 1 fail, 2 usage).
#[must_use]
pub fn main(argv: &[String]) -> i32 {
    let mut app = None;
    let mut it = argv.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--app" => app = it.next().cloned(),
            other => {
                eprintln!("app-e2e: unknown argument {other:?}\nusage: fantastic-e2e app-e2e --app <fantastic-app[.exe]>");
                return 2;
            }
        }
    }
    let Some(app) = app else {
        eprintln!("usage: fantastic-e2e app-e2e --app <fantastic-app[.exe]>");
        return 2;
    };
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("app-e2e: no runtime: {e}");
            return 1;
        }
    };
    rt.block_on(async move {
        let ok = match go(PathBuf::from(app)).await {
            Ok(()) => true,
            Err(e) => {
                say(&format!("FAILED: {e}"));
                false
            }
        };
        println!("E2E-VERDICT: {}", if ok { "PASS" } else { "FAIL" });
        i32::from(!ok)
    })
}

async fn go(app: PathBuf) -> Result<()> {
    let app = crate::oslayer::absolute(&app);
    need(app.is_file(), format!("no app at {}", app.display()))?;
    if LINUX {
        need(
            crate::oslayer::which("tauri-driver").is_some(),
            "tauri-driver is not on PATH",
        )?;
    }
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let root = crate::e2e_root().join("runs").join("app-e2e").join(stamp);
    std::fs::create_dir_all(&root)?;
    let root = crate::oslayer::absolute(&root);
    let run = Run::new(app.clone(), root.clone())?;
    say(&format!("app {}; run {}", app.display(), root.display()));
    if LINUX {
        webdriver(&run).await
    } else {
        plain(&run).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_apps_two_stderr_lines_are_read() {
        let t = "noise\nfantastic-app: the canvas: http://127.0.0.1:5000/canvas_page/file/index.html?canvas=canvas_root \nfantastic-app: the backdrop: mica\n";
        let a = announcements(t);
        assert_eq!(
            (a["canvas"].as_str(), a["backdrop"].as_str()),
            (
                Some("http://127.0.0.1:5000/canvas_page/file/index.html?canvas=canvas_root"),
                Some("mica")
            )
        );
        assert_eq!(announcements("fantastic-app: the canvas: x").len(), 1);
    }

    #[test]
    fn a_windows_build_comes_out_of_ver() {
        assert_eq!(
            build_of("\r\nMicrosoft Windows [Version 10.0.22631.4317]\r\n"),
            22631
        );
        assert_eq!(build_of("nothing"), 0);
    }

    #[test]
    fn the_flag_names_the_os_and_its_webview() {
        let (os, wv) = os_webview();
        assert!(matches!(
            (os, wv),
            ("linux", "webkitgtk") | ("macos", "wkwebview") | ("windows", "webview2")
        ));
    }

    #[tokio::test]
    async fn a_missing_app_fails_naming_it() {
        let e = go(PathBuf::from("/no/such/app"))
            .await
            .unwrap_err()
            .to_string();
        assert!(e.contains("no app at /no/such/app"), "{e}");
    }

    #[test]
    fn usage_is_exit_2() {
        assert_eq!(main(&[]), 2);
        assert_eq!(main(&["--bogus".to_string()]), 2);
    }
}
