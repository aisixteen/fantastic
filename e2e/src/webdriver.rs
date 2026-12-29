//! A W3C WEBDRIVER CLIENT over [`crate::http`] (#779 wave 6) — the one place the harness
//! drives a WEBVIEW it cannot reach over CDP: WebKitGTK, the webview the app uses on
//! Linux.
//!
//! * [`Driver`] — the driver process (`WebKitWebDriver`, or `tauri-driver` over it), a
//!   group leader that dies with its guard;
//! * [`Session`] — the commands the e2e uses, each bounded;
//! * [`WebKitGtk`] — one WebKitGTK window on one page, with the `js` / `until` the CDP
//!   [`crate::cdp::Page`] has, so one measurement serves both.
//!
//! EVERYTHING IS ASYNC: every call here is awaited under a deadline, and a wait that
//! runs out says what it waited for.

use crate::browser::host_proc::Proc;
use crate::http;
use serde_json::{json, Value};
use std::path::Path;
use std::time::{Duration, Instant};
use tokio::process::Command;

/// The W3C key of an element reference.
pub const ELEMENT: &str = "element-6066-11e4-a52f-4f8afdd6aa18";
/// What a missing driver or display asks the operator to install.
pub const INSTALL: &str = "install webkit2gtk-driver xvfb";
/// The W3C code points of the keys a typed text can hold: Shift (held until [`RELEASE`]), Enter,
/// Backspace, and the release of the held ones.
pub const SHIFT: char = '\u{E008}';
pub const ENTER: char = '\u{E007}';
pub const BACKSPACE: char = '\u{E003}';
pub const RELEASE: char = '\u{E000}';
/// The W3C code point of Escape, for [`WebKitGtk::key`].
pub const ESCAPE: char = '\u{E00C}';
/// How long the window has to load the page.
pub const READY_S: f64 = 60.0;
/// How long a script may run in the page (the W3C `script` timeout).
pub const SCRIPT_MS: u64 = 30_000;

/// Why a probe's `webkit` run (#926) is not run here, or `None` when it is: WebKitGTK is the
/// Linux webview, and the machine must be able to host its window ([`missing`]).
#[must_use]
pub fn no_window() -> Option<String> {
    if cfg!(target_os = "linux") {
        missing()
    } else {
        Some(format!(
            "WebKitGTK is Linux only (this is {})",
            std::env::consts::OS
        ))
    }
}

/// Why this machine cannot host a WebKitGTK window, or `None` when it can.
#[must_use]
pub fn missing() -> Option<String> {
    if crate::oslayer::which("WebKitWebDriver").is_none() {
        return Some(format!("{INSTALL} (no WebKitWebDriver on the PATH)"));
    }
    let display =
        std::env::var_os("DISPLAY").is_some() || std::env::var_os("WAYLAND_DISPLAY").is_some();
    if !display && crate::oslayer::which("xvfb-run").is_none() {
        return Some(format!("{INSTALL} (no display and no xvfb-run)"));
    }
    None
}

/// One request, the answer's `value`. A GET (or the session-opening POST) that reached no one
/// (the connection reset or closed with nothing said — `tauri-driver` now and then drops one
/// on its pooled connection to the native driver) is sent once more; a script or a click never is; an HTTP error is the error.
///
/// # Errors
/// A refusal (status 400 or more) or a transport failure.
pub async fn req(
    port: u16,
    method: &str,
    path: &str,
    body: Option<&Value>,
    timeout: Duration,
) -> crate::Result<Value> {
    let data = body.map(|b| b.to_string().into_bytes()).unwrap_or_default();
    let headers = [("Content-Type".to_string(), "application/json".to_string())];
    let mut last = None;
    for attempt in 1..=2 {
        match http::request(port, method, path, &headers, &data, timeout).await {
            Ok(r) => {
                let text = String::from_utf8_lossy(&r.body).into_owned();
                if r.status >= 400 {
                    return Err(format!(
                        "WebDriver {method} {path}: {} {}",
                        r.status,
                        text.chars().take(400).collect::<String>()
                    )
                    .into());
                }
                let v: Value = if text.trim().is_empty() {
                    json!({})
                } else {
                    serde_json::from_str(&text)?
                };
                return Ok(v.get("value").cloned().unwrap_or(Value::Null));
            }
            Err(e) if attempt == 1 && resendable(method, path) && reached_no_one(e.as_ref()) => {
                last = Some(e)
            }
            Err(e) => return Err(e),
        }
    }
    Err(last.unwrap_or_else(|| "WebDriver: no answer".into()))
}

/// Only a request that changes nothing may be sent twice: a GET, or the one that opens a session
/// (`POST /session`). A script or a click is never resent.
fn resendable(method: &str, path: &str) -> bool {
    method == "GET" || (method == "POST" && path == "/session")
}

fn reached_no_one(e: &(dyn std::error::Error + 'static)) -> bool {
    if let Some(io) = e.downcast_ref::<std::io::Error>() {
        return matches!(
            io.kind(),
            std::io::ErrorKind::ConnectionReset
                | std::io::ErrorKind::BrokenPipe
                | std::io::ErrorKind::UnexpectedEof
        );
    }
    e.to_string().contains("an incomplete HTTP head")
}

/// A driver process: `WebKitWebDriver` or `tauri-driver`, listening on `port`.
pub struct Driver {
    proc: Proc,
    /// The group leader's pid, taken at spawn: `Proc::pid` is 0 once the leader is reaped, and a
    /// group kill of 0 would take this process's own group.
    pgid: u32,
    /// The port it serves on.
    pub port: u16,
}

impl Driver {
    /// Start `argv` (its program first; the port is in its own args) as a group leader whose
    /// output goes to `log`, and wait up to `secs` until `/status` answers.
    ///
    /// # Errors
    /// The spawn failed, the driver exited, or it never answered.
    pub async fn spawn(
        argv: &[String],
        port: u16,
        envs: &[(String, String)],
        drop_env: &[&str],
        log: &Path,
        secs: f64,
    ) -> crate::Result<Self> {
        let out = std::fs::File::create(log)?;
        let mut cmd = Command::new(&argv[0]);
        cmd.args(&argv[1..])
            .stdout(out.try_clone()?)
            .stderr(out)
            .stdin(std::process::Stdio::null());
        for (k, _) in std::env::vars() {
            if drop_env.iter().any(|d| k.starts_with(d)) {
                cmd.env_remove(k);
            }
        }
        for (k, v) in envs {
            cmd.env(k, v);
        }
        let mut proc = Proc::spawn(&mut cmd)?;
        let end = Instant::now() + Duration::from_secs_f64(secs);
        loop {
            if let Some(code) = proc.exited() {
                return Err(format!(
                    "{}: the driver exited {code} before it answered; log tail:\n{}",
                    argv[0],
                    tail(log, 20)
                )
                .into());
            }
            if req(port, "GET", "/status", None, Duration::from_secs(3))
                .await
                .is_ok()
            {
                let pgid = proc.pid();
                return Ok(Self { proc, pgid, port });
            }
            if Instant::now() >= end {
                proc.stop().await;
                return Err(format!(
                    "{}: no /status in {secs:.0} s; log tail:\n{}",
                    argv[0],
                    tail(log, 20)
                )
                .into());
            }
            // NO EVENT: the driver's /status answers with no notice to the run; a refused read is the only read of it
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }

    /// Stop it: SIGTERM to its group, a kill 10 s later.
    pub async fn stop(&mut self) {
        if self.pgid == 0 {
            return;
        }
        crate::oslayer::stop_group(self.pgid);
        let _ = self.proc.wait(10.0).await;
        // always, after the wait: Xvfb and MiniBrowser can outlive the leader (`xvfb-run`)
        crate::oslayer::kill_group(self.pgid);
    }
}

/// The last `n` lines of a file, `(none)` when it is not there.
#[must_use]
pub fn tail(p: &Path, n: usize) -> String {
    match std::fs::read(p) {
        Ok(b) => {
            let t = String::from_utf8_lossy(&b).into_owned();
            let lines: Vec<&str> = t.lines().collect();
            lines[lines.len().saturating_sub(n)..].join("\n")
        }
        Err(_) => format!(
            "({}: none)",
            p.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        ),
    }
}

/// One WebDriver session: the commands the e2e uses.
pub struct Session {
    port: u16,
    sid: Option<String>,
}

impl Session {
    /// A session on the driver at `port`, none started.
    #[must_use]
    pub fn new(port: u16) -> Self {
        Self { port, sid: None }
    }

    async fn call(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
        secs: u64,
    ) -> crate::Result<Value> {
        let full = match &self.sid {
            Some(s) => format!("/session/{s}{path}"),
            None => path.to_string(),
        };
        req(self.port, method, &full, body, Duration::from_secs(secs)).await
    }

    /// New session with `always_match` capabilities.
    ///
    /// # Errors
    /// The driver refused.
    pub async fn start(&mut self, always_match: Value) -> crate::Result<()> {
        let v = req(
            self.port,
            "POST",
            "/session",
            Some(&json!({"capabilities": {"alwaysMatch": always_match}})),
            Duration::from_secs(120),
        )
        .await?;
        let sid = v["sessionId"]
            .as_str()
            .ok_or_else(|| format!("WebDriver: no sessionId in {v}"))?
            .to_string();
        self.sid = Some(sid);
        Ok(())
    }

    /// The current url.
    ///
    /// # Errors
    /// The command failed.
    pub async fn url(&self) -> crate::Result<String> {
        Ok(self
            .call("GET", "/url", None, 120)
            .await?
            .as_str()
            .unwrap_or("")
            .to_string())
    }

    /// Go to `url`.
    ///
    /// # Errors
    /// The command failed.
    pub async fn navigate(&self, url: &str) -> crate::Result<()> {
        self.call("POST", "/url", Some(&json!({"url": url})), 120)
            .await?;
        Ok(())
    }

    /// The script timeout, in ms.
    ///
    /// # Errors
    /// The command failed.
    pub async fn script_timeout(&self, ms: u64) -> crate::Result<()> {
        self.call("POST", "/timeouts", Some(&json!({"script": ms})), 30)
            .await?;
        Ok(())
    }

    /// Run `script` as a function body (`return …`) with `args`, synchronously.
    ///
    /// # Errors
    /// The command failed or the script threw.
    pub async fn js(&self, script: &str, args: &[Value]) -> crate::Result<Value> {
        self.call(
            "POST",
            "/execute/sync",
            Some(&json!({"script": script, "args": args})),
            120,
        )
        .await
    }

    /// [`Self::js`] for a `script` that only reads the page: like a GET, it is sent once more when
    /// it reached no one ([`req`]).
    ///
    /// # Errors
    /// The command failed or the script threw.
    pub async fn read(&self, script: &str) -> crate::Result<Value> {
        match self.js(script, &[]).await {
            Err(e) if reached_no_one(e.as_ref()) => self.js(script, &[]).await,
            r => r,
        }
    }

    /// `return await (expr)`: an expression's value, a promise awaited. A script that threw is
    /// an error naming `expr`.
    ///
    /// # Errors
    /// The command failed or the expression threw.
    pub async fn eval(&self, expr: &str) -> crate::Result<Value> {
        let script = format!(
            "const done = arguments[arguments.length - 1];\n\
             (async () => {{ return await ({expr}\n); }})().then(\n\
               v => done({{v: v === undefined ? null : v}}),\n\
               e => done({{e: String((e && e.message) || e)}}));"
        );
        let r = self
            .call(
                "POST",
                "/execute/async",
                Some(&json!({"script": script, "args": []})),
                120,
            )
            .await?;
        if let Some(e) = r.get("e") {
            let short: String = expr
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(160)
                .collect();
            return Err(format!("webkitgtk: {} in {short}", e.as_str().unwrap_or("?")).into());
        }
        Ok(r.get("v").cloned().unwrap_or(Value::Null))
    }

    /// The first element matching `css`, its reference.
    ///
    /// # Errors
    /// The command failed.
    pub async fn find(&self, css: &str) -> crate::Result<Option<String>> {
        let found = self
            .call(
                "POST",
                "/elements",
                Some(&json!({"using": "css selector", "value": css})),
                120,
            )
            .await?;
        let Some(first) = found.as_array().and_then(|a| a.first()) else {
            return Ok(None);
        };
        // the W3C key, or the one value of a driver's own reference
        Ok(first
            .get(ELEMENT)
            .or_else(|| first.as_object().and_then(|o| o.values().next()))
            .and_then(Value::as_str)
            .map(str::to_string))
    }

    /// Click the first element matching `css`.
    ///
    /// # Errors
    /// No such element, or the command failed.
    pub async fn click(&self, css: &str) -> crate::Result<()> {
        let el = self
            .find(css)
            .await?
            .ok_or_else(|| format!("no element {css}"))?;
        self.click_element(&el).await
    }

    /// Click the element reference `el` (the W3C element click: into view, then a click at its
    /// centre). A reference a script answered reaches an element in a shadow root, which a
    /// `css selector` find does not.
    ///
    /// # Errors
    /// The command failed (the element is not interactable, or another element takes the click).
    pub async fn click_element(&self, el: &str) -> crate::Result<()> {
        self.call(
            "POST",
            &format!("/element/{el}/click"),
            Some(&json!({})),
            120,
        )
        .await?;
        Ok(())
    }

    /// One W3C actions sequence (`POST /actions`): `sources` is its `actions` array.
    ///
    /// # Errors
    /// The command failed.
    pub async fn actions(&self, sources: Value) -> crate::Result<()> {
        self.call("POST", "/actions", Some(&json!({"actions": sources})), 120)
            .await?;
        Ok(())
    }

    /// Type `text` into the element reference `el` (the W3C element send keys: it takes the focus,
    /// then each character is a key; [`SHIFT`], [`ENTER`], [`BACKSPACE`] and [`RELEASE`] are keys too).
    ///
    /// # Errors
    /// The command failed (the element takes no keys).
    pub async fn type_into(&self, el: &str, text: &str) -> crate::Result<()> {
        self.call(
            "POST",
            &format!("/element/{el}/value"),
            Some(&json!({"text": text})),
            120,
        )
        .await?;
        Ok(())
    }

    /// The window's picture: the PNG bytes of the WebDriver screenshot endpoint (`GET /screenshot`,
    /// a base64 string).
    ///
    /// # Errors
    /// The command failed, or the driver answered no base64 PNG.
    pub async fn screenshot(&self) -> crate::Result<Vec<u8>> {
        let v = self.call("GET", "/screenshot", None, 120).await?;
        crate::capture::png::base64(
            v.as_str()
                .ok_or_else(|| format!("WebDriver: /screenshot answered {v}"))?,
        )
    }

    /// The window handles.
    ///
    /// # Errors
    /// The command failed.
    pub async fn handles(&self) -> crate::Result<Vec<Value>> {
        Ok(self
            .call("GET", "/window/handles", None, 120)
            .await?
            .as_array()
            .cloned()
            .unwrap_or_default())
    }

    /// The window's rect.
    ///
    /// # Errors
    /// The command failed.
    pub async fn rect(&self) -> crate::Result<Value> {
        self.call("GET", "/window/rect", None, 120).await
    }

    /// Set the window's size.
    ///
    /// # Errors
    /// The command failed.
    pub async fn set_size(&self, width: u32, height: u32) -> crate::Result<()> {
        self.call(
            "POST",
            "/window/rect",
            Some(&json!({"width": width, "height": height})),
            60,
        )
        .await?;
        Ok(())
    }

    /// End the session (a failure is reported, not raised: the driver may be gone).
    pub async fn end(&mut self) -> Option<String> {
        let sid = self.sid.take()?;
        let path = format!("/session/{sid}");
        req(self.port, "DELETE", &path, None, Duration::from_secs(30))
            .await
            .err()
            .map(|e| format!("end session: {e}"))
    }
}

/// One WebKitGTK window on one page, driven through `WebKitWebDriver` (under `xvfb-run`
/// when there is no display). The window is the one the driver opens (WebKitGTK's
/// `MiniBrowser`, in its automation mode), not the Tauri shell's: see the E88 README for
/// what that changes.
pub struct WebKitGtk {
    driver: Driver,
    session: Session,
    log: std::path::PathBuf,
    /// The page's `navigator.userAgent`.
    pub ua: String,
    /// Every wait that ran out.
    pub misses: Vec<String>,
    t0: Instant,
}

impl WebKitGtk {
    /// Open `url` in a `width` x `height` window, its `log` in `dir`.
    ///
    /// # Errors
    /// No driver or display, the window never loaded the page, or a command failed.
    pub async fn start(url: &str, width: u32, height: u32, dir: &Path) -> crate::Result<Self> {
        let port = crate::host::free_port()?;
        let log = dir.join("webkitgtk-driver.log");
        let driver_args = vec!["WebKitWebDriver".to_string(), format!("--port={port}")];
        let has_display =
            std::env::var_os("DISPLAY").is_some() || std::env::var_os("WAYLAND_DISPLAY").is_some();
        let argv: Vec<String> = if has_display {
            driver_args
        } else {
            let mut v = vec![
                "xvfb-run".to_string(),
                "-a".to_string(),
                "-s".to_string(),
                "-screen 0 1600x1200x24".to_string(),
            ];
            v.extend(driver_args);
            v
        };
        // the webview's own defaults: no WEBKIT_* variables
        let driver = Driver::spawn(
            &argv,
            port,
            &[("NO_AT_BRIDGE".into(), "1".into())],
            &["WEBKIT_"],
            &log,
            60.0,
        )
        .await?;
        let mut me = Self {
            driver,
            session: Session::new(port),
            log,
            ua: String::new(),
            misses: Vec::new(),
            t0: Instant::now(),
        };
        if let Err(e) = me.open(url, width, height).await {
            me.close().await;
            return Err(e);
        }
        Ok(me)
    }

    async fn open(&mut self, url: &str, width: u32, height: u32) -> crate::Result<()> {
        self.session.start(json!({})).await?;
        self.session.script_timeout(SCRIPT_MS).await?;
        self.session.set_size(width, height).await?;
        self.session.navigate(url).await?;
        let ready = tokio::time::timeout(Duration::from_secs_f64(READY_S), async {
            loop {
                if self
                    .session
                    .eval("document.readyState === 'complete'")
                    .await
                    .is_ok_and(|v| crate::value::truthy(&v))
                {
                    return;
                }
                // NO EVENT: WebDriver pushes no load event; readyState is read on this grain
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        })
        .await;
        if ready.is_err() {
            return Err(format!("webkitgtk: the page never loaded {url} in {READY_S:.0} s").into());
        }
        self.ua = self
            .session
            .eval("navigator.userAgent")
            .await?
            .as_str()
            .unwrap_or("")
            .to_string();
        self.t0 = Instant::now();
        Ok(())
    }

    /// An expression's value in the page.
    ///
    /// # Errors
    /// The expression threw, or the driver failed.
    pub async fn js(&self, expr: &str) -> crate::Result<Value> {
        self.session.eval(expr).await
    }

    /// The element reference `path` reaches (the UI driver's queries, searched through shadow roots
    /// as `crate::ui` does): it must be drawn, in the viewport and the top element at its centre
    /// (the driver's `hit`), and in place for two frames (`still`).
    async fn reach(&self, step: &str, path: &[crate::ui::Q]) -> crate::Result<String> {
        let sels: Vec<String> = path.iter().map(crate::ui::Q::css).collect();
        let p = crate::ui::js::path(&sels);
        let body = format!("still(() => one({p})).then(() => one({p}))");
        let v = crate::ui::js::answer(step, self.js(&crate::ui::js::wrap(&body)).await?)?;
        Ok(v.get(ELEMENT)
            .or_else(|| v.as_object().and_then(|o| o.values().next()))
            .and_then(Value::as_str)
            .ok_or_else(|| format!("ui step `{step}` failed: no element reference ({v})"))?
            .to_string())
    }

    /// Click what `path` reaches, as a person does ([`Self::reach`]): the driver's element click
    /// lands on it.
    ///
    /// # Errors
    /// Absent, not drawn, outside the viewport or covered (the error names `step` and why), or the
    /// click failed.
    pub async fn click(&self, step: &str, path: &[crate::ui::Q]) -> crate::Result<()> {
        let el = self.reach(step, path).await?;
        self.session.click_element(&el).await
    }

    /// The pointer onto the centre of what `path` reaches, no button pressed (a W3C pointer
    /// move to that point of the viewport): a control only a hovered cell shows is shown by it.
    /// The element must be on the page; it need not take the pointer yet.
    ///
    /// # Errors
    /// Absent (the error names `step`), or the move failed.
    pub async fn hover(&self, step: &str, path: &[crate::ui::Q]) -> crate::Result<()> {
        let sels: Vec<String> = path.iter().map(crate::ui::Q::css).collect();
        let body = format!(
            "rest(() => one({})).then((r) => [Math.round(r.x + r.w / 2), Math.round(r.y + r.h / 2)])",
            crate::ui::js::path(&sels)
        );
        let v = crate::ui::js::answer(step, self.js(&crate::ui::js::wrap(&body)).await?)?;
        let (Some(x), Some(y)) = (v[0].as_i64(), v[1].as_i64()) else {
            return Err(format!("ui step `{step}` failed: no point ({v})").into());
        };
        self.session
            .actions(json!([{"type": "pointer", "id": "mouse", "parameters": {"pointerType": "mouse"},
                "actions": [{"type": "pointerMove", "duration": 0, "origin": "viewport", "x": x, "y": y}]}]))
            .await
    }

    /// One key pressed and released on the page's focus (a W3C key action): `key` is a
    /// character or a W3C code point ([`ESCAPE`]).
    ///
    /// # Errors
    /// The action failed.
    pub async fn key(&self, key: char) -> crate::Result<()> {
        let k = key.to_string();
        self.session
            .actions(json!([{"type": "key", "id": "keys",
                "actions": [{"type": "keyDown", "value": k}, {"type": "keyUp", "value": k}]}]))
            .await
    }

    /// Type `text` into what `path` reaches ([`Self::reach`], [`Session::type_into`]).
    ///
    /// # Errors
    /// As [`Self::click`], or the element takes no keys.
    pub async fn type_into(
        &self,
        step: &str,
        path: &[crate::ui::Q],
        text: &str,
    ) -> crate::Result<()> {
        let el = self.reach(step, path).await?;
        self.session.type_into(&el, text).await
    }

    /// The window's picture (PNG bytes), through the WebDriver screenshot endpoint.
    ///
    /// # Errors
    /// The driver failed.
    pub async fn screenshot(&self) -> crate::Result<Vec<u8>> {
        self.session.screenshot().await
    }

    /// Wait until `expr` is true, at most `timeout` s; a wait that runs out is kept in `misses`.
    ///
    /// # Errors
    /// The driver failed.
    pub async fn until(&mut self, expr: &str, timeout: f64) -> crate::Result<bool> {
        let end = Instant::now() + Duration::from_secs_f64(timeout);
        while Instant::now() < end {
            if crate::value::truthy(&self.js(expr).await?) {
                return Ok(true);
            }
            // NO EVENT: WebDriver has no event for an expression turning true; it is read on this grain
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let short: String = expr
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(160)
            .collect();
        self.misses.push(format!(
            "+{:.1}s {timeout}s {short}",
            self.t0.elapsed().as_secs_f64()
        ));
        Ok(false)
    }

    /// What the driver (and the display server under it) printed, less the EGL noise.
    #[must_use]
    pub fn logs(&self) -> Vec<String> {
        std::fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .filter(|l| !l.contains("libEGL"))
            .map(str::to_string)
            .collect()
    }

    /// End the session and stop the driver's whole group (`xvfb-run` leaves its X server,
    /// and WebKit its own processes, when only the driver is stopped).
    pub async fn close(&mut self) {
        let _ = self.session.end().await;
        self.driver.stop().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn reply(status: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        )
    }

    /// One whole request: its head, and the body its `content-length` names, which may come in
    /// pieces of their own.
    async fn request(s: &mut tokio::net::TcpStream) -> String {
        let (mut got, mut buf) = (Vec::new(), [0u8; 8192]);
        loop {
            let n = s.read(&mut buf).await.unwrap();
            got.extend_from_slice(&buf[..n]);
            let text = String::from_utf8_lossy(&got).into_owned();
            let whole = text.split_once("\r\n\r\n").is_some_and(|(head, body)| {
                let named = head.lines().find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.eq_ignore_ascii_case("content-length").then_some(v)
                });
                body.len() >= named.map_or(0, |v| v.trim().parse().unwrap())
            });
            if n == 0 || whole {
                return text;
            }
        }
    }

    async fn serve(answers: Vec<String>) -> (u16, tokio::task::JoinHandle<Vec<String>>) {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let h = tokio::spawn(async move {
            let mut seen = Vec::new();
            for a in answers {
                let (mut s, _) = l.accept().await.unwrap();
                seen.push(request(&mut s).await);
                if !a.is_empty() {
                    s.write_all(a.as_bytes()).await.unwrap();
                }
            }
            seen
        });
        (port, h)
    }

    #[tokio::test]
    async fn the_value_is_unwrapped_and_a_refusal_is_an_error() {
        let ok = reply("200 OK", r#"{"value":{"a":[1,2]}}"#);
        let no = reply("404 Not Found", r#"{"value":{"error":"no such"}}"#);
        let (port, h) = serve(vec![ok, no]).await;
        let v = req(port, "GET", "/status", None, Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(v, json!({"a": [1, 2]}));
        let e = req(port, "GET", "/session/x/url", None, Duration::from_secs(5))
            .await
            .unwrap_err()
            .to_string();
        let _ = h.await;
        assert!(e.contains("404") && e.contains("no such"), "{e}");
    }

    #[tokio::test]
    async fn a_get_that_reached_no_one_is_sent_once_more() {
        // the first connection is closed with nothing said
        let (port, h) = serve(vec![String::new(), reply("200 OK", r#"{"value":7}"#)]).await;
        let v = req(port, "GET", "/session/x/url", None, Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(v, json!(7));
        let seen = h.await.unwrap();
        assert_eq!(seen.len(), 2);
        assert!(seen[1].starts_with("GET /session/x/url HTTP/1.1"));
    }

    #[tokio::test]
    async fn a_script_is_never_resent() {
        let (port, h) = serve(vec![String::new(), reply("200 OK", r#"{"value":7}"#)]).await;
        let e = req(
            port,
            "POST",
            "/session/x/execute/async",
            Some(&json!({})),
            Duration::from_secs(5),
        )
        .await;
        assert!(e.is_err(), "{e:?}");
        h.abort();
        assert!(
            resendable("GET", "/session/x/url")
                && resendable("POST", "/session")
                && !resendable("POST", "/session/x/execute/sync")
        );
    }

    #[tokio::test]
    async fn a_script_that_only_reads_is_sent_once_more_when_it_reached_no_one() {
        let start = || {
            reply(
                "200 OK",
                r#"{"value":{"sessionId":"s1","capabilities":{}}}"#,
            )
        };
        let (port, h) = serve(vec![
            start(),
            String::new(),
            reply("200 OK", r#"{"value":true}"#),
        ])
        .await;
        let mut s = Session::new(port);
        s.start(json!({})).await.unwrap();
        assert_eq!(s.read("return true").await.unwrap(), json!(true));
        let seen = h.await.unwrap();
        assert!(seen[2].starts_with("POST /session/s1/execute/sync HTTP/1.1"));
        // an answer, a refusal too, is the answer: it is not asked again
        let (port, h) = serve(vec![start(), reply("500 Error", r#"{"value":"thrown"}"#)]).await;
        let mut s = Session::new(port);
        s.start(json!({})).await.unwrap();
        assert!(s.read("return x").await.is_err());
        assert_eq!(h.await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn a_session_names_its_id_in_every_path() {
        let start = reply(
            "200 OK",
            r#"{"value":{"sessionId":"s1","capabilities":{}}}"#,
        );
        let elems = reply(
            "200 OK",
            r#"{"value":[{"element-6066-11e4-a52f-4f8afdd6aa18":"e1"}]}"#,
        );
        let (port, h) = serve(vec![start, elems]).await;
        let mut s = Session::new(port);
        s.start(json!({"browserName": "x"})).await.unwrap();
        assert_eq!(s.find("a.b").await.unwrap().as_deref(), Some("e1"));
        let seen = h.await.unwrap();
        assert!(seen[0].starts_with("POST /session HTTP/1.1") && seen[0].contains("alwaysMatch"));
        assert!(
            seen[1].starts_with("POST /session/s1/elements HTTP/1.1")
                && seen[1].contains("css selector")
        );
    }

    #[tokio::test]
    async fn a_screenshot_is_the_decoded_base64_of_the_endpoint() {
        let start = reply(
            "200 OK",
            r#"{"value":{"sessionId":"s1","capabilities":{}}}"#,
        );
        // "abc" in base64
        let shot = reply("200 OK", r#"{"value":"YWJj"}"#);
        let (port, h) = serve(vec![start, shot]).await;
        let mut s = Session::new(port);
        s.start(json!({})).await.unwrap();
        assert_eq!(s.screenshot().await.unwrap(), b"abc");
        let seen = h.await.unwrap();
        assert!(
            seen[1].starts_with("GET /session/s1/screenshot HTTP/1.1"),
            "{}",
            seen[1]
        );
    }

    #[test]
    fn what_is_missing_is_named() {
        // on a machine with neither, the message says what to install
        if crate::oslayer::which("WebKitWebDriver").is_none() {
            assert!(missing().unwrap().starts_with(INSTALL));
        }
    }

    /// The real thing, where this machine can host it (WebKitWebDriver and a display or
    /// xvfb-run): a window on a served page — its user agent, an awaited promise, a thrown
    /// error naming its expression, and a wait that runs out landing in `misses`.
    #[tokio::test]
    async fn a_webkitgtk_window_runs_scripts_on_a_served_page() {
        if missing().is_some() {
            return;
        }
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let page = "<!doctype html><html><body><p id=p>hi</p><script>window.__n = 41;</script></body></html>";
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = l.accept().await else {
                    return;
                };
                let mut b = [0u8; 4096];
                let _ = s.read(&mut b).await;
                let _ = s.write_all(reply("200 OK", page).as_bytes()).await;
            }
        });
        let d = crate::oslayer::mkdtemp("e2e-unit-wk-").unwrap();
        let mut wk = WebKitGtk::start(&format!("http://127.0.0.1:{port}/"), 1000, 700, &d)
            .await
            .unwrap();
        assert!(wk.ua.contains("WebKit"), "{}", wk.ua);
        // what the window's defaults are, printed for the E88 README (`--nocapture`)
        let webgl = wk.js("(()=>{const g=document.createElement('canvas').getContext('webgl'); return g ? g.getParameter(g.RENDERER) : null})()").await.unwrap();
        let size = wk.js("[innerWidth, innerHeight]").await.unwrap();
        println!(
            "webkitgtk ua: {} | webgl renderer: {webgl} | inner size: {size}",
            wk.ua
        );
        assert_eq!(wk.js("window.__n + 1").await.unwrap(), json!(42));
        assert_eq!(
            wk.js("new Promise(r => setTimeout(() => r({a: [1, 'x']}), 50))")
                .await
                .unwrap(),
            json!({"a": [1, "x"]})
        );
        assert_eq!(
            wk.js("document.getElementById('p').textContent")
                .await
                .unwrap(),
            json!("hi")
        );
        assert!(wk.until("window.__n === 41", 5.0).await.unwrap());
        assert!(!wk.until("window.__n === 0", 1.0).await.unwrap());
        assert_eq!(wk.misses.len(), 1);
        let e = wk
            .js("(() => { throw new Error('boom'); })()")
            .await
            .unwrap_err()
            .to_string();
        assert!(e.contains("boom") && e.contains("throw new Error"), "{e}");
        wk.close().await;
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_tail_keeps_the_last_lines() {
        let d = crate::oslayer::mkdtemp("e2e-unit-wd-").unwrap();
        std::fs::write(d.join("l"), "a\nb\nc\nd\n").unwrap();
        assert_eq!(tail(&d.join("l"), 2), "c\nd");
        assert!(tail(&d.join("none"), 2).contains("none"));
        let _ = std::fs::remove_dir_all(d);
    }
}
