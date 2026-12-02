//! THE APP E2E: the built desktop app, on a throwaway home, end to end (`fantastic-e2e app-e2e`).
//!
//!     fantastic-e2e app-e2e --app <fantastic-app[.exe]>
//!
//! `fantastic[.exe]` (the canvas sidecar) must sit beside the app. Prints
//! `E2E-VERDICT: PASS|FAIL`; the run's files are in `e2e/runs/app-e2e/<stamp>/`.
//!
//! Linux drives the window with WebDriver (`tauri-driver` over WebKitWebDriver).
//! macOS and Windows run without WebDriver: the app is launched as a plain process, read
//! on stderr and asked through the home's socket (`plain`).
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
//! So on macOS and Windows the page itself isn't driven: step 2 (the shell's
//! `__FANTASTIC_SHELL__` flag) and step 4's clicks go through the home's API instead, and
//! step 8 (fullscreen) is Linux's. The Home page's DOM is driven by the CLI e2e (E83-E85)
//! in Chrome.
//!
//! Every call to `home` is the page's own path: `user.forward` over
//! `ws://127.0.0.1:<port>/user/ws`, on the port of the host's run file.

use super::{canonical, exit_status, flat_yaml, http_ok, kill, need, pid_alive, quit_app, state_of, until};
use crate::browser::canvas::host_call;
use crate::browser::host_proc::Proc;
use crate::webdriver::{tail, Driver, Session};
use crate::Result;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tokio::process::Command;

const LINUX: bool = cfg!(target_os = "linux");
const MACOS: bool = cfg!(target_os = "macos");
const WINDOWS: bool = cfg!(windows);
const EXE: &str = if WINDOWS { ".exe" } else { "" };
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
  pickFolder: typeof f.pickFolder, frozen: Object.isFrozen(f)};";

// The Home's carousel at rest on the Home: no slide running, at x 0.
const CAROUSEL_STILL_JS: &str = "const c = document.querySelector('#home .carousel');
return c !== null && c.getAnimations().length === 0 && new DOMMatrix(getComputedStyle(c).transform).m41 === 0;";

struct Run {
    app: PathBuf,
    root: PathBuf,
    home_dir: PathBuf,
    alpha: PathBuf,
    beta: PathBuf,
    pids: Vec<u32>,
}

impl Run {
    fn new(app: PathBuf, root: PathBuf) -> Result<Self> {
        // the home kernel creates <home> private itself: never made here
        let (alpha, beta) = (root.join("alpha"), root.join("beta"));
        std::fs::create_dir_all(&alpha)?;
        std::fs::create_dir_all(&beta)?;
        Ok(Self { app, home_dir: root.join("home"), root, alpha, beta, pids: Vec::new() })
    }

    fn run_file(&self) -> PathBuf {
        self.home_dir.join("app").join("home.yaml")
    }

    fn host(&self) -> Option<Map<String, Value>> {
        flat_yaml(&self.run_file())
    }

    fn cmd(&self, program: &Path) -> Command {
        let mut c = Command::new(program);
        c.env("FANTASTIC_HOME", &self.home_dir);
        c
    }

    async fn home(&self, payload: Value) -> Result<Value> {
        let host = self.host().ok_or_else(|| format!("no run file at {}", self.run_file().display()))?;
        let port = host["port"].as_u64().ok_or("the run file has no port")?;
        let r = host_call(u16::try_from(port)?, "home", payload.clone()).await?;
        need(r.is_object() && r.get("error").is_none(), format!("home refused {payload}: {r}"))?;
        Ok(r)
    }

    async fn row(&self, path: &str) -> Result<Option<Value>> {
        let state = self.home(json!({"type": "list"})).await?;
        Ok(state["rows"].as_array().and_then(|rows| rows.iter().find(|r| r["path"] == path)).cloned())
    }

    async fn row_status(&self, path: &str, status: &str, timeout: f64) -> Result<Value> {
        until(&format!("{path} {status}"), || async { Ok(self.row(path).await?.filter(|r| r["status"] == status)) }, timeout).await
    }

    fn canvas_run(&self, folder: &Path) -> Option<Map<String, Value>> {
        flat_yaml(&folder.join(".fantastic").join("cli").join("canvas.yaml"))
    }

    /// `folder` listed `running`, its run file naming a live pid whose url answers.
    async fn running_canvas(&mut self, folder: &Path, timeout: f64) -> Result<Map<String, Value>> {
        self.row_status(&state_of(folder), "running", timeout).await?;
        let name = folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let run = until(&format!("{name}'s canvas.yaml"), || async { Ok(self.canvas_run(folder)) }, 30.0).await?;
        let pid = run.get("pid").and_then(Value::as_u64).and_then(|p| u32::try_from(p).ok());
        need(pid.is_some_and(pid_alive), format!("{name}: {run:?}"))?;
        self.pids.push(pid.unwrap_or(0));
        let url = run.get("url").and_then(Value::as_str).unwrap_or("").to_string();
        until(&format!("{name}'s canvas answers"), || async { Ok(http_ok(&url).await.then_some(())) }, 30.0).await?;
        Ok(run)
    }

    /// A second launch with beta: it exits 0 within 10 s, and the host lists beta.
    async fn hand_over(&self) -> Result<()> {
        let t0 = Instant::now();
        let mut c = self.cmd(&self.app);
        c.arg(&self.beta).kill_on_drop(true);
        let out = tokio::time::timeout(Duration::from_secs(10), c.output()).await.map_err(|_| "the second launch did not exit within 10 s")??;
        let code = out.status.code();
        say(&format!(
            "hand-over exited {} in {:.1} s; stderr: {:?}",
            code.map_or("by a signal".to_string(), |c| c.to_string()),
            t0.elapsed().as_secs_f64(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
        need(code == Some(0), format!("the second launch exited {code:?}: {}", String::from_utf8_lossy(&out.stderr)))?;
        let beta = state_of(&self.beta);
        until("beta listed", || async { self.row(&beta).await }, 60.0).await?;
        Ok(())
    }

    /// P is alive and answers; after a reflect on its kernel and 3 s more, still.
    async fn canvas_survives(&self, run: &Map<String, Value>) -> Result<()> {
        let pid = run["pid"].as_u64().and_then(|p| u32::try_from(p).ok()).unwrap_or(0);
        let url = run["url"].as_str().unwrap_or("");
        need(pid_alive(pid), format!("the canvas {pid} died with the app"))?;
        need(http_ok(url).await, format!("the canvas {url} stopped answering"))?;
        let port = u16::try_from(run["port"].as_u64().unwrap_or(0))?;
        let r = host_call(port, "kernel", json!({"type": "reflect", "tree": "none"})).await?;
        need(r.is_object() && r.get("error").is_none(), format!("its kernel's reflect: {r}"))?;
        // an ABSENCE window: the canvas must OUTLIVE the app; no event says it did not die
        tokio::time::sleep(Duration::from_secs(3)).await;
        need(pid_alive(pid) && http_ok(url).await, "the canvas stopped 3 s after the app")
    }

    fn teardown(&mut self) {
        for f in [self.alpha.clone(), self.beta.clone()] {
            if let Some(pid) = self.canvas_run(&f).and_then(|r| r.get("pid").and_then(Value::as_u64)).and_then(|p| u32::try_from(p).ok()) {
                self.pids.push(pid);
            }
        }
        for pid in self.pids.drain(..) {
            if pid_alive(pid) {
                kill(pid);
            }
        }
    }

    async fn selected(&self, row: Option<&str>) -> Result<bool> {
        let sel = self.home(json!({"type": "list"})).await?["selection"].clone();
        Ok(match row {
            Some(r) => sel == r,
            None => sel.is_null(),
        })
    }
}

// ── WebDriver (Linux) ────────────────────────────────────────────────────────

/// The window shows the run file's url within 60 s.
async fn on_page(wd: &Session, run: &Run) -> Result<Map<String, Value>> {
    let host = until("the host's run file", || async { Ok(run.host()) }, 60.0).await?;
    let want = host["url"].as_str().unwrap_or("").to_string();
    until(&format!("the window on {want}"), || async { Ok((wd.url().await? == want).then_some(())) }, 60.0).await?;
    Ok(host)
}

/// Linux: steps 1-8 through tauri-driver over WebKitWebDriver.
async fn webdriver(run: &mut Run) -> Result<()> {
    let log = run.root.join("tauri-driver.log");
    let argv = vec!["tauri-driver".to_string(), "--port".to_string(), DRIVER_PORT.to_string()];
    let envs = vec![("FANTASTIC_HOME".to_string(), run.home_dir.display().to_string())];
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
    wd.start(json!({"tauri:options": {"application": app.display().to_string(), "args": args}})).await
}

/// Steps 1-8, on one driver.
async fn sessions(run: &mut Run, wd: &mut Session) -> Result<()> {
    let (os, webview) = os_webview();
    let alpha = state_of(&run.alpha);
    let (alpha_dir, app) = (run.alpha.clone(), run.app.clone());

    say("1. a session with alpha: the window shows the Home page");
    start_app(wd, &app, &[alpha_dir.display().to_string()]).await?;
    let host = on_page(wd, run).await?;
    let mut app_pid = host["pid"].as_u64().and_then(|p| u32::try_from(p).ok()).ok_or("the run file has no pid")?;

    say("2. the shell's flag");
    let flag = wd.js(SHELL_JS, &[]).await?;
    need(
        flag == json!({"name": "tauri", "os": os, "webview": webview, "backdrop": "web", "pickFolder": "function", "frozen": true}),
        format!("the flag: {flag}"),
    )?;

    say("3. the argv intent: alpha runs");
    run.running_canvas(&alpha_dir, 60.0).await?;

    say("4. through the page: stop, start, select");
    let row = run.row(&alpha).await?.ok_or("alpha has no row")?["id"].as_str().unwrap_or("").to_string();
    let sel = format!(r#".home-row[data-id="{row}"]"#);
    show_home(wd, run).await?;
    until("alpha's row on the page", || async { wd.find(&sel).await }, 30.0).await?;
    wd.click(&format!(r#"{sel} button[data-intent="stop"]"#)).await?;
    run.row_status(&alpha, "stopped", 30.0).await?;
    until("alpha's run file gone", || async { Ok(run.canvas_run(&alpha_dir).is_none().then_some(())) }, 30.0).await?;
    let start_btn = format!(r#"{sel} button[data-intent="start"]"#);
    until("alpha's start button", || async { wd.find(&start_btn).await }, 15.0).await?;
    wd.click(&start_btn).await?;
    let p = run.running_canvas(&alpha_dir, 30.0).await?;
    let path_sel = format!("{sel} .path");
    until("alpha's row again", || async { wd.find(&path_sel).await }, 15.0).await?;
    wd.click(&path_sel).await?;
    until("alpha selected", || async { Ok(run.selected(Some(&row)).await?.then_some(())) }, 30.0).await?;
    let frame = format!(r#".page[data-id="{row}"] iframe.canvas-frame"#);
    let src = until(
        "alpha's canvas frame",
        || async {
            let v = wd.js("const f = document.querySelector(arguments[0]); return f && f.src;", &[json!(frame)]).await?;
            Ok(crate::value::truthy(&v).then_some(v))
        },
        30.0,
    )
    .await?;
    need(src == p["url"], format!("the frame shows {src}, not {}", p["url"]))?;

    say("5. the hand-over: a second launch with beta");
    run.hand_over().await?;
    let handles = wd.handles().await?;
    need(handles.len() == 1, format!("a second window: {handles:?}"))?;

    say("6. the orderly quit: SIGTERM");
    quit_app(app_pid)?;
    until("the app gone", || async { Ok((!pid_alive(app_pid)).then_some(())) }, 20.0).await?;
    need(!run.run_file().exists(), "the run file outlived the quit: no orderly shutdown")?;
    run.canvas_survives(&p).await?;
    let _ = wd.end().await;

    say("7. a second session, no args: alpha is adopted, and stops");
    start_app(wd, &app, &[]).await?;
    on_page(wd, run).await?;
    run.row_status(&alpha, "running", 60.0).await?;
    show_home(wd, run).await?;
    until("alpha's row on the page", || async { wd.find(&sel).await }, 30.0).await?;
    wd.click(&format!(r#"{sel} button[data-intent="stop"]"#)).await?;
    run.row_status(&alpha, "stopped", 30.0).await?;
    let canvas_pid = p["pid"].as_u64().and_then(|x| u32::try_from(x).ok()).unwrap_or(0);
    until(&format!("the canvas {canvas_pid} gone"), || async { Ok((!pid_alive(canvas_pid)).then_some(())) }, 30.0).await?;
    app_pid = run.host().and_then(|h| h["pid"].as_u64()).and_then(|x| u32::try_from(x).ok()).ok_or("no run file")?;
    quit_app(app_pid)?;
    until("the app gone", || async { Ok((!pid_alive(app_pid)).then_some(())) }, 20.0).await?;
    need(!run.run_file().exists(), "the run file outlived the quit")?;
    let _ = wd.end().await;

    say("8. fullscreen mode: no folder dialog");
    start_app(wd, &app, &["--fullscreen".to_string()]).await?;
    on_page(wd, run).await?;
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
    let flag = wd.js(SHELL_JS, &[]).await?;
    need(flag.is_object() && flag["pickFolder"] == "undefined", format!("the fullscreen flag: {flag}"))?;
    until(
        "the Home page loads",
        || async {
            let v = wd.js("return document.body && document.body.dataset.page", &[]).await?;
            Ok(crate::value::truthy(&v).then_some(()))
        },
        30.0,
    )
    .await?;
    app_pid = run.host().and_then(|h| h["pid"].as_u64()).and_then(|x| u32::try_from(x).ok()).ok_or("no run file")?;
    quit_app(app_pid)?;
    until("the app gone", || async { Ok((!pid_alive(app_pid)).then_some(())) }, 20.0).await?;
    need(!run.run_file().exists(), "the fullscreen run file outlived the quit")?;
    let _ = wd.end().await;
    Ok(())
}

/// The nav pill's Home: an `open` selects the page it opened, and a restart restores the
/// selection, so the Home is not what shows.
async fn show_home(wd: &Session, run: &Run) -> Result<()> {
    until("the nav pill's Home", || async { wd.find("nav.nav-pill .nav-home").await }, 30.0).await?;
    wd.click("nav.nav-pill .nav-home").await?;
    until("the Home shown", || async { Ok(run.selected(None).await?.then_some(())) }, 30.0).await?;
    // the carousel slides to the Home; a click before it lands is off-screen
    until(
        "the Home slid in",
        || async {
            let v = wd.js(CAROUSEL_STILL_JS, &[]).await?;
            Ok(crate::value::truthy(&v).then_some(()))
        },
        15.0,
    )
    .await?;
    Ok(())
}

// ── macOS and Windows (no WebDriver) ─────────────────────────────────────────

fn launch(run: &Run, args: &[String], name: &str) -> Result<(Proc, PathBuf)> {
    let err = run.root.join(format!("{name}.stderr"));
    let mut c = run.cmd(&run.app);
    c.args(args).stdout(std::process::Stdio::null()).stderr(std::fs::File::create(&err)?);
    Ok((Proc::spawn(&mut c)?, err))
}

/// The two lines the app prints on stderr: `fantastic-app: the home: <url>` and
/// `fantastic-app: the backdrop: <name>`.
fn announcements(text: &str) -> Map<String, Value> {
    let mut got = Map::new();
    for line in text.lines() {
        for key in ["home", "backdrop"] {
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
        let v = Command::new("sw_vers").arg("-productVersion").output().await.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
        let major: u32 = v.split('.').next().and_then(|m| m.parse().ok()).unwrap_or(0);
        return if major >= 26 { "liquid-glass" } else { "vibrancy" }.to_string();
    }
    if windows_build().await >= 22000 { "mica" } else { "none" }.to_string()
}

/// The Windows build number, from `ver` (0 elsewhere).
async fn windows_build() -> u32 {
    if !WINDOWS {
        return 0;
    }
    let out = Command::new("cmd").args(["/C", "ver"]).output().await.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    build_of(&out)
}

/// The build in `Microsoft Windows [Version 10.0.22631.4317]`.
fn build_of(ver: &str) -> u32 {
    ver.split("Version").nth(1).and_then(|v| v.trim().trim_end_matches(']').split('.').nth(2)).and_then(|b| b.trim().parse().ok()).unwrap_or(0)
}

/// The orderly quit the OS sends: SIGTERM on macOS, WM_CLOSE on Windows.
fn quit_plain(app: &Proc) -> Result<()> {
    quit_app(app.pid())
}

/// macOS and Windows: steps 1, 3-7 without WebDriver (see the module docs): argv, the
/// app's stderr announcements, the run file and the home's API.
async fn plain(run: &mut Run) -> Result<()> {
    let alpha_dir = run.alpha.clone();
    let alpha = state_of(&alpha_dir);

    say("1. launch with alpha: the home and the backdrop on stderr");
    let (mut app, err) = launch(run, &[alpha_dir.display().to_string()], "first")?;
    let first = async {
        let got = announced(&mut app, &err).await?;
        let host = until("the host's run file", || async { Ok(run.host()) }, 10.0).await?;
        need(got["home"] == host["url"], format!("announced {}, the run file says {}", got["home"], host["url"]))?;
        let want = backdrop_wanted().await;
        need(got["backdrop"] == want, format!("the backdrop: {}, want {want}", got["backdrop"]))?;

        say("3. the argv intent: alpha runs");
        run.running_canvas(&alpha_dir, 60.0).await?;

        say("4. through the home: stop, start, select");
        let row = run.row(&alpha).await?.ok_or("alpha has no row")?["id"].as_str().unwrap_or("").to_string();
        run.home(json!({"type": "stop", "id": row})).await?;
        run.row_status(&alpha, "stopped", 30.0).await?;
        run.home(json!({"type": "start", "id": row})).await?;
        let p = run.running_canvas(&alpha_dir, 30.0).await?;
        let state = run.home(json!({"type": "select", "id": row})).await?;
        need(state["selection"] == row, format!("select: {}", state["selection"]))?;

        say("5. the hand-over");
        run.hand_over().await?;

        say("6. the orderly quit: the OS's own (SIGTERM on macOS, WM_CLOSE on Windows)");
        quit_plain(&app)?;
        let code = app.wait(20.0).await;
        need(code == Some(0), format!("the app exited {} on the quit: {}", exit_status(code), std::fs::read_to_string(&err).unwrap_or_default()))?;
        need(!run.run_file().exists(), "the run file outlived the quit: no orderly shutdown")?;
        run.canvas_survives(&p).await?;
        Ok::<Map<String, Value>, crate::Error>(p)
    }
    .await;
    if app.exited().is_none() {
        crate::oslayer::kill_one(app.pid());
    }
    let p = first?;

    say("7. the crash path: relaunch, kill (SIGKILL, TerminateProcess); the next launch boots and adopts");
    let (mut crashed, err) = launch(run, &[], "crashed")?;
    let r = async {
        announced(&mut crashed, &err).await?;
        crate::oslayer::kill_one(crashed.pid()); // the app only: its canvases survive for the next launch to adopt
        need(crashed.wait(10.0).await.is_some(), "the killed app did not exit within 10 s")?;
        need(run.run_file().exists(), "a killed app left no run file (it cannot clean up)")
    }
    .await;
    if crashed.exited().is_none() {
        crate::oslayer::kill_one(crashed.pid());
    }
    r?;
    let (mut after, err) = launch(run, &[], "after-crash")?;
    let r = async {
        announced(&mut after, &err).await?;
        run.row_status(&alpha, "running", 60.0).await?;
        let row = run.row(&alpha).await?.ok_or("alpha has no row")?["id"].as_str().unwrap_or("").to_string();
        run.home(json!({"type": "stop", "id": row})).await?;
        run.row_status(&alpha, "stopped", 30.0).await?;
        let pid = p["pid"].as_u64().and_then(|x| u32::try_from(x).ok()).unwrap_or(0);
        until(&format!("the canvas {pid} gone"), || async { Ok((!pid_alive(pid)).then_some(())) }, 30.0).await?;
        quit_plain(&after)?;
        need(after.wait(20.0).await.is_some(), "the app did not exit within 20 s of the quit")?;
        Ok::<(), crate::Error>(())
    }
    .await;
    if after.exited().is_none() {
        crate::oslayer::kill_one(after.pid());
    }
    r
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
    let rt = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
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
    let sidecar = app.parent().unwrap_or(Path::new(".")).join(format!("fantastic{EXE}"));
    need(sidecar.is_file(), format!("no fantastic{EXE} beside {}", app.display()))?;
    if LINUX {
        need(crate::oslayer::which("tauri-driver").is_some(), "tauri-driver is not on PATH")?;
    }
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let root = crate::e2e_root().join("runs").join("app-e2e").join(stamp);
    std::fs::create_dir_all(&root)?;
    let root = crate::oslayer::absolute(&root);
    let mut run = Run::new(app.clone(), root.clone())?;
    say(&format!("app {}; run {}", app.display(), canonical(&root)));
    let res = if LINUX { webdriver(&mut run).await } else { plain(&mut run).await };
    run.teardown();
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_apps_two_stderr_lines_are_read() {
        let t = "noise\nfantastic-app: the home: http://127.0.0.1:5000/ \nfantastic-app: the backdrop: mica\n";
        let a = announcements(t);
        assert_eq!((a["home"].as_str(), a["backdrop"].as_str()), (Some("http://127.0.0.1:5000/"), Some("mica")));
        assert_eq!(announcements("fantastic-app: the home: x").len(), 1);
    }

    #[test]
    fn a_windows_build_comes_out_of_ver() {
        assert_eq!(build_of("\r\nMicrosoft Windows [Version 10.0.22631.4317]\r\n"), 22631);
        assert_eq!(build_of("nothing"), 0);
    }

    #[test]
    fn the_flag_names_the_os_and_its_webview() {
        let (os, wv) = os_webview();
        assert!(matches!((os, wv), ("linux", "webkitgtk") | ("macos", "wkwebview") | ("windows", "webview2")));
    }

    #[tokio::test]
    async fn a_missing_app_fails_naming_it() {
        let e = go(PathBuf::from("/no/such/app")).await.unwrap_err().to_string();
        assert!(e.contains("no app at /no/such/app"), "{e}");
    }

    #[test]
    fn usage_is_exit_2() {
        assert_eq!(main(&[]), 2);
        assert_eq!(main(&["--bogus".to_string()]), 2);
    }
}
