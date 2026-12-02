//! Run the canvas scenario (E19) — a REAL headless Chrome over CDP, no model
//! 
//!
//! The canvas page is a thin client: it holds no store, no agents and no AI. Every cell
//! is an AGENT, a child of the canvas (`canvas_root`, under `user`); where it sits (and
//! hidden/min/max/pin) is the canvas's state in `user/memory`, read with the canvas's
//! `web_call {type: state}`. The page calls nothing but the canvas's `web_call`.
//! The runner:
//!
//! 1. builds the product (`fantastic`, whose build packs the canvas app and embeds
//!    `canvas.zip` — the `canvas_page` agent serves it);
//! 2. runs `fantastic canvas --port N` over a fresh directory (it inits from the
//!    blueprint);
//! 3. drives the page in headless Chrome (dblclick, typing, drag, close) and restarts
//!    the host between runs;
//! 4. checks every step on the page AND on disk.
//!
//! Chrome is required (`CHROME` or the macOS app path); a missing one fails loud.

use super::builds;
use super::host_proc::Proc;
use crate::cdp::chrome::{chrome_path, launch_argv};
use crate::cdp::{attach, Chrome, Page};
use crate::host::free_port;
use crate::oslayer;
use crate::verdict::Outcome;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;

// a terminal's text, from its BUFFER (the WebGL renderer leaves no text in the DOM)
/// JS: the first terminal's buffer as text.
pub const XTERM_TEXT: &str = r#"((()=>{const t=[...document.querySelectorAll('.agent-frame .frame-body')].map(b=>b.xterm).find(Boolean); if(!t) return ''; const b=t.buffer.active; let s=''; for(let i=0;i<b.length;i++){const l=b.getLine(i); if(l) s+=l.translateToString(true)+'\n';} return s;})())"#;

/// The main canvas: the page opened without `?canvas`.
pub const CANVAS: &str = "canvas_root";

/// The tree agent's bundle: a frame showing it is the tree cell, not this scenario's subject.
pub const TREE_MODULE: &str = "sidebar.tools";

/// A canvas's own bundle: a nested canvas (the blueprint's garage) is no scenario cell.
pub const CANVAS_MODULE: &str = "canvas.tools";

/// The main canvas's folder in a project: its children (the cells) are in `agents/`.
pub const FOLDER: &str = ".fantastic/agents/user/agents/canvas_root";

// ── the host: the product, headless ───────────────────────────────────────────
/// `fantastic canvas` over a project dir.
pub struct Host {
    /// The product binary.
    pub binary: PathBuf,
    /// The project dir it runs over.
    pub cwd: PathBuf,
    /// The port named on its first run.
    pub port: u16,
    child: Option<Proc>,
    /// Its output.
    pub log: PathBuf,
    /// The canvas url it announced.
    pub url: Option<String>,
}

impl Host {
    /// A host not started yet; its log sits beside `cwd`.
    #[must_use]
    pub fn new(binary: &Path, cwd: &Path, port: u16) -> Self {
        let log = cwd.parent().unwrap_or(cwd).join("host.log");
        Self { binary: binary.to_path_buf(), cwd: cwd.to_path_buf(), port, child: None, log, url: None }
    }

    /// Start it, waiting for the canvas url it announces. The port is named on the
    /// first run, read from `web`'s record after that.
    ///
    /// # Errors
    /// The host exited, or never announced the canvas in 30 s.
    pub async fn start(&mut self) -> crate::Result<()> {
        let first = !self.cwd.join(".fantastic").exists();
        let mut args = vec!["canvas".to_string()];
        if first {
            args.extend(["--port".to_string(), self.port.to_string()]);
        }
        {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&self.log)?;
            f.write_all(b"\n=== start\n")?;
        }
        let out = std::fs::OpenOptions::new().create(true).append(true).open(&self.log)?;
        let err = out.try_clone()?;
        let mut cmd = tokio::process::Command::new(&self.binary);
        cmd.args(&args).current_dir(&self.cwd).stdin(Stdio::null()).stdout(out).stderr(err);
        // guarded from the spawn: an error, a cancel or no announcement kills the group
        let mut child = Proc::spawn(&mut cmd)?;
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            if let Some(code) = child.exited() {
                return Err(format!("host exited {code}:\n{}", tail_of(&oslayer::read_lossy(&self.log), 2000)).into());
            }
            if let Some(u) = announced(&oslayer::read_lossy(&self.log)) {
                self.url = Some(u);
                self.child = Some(child);
                return Ok(());
            }
            // NO EVENT: the host announces its url only in its log file
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Err(format!("the host never announced the canvas:\n{}", tail_of(&oslayer::read_lossy(&self.log), 2000)).into())
    }

    /// Stop it with its SIGTERM; its exit code.
    ///
    /// # Errors
    /// It did not stop in 20 s.
    pub async fn stop(&mut self) -> crate::Result<i32> {
        let Some(mut child) = self.child.take() else { return Ok(0) };
        child.term();
        match child.wait(20.0).await {
            Some(code) => Ok(code),
            None => Err("host did not stop on SIGTERM".into()), // the guard kills the group as it drops
        }
    }

    /// Is the process up (started and not stopped)?
    #[must_use]
    pub fn running(&self) -> bool {
        self.child.is_some()
    }

    /// The log since the last `=== start`.
    #[must_use]
    pub fn last_run(&self) -> String {
        last_run(&oslayer::read_lossy(&self.log)).to_string()
    }
}

/// The log of the last start (`log.split("=== start")[-1]`).
#[must_use]
pub fn last_run(log: &str) -> &str {
    log.rsplit("=== start").next().unwrap_or("")
}

/// The canvas url the last start announced (`fantastic: the canvas: <url>`).
#[must_use]
pub fn announced(log: &str) -> Option<String> {
    last_run(log).lines().find_map(|l| l.strip_prefix("fantastic: the canvas: ").map(|u| u.trim().to_string()))
}

/// The last `n` characters of `s`.
#[must_use]
pub fn tail_of(s: &str, n: usize) -> String {
    let c: Vec<char> = s.chars().collect();
    c[c.len().saturating_sub(n)..].iter().collect()
}

/// ONE call on a socket of the host: connect to `path` (with `origin` as the `Origin`
/// header, or none for a native client), send `frame` and return the answer to THIS frame's
/// `id` (a connect-time frame is not it). The `reply` is the ACK (#795); the answer is the
/// `settle` event after it, or a refusal at launch. The upgrade is bounded at 30 s, each
/// read at `per_read`.
///
/// # Errors
/// The socket refused or closed, or no answer within `per_read`.
pub async fn call_on(port: u16, path: &str, frame: Value, origin: Option<&str>, per_read: Duration) -> crate::Result<Value> {
    let fid = frame["id"].clone();
    let mut req = format!("ws://127.0.0.1:{port}{path}").into_client_request()?;
    if let Some(origin) = origin {
        req.headers_mut().insert("Origin", origin.parse()?);
    }
    let (mut ws, _) = tokio::time::timeout(Duration::from_secs(30), tokio_tungstenite::connect_async(req)).await.map_err(|_| "call_on: no upgrade in 30 s")??;
    ws.send(Message::Text(frame.to_string())).await?;
    loop {
        let m = tokio::time::timeout(per_read, ws.next()).await.map_err(|_| format!("call_on: no answer in {} s", per_read.as_secs()))?.ok_or("call_on: the socket closed")??;
        let Message::Text(t) = m else { continue };
        let Ok(v) = serde_json::from_str::<Value>(&t) else { continue };
        if let Some(answer) = crate::ws::call_answer(&v, &fid) {
            let _ = ws.close(None).await;
            return Ok(answer);
        }
    }
}

/// The frame of a `web_call` the way the canvas page sends one: `call {target, payload:
/// {type: web_call, payload}}`.
#[must_use]
pub fn web_call_frame(target: &str, payload: Value) -> Value {
    json!({"type": "call", "target": target, "payload": {"type": "web_call", "payload": payload}, "id": crate::ws::token("web-call")})
}

/// A `web_call` as the page of canvas `canvas` makes it: a socket on `/<canvas>/ws` (the
/// page's origin), the call judged as that canvas; the settle's data (a refusal is data).
/// Each read waits `secs`.
///
/// # Errors
/// The socket refused, or no answer within `secs`.
pub async fn web_call(port: u16, canvas: &str, target: &str, payload: Value, secs: f64) -> crate::Result<Value> {
    call_on(port, &format!("/{canvas}/ws"), web_call_frame(target, payload), Some(&format!("http://127.0.0.1:{port}")), Duration::from_secs_f64(secs)).await
}

/// The state of canvas `canvas`: its own `web_call {type: state}`.
///
/// # Errors
/// As [`web_call`].
pub async fn canvas_state(port: u16, canvas: &str) -> crate::Result<Value> {
    web_call(port, canvas, canvas, json!({"type": "state"}), 10.0).await
}

/// ONE operator call on the project's running kernel (`fantastic send`'s channel): the
/// settled result, or `{error}`.
pub async fn operator(cwd: &Path, target: &str, payload: Value) -> Value {
    crate::mcp::session::result_of(&cwd.join(".fantastic"), target, payload, 30.0).await
}

// ── disk ──────────────────────────────────────────────────────────────────────
/// A YAML file as a JSON value (`{}` for an empty file).
///
/// # Errors
/// The file cannot be read or parsed.
pub fn yaml_of(p: &Path) -> crate::Result<Value> {
    let v: Value = serde_yaml::from_str(&oslayer::read_text(p)?)?;
    Ok(if v.is_null() { json!({}) } else { v })
}

/// A record file, or `{}` when it is unreadable (gone mid-check, torn).
#[must_use]
pub fn yaml_or_empty(p: &Path) -> Value {
    yaml_of(p).unwrap_or_else(|_| json!({}))
}

/// Every child record of the main canvas on disk, with its folder as `_dir`.
#[must_use]
pub fn records(cwd: &Path) -> Vec<Value> {
    let d = cwd.join(FOLDER).join("agents");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&d)
        .map(|rd| rd.flatten().map(|e| e.path().join("agent.yaml")).filter(|p| p.is_file()).collect())
        .unwrap_or_default();
    files.sort();
    let mut every = Vec::new();
    for f in files {
        // a delete may remove a folder between the listing and the read: a record gone
        // mid-check is simply not there
        if let Ok(mut r) = yaml_of(&f) {
            if let Some(m) = r.as_object_mut() {
                let dir = f.parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                m.entry("id").or_insert(json!(dir.clone()));
                m.insert("_dir".into(), json!(dir));
                every.push(r);
            }
        }
    }
    every
}

/// The tree cells: the main canvas's children of the tree bundle.
#[must_use]
pub fn tree_cells(cwd: &Path) -> Vec<String> {
    records(cwd).iter().filter(|m| m["handler_module"] == TREE_MODULE).filter_map(|m| m["_dir"].as_str().map(str::to_string)).collect()
}

/// The scenario's cells: the main canvas's children but the tree cell and a nested canvas.
#[must_use]
pub fn members(cwd: &Path) -> Vec<Value> {
    records(cwd).into_iter().filter(|m| ![TREE_MODULE, CANVAS_MODULE].contains(&m["handler_module"].as_str().unwrap_or(""))).collect()
}

/// The page's cell frames but the tree cell's and a nested canvas's (the scenario's cells: [`members`]).
#[must_use]
pub fn cell_sel(cwd: &Path) -> String {
    let skip = records(cwd).into_iter().filter(|m| [TREE_MODULE, CANVAS_MODULE].contains(&m["handler_module"].as_str().unwrap_or(""))).filter_map(|m| m["_dir"].as_str().map(str::to_string));
    format!(".agent-frame{}", skip.map(|i| format!(":not([data-id=\"{i}\"])")).collect::<String>())
}

/// Where `cell` sits on the main canvas: its `place` in the canvas's state (`{}` when the
/// canvas holds none for it or does not answer).
pub async fn rect_of(port: u16, cell: &str) -> Value {
    let Ok(st) = canvas_state(port, CANVAS).await else { return json!({}) };
    st["cells"].as_array().into_iter().flatten().find(|c| c["id"] == cell).map_or_else(|| json!({}), |c| c["place"].clone())
}

/// The scenario's cells' ids ([`members`]), sorted.
#[must_use]
pub fn group_ids(cwd: &Path) -> Vec<String> {
    let mut out: Vec<String> = members(cwd).iter().filter_map(|r| r["id"].as_str().map(str::to_string)).collect();
    out.sort();
    out
}

/// The record file of the host agent `agent_id`.
#[must_use]
pub fn host_record(cwd: &Path, agent_id: &str) -> Option<PathBuf> {
    oslayer::walk(&cwd.join(".fantastic")).into_iter().find(|f| {
        f.file_name().is_some_and(|n| n == "agent.yaml")
            && (f.parent().and_then(|p| p.file_name()).is_some_and(|n| n == agent_id) || yaml_or_empty(f)["id"] == agent_id)
    })
}

/// Poll `cond` every 100 ms, at most `timeout` s; it is read once more at the deadline.
/// NO EVENT: a file on disk changes with no notice to the run.
pub async fn wait_disk(mut cond: impl FnMut() -> bool, timeout: f64) -> bool {
    let deadline = Instant::now() + Duration::from_secs_f64(timeout);
    while Instant::now() < deadline {
        if cond() {
            return true;
        }
        // NO EVENT: a file on disk changes with no notice to the run
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    cond()
}

/// [`wait_disk`] for a condition that asks the host: polled every 200 ms, at most `timeout` s, once more at the deadline.
pub async fn wait_async<F, Fut>(mut cond: F, timeout: f64) -> bool
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = Instant::now() + Duration::from_secs_f64(timeout);
    while Instant::now() < deadline {
        if cond().await {
            return true;
        }
        // NO EVENT: `cond` reads state its caller has no event for (the disk, a page value)
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    cond().await
}

/// The shell is up: its prompt is on the screen (a login shell started a moment ago —
/// after a restart's ▶ — can take seconds; keys typed before it reads them are its to lose).
pub async fn prompt(page: &Page, bad: &mut Vec<String>) -> crate::Result<()> {
    if !page.until(&format!("{XTERM_TEXT}.trim().length > 0"), 20.0).await? {
        bad.push("the shell drew no prompt".into());
    }
    // NO EVENT: the shell drew its prompt, but when it starts READING keys shows nowhere
    tokio::time::sleep(Duration::from_millis(300)).await;
    Ok(())
}

// ── one run ───────────────────────────────────────────────────────────────────
/// What a scenario's runs carry from one to the next.
#[derive(Default)]
pub struct State {
    /// The hidden cell's agent, read before anything else is placed.
    pub pick_bid: Option<String>,
    /// The first cell's agent before the last `click`.
    pub prev_backend: Option<Value>,
    /// The member the last check saw.
    pub member: Option<Value>,
    /// Its rect.
    pub rect: Value,
    /// Where the move ended.
    pub moved: Option<(Value, Value)>,
    /// The agent of the member removed offline.
    pub orphan: Option<Value>,
    /// The canvas's state cells after the last restart.
    pub tree: Vec<Value>,
    /// The canvas the state named.
    pub tree_canvas: Value,
}

/// Stop the host, apply an OFFLINE edit to the disk (a crash's leftovers), start it
/// again and reload the page.
#[allow(clippy::too_many_arguments)]
pub async fn restart(spec: &Value, page: &Page, host: &mut Host, cwd: &Path, url: &str, state: &mut State, exp: &Value, bad: &mut Vec<String>) -> crate::Result<()> {
    // ONE KERNEL PER DIRECTORY: while it runs, ANY argument is refused, exit 2,
    // "already running" — even a --port that would change it (a swallowed command
    // confuses more than a refusal).
    if spec.get("wrong_port").is_some_and(crate::value::truthy) {
        let r = tokio::time::timeout(
            Duration::from_secs(60),
            tokio::process::Command::new(&host.binary).args(["canvas", "--port", &(host.port + 1).to_string()]).current_dir(cwd).kill_on_drop(true).output(),
        )
        .await
        .map_err(|_| "the refused start did not return in 60 s")??;
        let said = format!("{}{}", String::from_utf8_lossy(&r.stdout), String::from_utf8_lossy(&r.stderr));
        if r.status.code() != Some(2) || !said.contains("already running") {
            bad.push(format!("an argument against the running kernel was not refused: exit {}: {:?}", r.status.code().map_or("None".into(), |c| c.to_string()), tail_of(&said, 300)));
        }
    }
    let code = host.stop().await?;
    if code != 0 {
        bad.push(format!("host exited {code} on SIGTERM"));
    }
    if crate::value::truthy(&exp["lock_released_between"]) && cwd.join(".fantastic/lock.yaml").exists() {
        bad.push("lock.yaml left behind by the stop".into());
    }
    let offline = spec.get("offline").and_then(Value::as_str);
    let ms = members(cwd);
    // a cell IS its agent: removing either offline removes the agent's folder, and the
    // canvas's boot drops the entry it held for it
    match offline {
        Some("remove_backend" | "remove_member") => match ms.first() {
            None => bad.push("no member folder to remove".into()),
            Some(m) => {
                state.orphan = Some(m["id"].clone());
                std::fs::remove_dir_all(cwd.join(FOLDER).join("agents").join(m["_dir"].as_str().unwrap_or("")))?;
            }
        },
        Some(other) => return Err(format!("unknown offline edit {other:?}").into()),
        None => {}
    }
    host.start().await?;
    let st = canvas_state(host.port, CANVAS).await?;
    state.tree = st["cells"].as_array().cloned().unwrap_or_default();
    state.tree_canvas = st["canvas"].clone();
    page.open(url).await
}

/// Click the middle of `sel` (Shift held when `shift`), once it is shown.
pub async fn click(page: &Page, sel: &str, bad: &mut Vec<String>, shift: bool) -> crate::Result<()> {
    // a target SHOWN a moment after the page: a stopped terminal's ▶ is in the DOM from
    // the start, hidden (0×0 at the corner) until its attach finds the program stopped —
    // a click at that rect lands on nothing
    // in the page, else in a frame body's shadow root (what a renderer drew)
    let q = serde_json::to_string(sel)?;
    let find = format!("((s)=>document.querySelector(s) || [...document.querySelectorAll('.agent-frame .frame-body')].map(b=>b.shadowRoot&&b.shadowRoot.querySelector(s)).find(Boolean) || null)({q})");
    page.until(&format!("(()=>{{const e={find};if(!e) return false; const r=e.getBoundingClientRect(); return r.width>0&&r.height>0;}})()"), 10.0).await?;
    let b = page.js(&format!("(()=>{{const e={find};if(!e) return null; const r=e.getBoundingClientRect(); return [r.x,r.y,r.width,r.height];}})()")).await?;
    let n = |i: usize| b.get(i).and_then(Value::as_f64).unwrap_or(0.0);
    if !b.is_array() || n(2) <= 0.0 || n(3) <= 0.0 {
        bad.push(format!("nothing shown to click at {sel}"));
        return Ok(());
    }
    let mods = if shift { 8 } else { 0 }; // CDP modifier bit 8: Shift
    let (x, y) = (n(0) + n(2) / 2.0, n(1) + n(3) / 2.0);
    page.mouse("mousePressed", x, y, 1, mods).await?;
    page.mouse("mouseReleased", x, y, 1, mods).await
}

/// JS: every element matching `inner` inside the frames matching `frames` — in each
/// frame's light DOM (its head) and in its body's shadow root (what its renderer drew).
#[must_use]
pub fn deep_all(frames: &str, inner: &str) -> String {
    format!(
        "((f,s)=>[...document.querySelectorAll(f)].flatMap(a=>{{const r=a.querySelector('.frame-body')?.shadowRoot; return [...a.querySelectorAll(s), ...(r?r.querySelectorAll(s):[])];}}))({},{})",
        js_str(frames),
        js_str(inner)
    )
}

/// The first element [`deep_all`] finds, its box; `None` when there is none.
///
/// # Errors
/// As [`Page::js`].
pub async fn deep_rect(page: &Page, frames: &str, inner: &str) -> crate::Result<Option<crate::cdp::Rect>> {
    let v = page.js(&format!("(()=>{{const e={}[0]; if(!e) return null; const r=e.getBoundingClientRect(); return {{x:r.x,y:r.y,w:r.width,h:r.height}};}})()", deep_all(frames, inner))).await?;
    Ok(crate::cdp::page::rect_of(&v))
}

/// Click the middle of `inner` inside the frames `frames` (shadow roots included), once it is shown.
///
/// # Errors
/// As [`Page::cdp`].
pub async fn click_in(page: &Page, frames: &str, inner: &str, bad: &mut Vec<String>) -> crate::Result<()> {
    page.until(&format!("(()=>{{const e={}[0]; if(!e) return false; const r=e.getBoundingClientRect(); return r.width>0&&r.height>0;}})()", deep_all(frames, inner)), 10.0).await?;
    let Some(r) = deep_rect(page, frames, inner).await?.filter(crate::cdp::Rect::shown) else {
        bad.push(format!("nothing shown to click at {frames} {inner}"));
        return Ok(());
    };
    let (x, y) = r.center();
    page.mouse("mousePressed", x, y, 1, 0).await?;
    page.mouse("mouseReleased", x, y, 1, 0).await
}

/// Type `text` into the first terminal (its xterm lives in a frame's shadow root) and press Enter.
///
/// # Errors
/// As [`Page::cdp`].
pub async fn type_term(page: &Page, text: &str) -> crate::Result<()> {
    page.js(&format!("{}[0]?.focus()", deep_all(".agent-frame", ".xterm-helper-textarea"))).await?;
    page.cdp("Input.insertText", json!({"text": text})).await?;
    page.enter().await
}

/// Right-click a cell's head, then pick `intent` (`hide` | `delete`) from the menu it opens.
pub async fn head_menu(page: &Page, cwd: &Path, intent: &str, bad: &mut Vec<String>) -> crate::Result<()> {
    let Some(r) = page.rect(&format!("{} .frame-head", cell_sel(cwd))).await?.filter(crate::cdp::Rect::shown) else {
        bad.push("no frame head to right-click".into());
        return Ok(());
    };
    let (x, y) = r.center();
    for typ in ["mousePressed", "mouseReleased"] {
        page.cdp("Input.dispatchMouseEvent", json!({"type": typ, "x": x, "y": y, "button": "right", "clickCount": 1})).await?;
    }
    click(page, &format!(".cell-menu button[data-intent=\"{intent}\"]"), bad, false).await
}

fn js_str(s: &str) -> String {
    serde_json::to_string(s).expect("a string is JSON")
}

fn num(v: &Value) -> f64 {
    v.as_f64().unwrap_or(0.0)
}

/// One run of the scenario: its actions, then its expectations; the failures.
#[allow(clippy::too_many_lines)]
pub async fn step(run: &Value, page: &Page, host: &mut Host, cwd: &Path, url: &str, state: &mut State) -> crate::Result<Vec<String>> {
    let mut bad: Vec<String> = Vec::new();
    let exp = run.get("expect").filter(|v| !v.is_null()).cloned().unwrap_or_else(|| json!({}));
    // `pick: hidden` — the file tree's row for the agent of the hidden cell, read before
    // anything else is placed (a placed file tree is a member too) (#133)
    let pick_hidden = run["pick"] == "hidden";
    if pick_hidden {
        state.pick_bid = members(cwd).first().and_then(|m| m["id"].as_str().map(str::to_string));
    }
    if crate::value::truthy(&run["restart"]) {
        restart(&run["restart"], page, host, cwd, url, state, &exp, &mut bad).await?;
    }
    if let Some(d) = run.get("dblclick") {
        // the kind placed from the popup: a terminal (default) or the file tree
        let kind = d["kind"].as_str().unwrap_or("terminal");
        let shown_sel = if kind == "terminal" { ".xterm-helper-textarea" } else { ".files-view" };
        let before = page.js(&format!("{}.length", deep_all(".agent-frame", shown_sel))).await?;
        let (x, y) = (num(&d["x"]), num(&d["y"]));
        for c in [1, 2] {
            page.mouse("mousePressed", x, y, c, 0).await?;
            page.mouse("mouseReleased", x, y, c, 0).await?;
        }
        // the double click opens the SPOT INPUT (after the presets' host call): pick
        // `terminal` in it once the popup's input HAS FOCUS (Input.insertText goes to the
        // focused element), and Enter only once its one `terminal` tile is drawn; with no
        // popup there is nothing to type into
        if !page.until("document.activeElement === document.querySelector('.action-popup input')", 10.0).await? {
            bad.push("no action popup after the double click".into());
            return Ok(bad);
        }
        page.cdp("Input.insertText", json!({"text": kind})).await?;
        if page
            .until(
                &format!("(()=>{{const t=[...document.querySelectorAll('.action-popup .tile')];return t.length === 1 && t[0].querySelector('.lb').textContent === {};}})()", js_str(kind)),
                5.0,
            )
            .await?
        {
            page.cdp("Input.dispatchKeyEvent", json!({"type": "keyDown", "key": "Enter", "code": "Enter", "windowsVirtualKeyCode": 13})).await?;
            page.cdp("Input.dispatchKeyEvent", json!({"type": "keyUp", "key": "Enter", "code": "Enter", "windowsVirtualKeyCode": 13})).await?;
        } else {
            bad.push(format!("the action popup drew no single `{kind}` tile"));
        }
        if !page.until(&format!("{}.length > {}", deep_all(".agent-frame", shown_sel), before), 10.0).await? {
            bad.push(format!("no {kind} appeared after the double click"));
        }
        wait_disk(|| !members(cwd).is_empty(), 15.0).await;
    }
    if let Some(d) = run.get("drag") {
        match page.rect(&format!("{} .frame-head", cell_sel(cwd))).await? {
            None => bad.push("no frame head to drag".into()),
            Some(r) => {
                let (x0, y0) = (r.x + r.w / 2.0 - 40.0, r.y + r.h / 2.0);
                // the head shows while the pointer is on the cell: point at the content
                // first, then up onto the head, as a hand does
                if let Some(body) = page.rect(&format!("{} .frame-body", cell_sel(cwd))).await? {
                    page.cdp("Input.dispatchMouseEvent", json!({"type": "mouseMoved", "x": body.x + body.w / 2.0, "y": body.y + 20.0})).await?;
                    page.cdp("Input.dispatchMouseEvent", json!({"type": "mouseMoved", "x": x0, "y": y0})).await?;
                }
                let (dx, dy) = (num(&d["dx"]), num(&d["dy"]));
                page.mouse("mousePressed", x0, y0, 1, 0).await?;
                for i in 1..9 {
                    let f = f64::from(i) / 8.0;
                    page.cdp("Input.dispatchMouseEvent", json!({"type": "mouseMoved", "x": x0 + dx * f, "y": y0 + dy * f, "button": "left"})).await?;
                }
                page.mouse("mouseReleased", x0 + dx, y0 + dy, 1, 0).await?;
            }
        }
    }
    // ✕ HIDES the cell (the agent lives on); "delete" is Shift+✕ (the agent goes too)
    if crate::value::truthy(&run["close"]) {
        click(page, &format!("{} .close", cell_sel(cwd)), &mut bad, run["close"] == "delete").await?;
    }
    if let Some(intent) = run.get("contextmenu").and_then(Value::as_str) {
        head_menu(page, cwd, intent, &mut bad).await?;
    }
    if let Some(sel) = run.get("click").and_then(Value::as_str) {
        state.prev_backend = Some(members(cwd).first().map_or(Value::Null, |m| m["id"].clone()));
        click(page, sel, &mut bad, false).await?;
    }
    if pick_hidden {
        pick_hidden_step(page, host.port, cwd, state, &mut bad).await?;
    }
    if let Some(t) = run.get("type") {
        if !page.until(&format!("{}.length > 0", deep_all(".agent-frame", ".xterm-helper-textarea")), 10.0).await? {
            bad.push("no terminal to type into".into());
        }
        prompt(page, &mut bad).await?;
        type_term(page, oslayer::for_os(t).as_str().unwrap_or("")).await?;
    }
    if let Some(w) = run.get("before_reload_xterm").and_then(Value::as_str) {
        // a login shell under load can take a while to answer; this returns on the hit
        if !page.until(&format!("{XTERM_TEXT}.includes({})", js_str(w)), 30.0).await? {
            bad.push(format!("the shell never answered {w:?} before the reload"));
        }
    }
    if crate::value::truthy(&run["reload_page"]) {
        page.open(url).await?;
    }
    if let Some(t) = run.get("type_after") {
        if !page.until(&format!("{}.length > 0", deep_all(".agent-frame", ".xterm-helper-textarea")), 10.0).await? {
            bad.push("no terminal to type into after the reload".into());
        }
        prompt(page, &mut bad).await?;
        type_term(page, oslayer::for_os(t).as_str().unwrap_or("")).await?;
    }
    if let Some(spec) = run.get("then_restart") {
        restart(spec, page, host, cwd, url, state, &exp, &mut bad).await?;
    }
    checks(&exp, page, host, cwd, url, state, &mut bad).await?;
    for line in page.logs() {
        bad.push(format!("page: {}", line.chars().take(240).collect::<String>()));
    }
    page.clear_logs();
    Ok(bad)
}

/// `pick: hidden`: the hidden cell shown again — the canvas's own `show` (the page's
/// control) — its frame back on the page, its terminal taking the keys.
async fn pick_hidden_step(page: &Page, port: u16, cwd: &Path, state: &mut State, bad: &mut Vec<String>) -> crate::Result<()> {
    let bid = state.pick_bid.clone().unwrap_or_default();
    let answer = web_call(port, CANVAS, CANVAS, json!({"type": "show", "id": bid}), 10.0).await?;
    if answer.get("error").is_some() || answer.get("place").is_none() {
        bad.push(format!("the canvas did not show {bid}: {answer}"));
    }
    let frame = format!(".agent-frame[data-id=\"{bid}\"]");
    if !page.until(&format!("(()=>{{const f=document.querySelector({}); if(!f) return false; const r=f.getBoundingClientRect(); return r.width>0&&r.height>0;}})()", js_str(&frame)), 10.0).await? {
        bad.push(format!("the frame of {bid} is not shown"));
    }
    // the shown terminal takes the keys
    click_in(page, &cell_sel(cwd), ".xterm-screen", bad).await
}

fn matches_stream_line(l: &str) -> bool {
    // `^\[\d+\] \S+ \S+`
    let Some(rest) = l.strip_prefix('[') else { return false };
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 || !rest[digits..].starts_with("] ") {
        return false;
    }
    let mut it = rest[digits + 2..].split(' ');
    let a = it.next().unwrap_or("");
    let b = it.next().unwrap_or("");
    !a.is_empty() && !b.is_empty() && !a.contains(char::is_whitespace) && !b.starts_with(char::is_whitespace)
}

/// The checks of a run: the page, the disk, the host's stream.
#[allow(clippy::too_many_lines)]
async fn checks(exp: &Value, page: &Page, host: &Host, cwd: &Path, url: &str, state: &mut State, bad: &mut Vec<String>) -> crate::Result<()> {
    let list = |k: &str| -> Vec<String> { exp[k].as_array().into_iter().flatten().map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_string)).collect() };
    for word in list("page_contains") {
        if !page.until(&format!("document.body.innerText.includes({})", js_str(&word)), 10.0).await? {
            bad.push(format!("page lacks {word:?}"));
        }
    }
    for word in list("xterm_contains") {
        if !page.until(&format!("{XTERM_TEXT}.includes({})", js_str(&word)), 10.0).await? {
            let txt = page.js(XTERM_TEXT).await?;
            bad.push(format!("xterm lacks {word:?}: {:?}", tail_of(txt.as_str().unwrap_or(""), 200)));
        }
    }
    for p in list("files_exist") {
        if !wait_disk(|| cwd.join(&p).exists(), 15.0).await {
            bad.push(format!("missing {p}"));
        }
    }
    for p in list("files_absent") {
        if cwd.join(&p).exists() {
            bad.push(format!("present {p} (must not exist)"));
        }
    }
    if let Some(n) = exp.get("canvas_members").and_then(Value::as_u64) {
        if !wait_disk(|| members(cwd).len() as u64 == n, 15.0).await {
            bad.push(format!("{} members under the canvas, want {n}: {:?}", members(cwd).len(), members(cwd).iter().map(|m| m["_dir"].clone()).collect::<Vec<_>>()));
        }
    }
    if let Some(want) = exp.get("member").and_then(Value::as_object) {
        wait_disk(|| members(cwd).first().is_some_and(|m| want.iter().all(|(k, v)| m.get(k).unwrap_or(&Value::Null) == v)), 15.0).await;
    }
    let ms = members(cwd);
    let m = ms.first();
    if let (Some(want), Some(m)) = (exp.get("member").and_then(Value::as_object), m) {
        for (k, v) in want {
            let got = m.get(k).unwrap_or(&Value::Null);
            if got != v {
                bad.push(format!("member {k} {got} != {v}"));
            }
        }
        if m["id"] != m["_dir"] {
            bad.push(format!("member folder {} holds id {}", m["_dir"].as_str().unwrap_or(""), m["id"]));
        }
        state.member = Some(m.clone());
        state.rect = rect_of(host.port, m["id"].as_str().unwrap_or("")).await;
    }
    // a cell is its agent, a child of the canvas: never written beside the canvas, under `user`
    if crate::value::truthy(&exp["not_top_level"]) {
        if let Some(m) = m {
            if cwd.join(".fantastic/agents/user/agents").join(m["id"].as_str().unwrap_or("")).exists() {
                bad.push(format!("{} also written at the top level", m["id"].as_str().unwrap_or("")));
            }
        }
    }
    if crate::value::truthy(&exp["backend_in_group"]) {
        if let Some(m) = m {
            let bid = m["id"].as_str().unwrap_or("").to_string();
            if !wait_disk(|| group_ids(cwd).contains(&bid), 15.0).await {
                bad.push(format!("agent {bid} is not a child of the canvas's folder (record at {:?})", host_record(cwd, &bid)));
            }
        }
    }
    if crate::value::truthy(&exp["backend_kept"]) {
        if let Some(m) = m {
            if m["id"] != state.member.as_ref().map_or(Value::Null, |s| s["id"].clone()) {
                bad.push("the page reload changed the agent".into());
            }
        }
    }
    // a terminal cell is an exec agent placed under the canvas
    if crate::value::truthy(&exp["view_bound"]) {
        if let Some(m) = m {
            let bid = m["id"].as_str().unwrap_or("").to_string();
            wait_disk(|| group_ids(cwd).contains(&bid), 15.0).await;
            if !group_ids(cwd).contains(&bid) {
                bad.push(format!("cell {bid:?} is not a child of canvas_root: {:?}", group_ids(cwd)));
            }
            if m["handler_module"] != "exec_bridge.tools" {
                bad.push(format!("cell {bid:?} is a {}, not an exec agent", m["handler_module"]));
            }
        }
    }
    if crate::value::truthy(&exp["backend_changed"]) {
        if let Some(m) = m {
            if Some(&m["id"]) == state.prev_backend.as_ref() {
                bad.push(format!("the respawn kept agent {}", m["id"]));
            }
        }
    }
    if let Some(n) = exp.get("group_size").and_then(Value::as_u64) {
        if !wait_disk(|| group_ids(cwd).len() as u64 == n, 15.0).await {
            bad.push(format!("{} agents in the canvas's folder, want {n}: {:?}", group_ids(cwd).len(), group_ids(cwd)));
        }
    }
    if let Some(want) = exp.get("backend_record").map(crate::value::truthy) {
        let bid = state.member.as_ref().and_then(|s| s["id"].as_str()).unwrap_or("").to_string();
        if bid.is_empty() {
            bad.push("no id on the member".into());
        } else if !wait_disk(|| host_record(cwd, &bid).is_some() == want, 15.0).await {
            bad.push(format!("host record of {bid}: {}", if want { "missing" } else { "still there" }));
        }
    }
    if crate::value::truthy(&exp["moved"]) {
        if let Some(m) = m {
            let cell = m["id"].as_str().unwrap_or("").to_string();
            let before = state.rect.clone();
            let port = host.port;
            if !wait_async(|| { let (c, b) = (cell.clone(), before["x"].clone()); async move { rect_of(port, &c).await["x"] != b } }, 15.0).await {
                bad.push(format!("x did not move: {} → {}", before["x"], rect_of(port, &cell).await["x"]));
            }
            let r = rect_of(port, &cell).await;
            state.moved = Some((r["x"].clone(), r["y"].clone()));
        }
    }
    if crate::value::truthy(&exp["kept_position"]) {
        if let Some(m) = m {
            let r = rect_of(host.port, m["id"].as_str().unwrap_or("")).await;
            let now = (r["x"].clone(), r["y"].clone());
            if Some(&now) != state.moved.as_ref() {
                bad.push(format!("position after restart {now:?} != {:?}", state.moved));
            }
        }
    }
    // `canvas` is headless: the kernel's message stream is the host's stdout, one line per
    // row (`[<id>] <agent> <kind|role> <verb>? · <first line>`), no escapes.
    if crate::value::truthy(&exp["stream"]) {
        let run = host.last_run();
        if !run.lines().any(matches_stream_line) {
            bad.push("the headless stream printed no `[<id>] <agent> <kind>` line".into());
        }
        if run.contains("\x1b[") {
            bad.push("the headless stream carries escape codes".into());
        }
    }
    // after a restart: what the canvas holds (its state) — `canvas` = it names itself;
    // `member_parent` = exactly one cell, under that canvas; else no cell at all
    if let Some(want) = exp.get("load_tree") {
        let has = |k: &str| want.as_array().is_some_and(|a| a.iter().any(|x| x == k)) || want.get(k).is_some() || want == k;
        let shown = format!("{:?}", state.tree.iter().map(|c| c["id"].clone()).collect::<Vec<_>>());
        if has("canvas") && state.tree_canvas != CANVAS {
            bad.push(format!("the canvas state names no {CANVAS} ({}): {shown}", state.tree_canvas));
        }
        let mut others: Vec<String> = state
            .tree
            .iter()
            .filter(|c| ![TREE_MODULE, CANVAS_MODULE].contains(&c["handler_module"].as_str().unwrap_or("")))
            .filter_map(|c| c["id"].as_str().map(str::to_string))
            .collect();
        let mut seen = std::collections::HashSet::new();
        others.retain(|i| seen.insert(i.clone()));
        if let Some(parent) = want.get("member_parent") {
            if others.len() != 1 || &state.tree_canvas != parent {
                bad.push(format!("canvas cells {others:?} under {}, want one under {parent}", state.tree_canvas));
            }
        } else if !others.is_empty() {
            bad.push(format!("the canvas still has {others:?}"));
        }
    }
    if let Some(n) = exp.get("page_frames") {
        // the frame count lands at `n` the moment the page draws it; the guard bounds a miss
        page.until(&format!("document.querySelectorAll({}).length === {n}", js_str(&cell_sel(cwd))), 5.0).await?;
        // NO EVENT: the count is read after the page has settled, so an extra frame drawn
        // late (got = n + 1) is caught; no event says "nothing more will be drawn"
        tokio::time::sleep(Duration::from_secs(1)).await;
        let got = page.js(&format!("document.querySelectorAll({}).length", js_str(&cell_sel(cwd)))).await?;
        if &got != n {
            bad.push(format!("{got} frames on the page, want {n}"));
        }
    }
    let _ = url;
    Ok(())
}

/// The scenario's `window: {width, height}` — it must name both (no window is guessed).
///
/// # Errors
/// A missing or non-numeric side.
pub fn window(w: &Value) -> crate::Result<(u32, u32)> {
    let side = |k: &str| w[k].as_u64().and_then(|v| u32::try_from(v).ok()).ok_or_else(|| format!("the scenario's window names no {k}"));
    Ok((side("width")?, side("height")?))
}

/// Chrome for the scenario's window, attached to its page.
///
/// # Errors
/// No Chrome, or it never attached.
pub async fn launch_attached(tmp: &Path, window: (u32, u32), name: &str) -> crate::Result<(Chrome, Page)> {
    let exe = chrome_path()?;
    let port = free_port()?;
    let argv = launch_argv(&exe, false, window.0, window.1, port, &tmp.join(name), &[]);
    let mut br = Chrome::launch(argv, &tmp.join(format!("{name}.log")), port)?;
    let page = attach(&mut br, Duration::from_secs(30)).await?;
    Ok((br, page))
}

/// Run the scenario's runs; whether every one was green.
///
/// # Errors
/// The harness could not run (build, Chrome, host).
pub async fn run_all(sc: &Value, tmp: &Path) -> crate::Result<bool> {
    let cwd = tmp.join("work");
    std::fs::create_dir_all(&cwd)?;
    let binary = builds::build_bin(tmp).await?;
    let port = free_port()?;
    let w = &sc["window"];
    let (ww, wh) = window(w)?;
    let exe = chrome_path()?;
    let cdp_port = free_port()?;
    let argv = launch_argv(&exe, false, ww, wh, cdp_port, &tmp.join("chrome"), &[]);
    let mut br = Chrome::launch(argv, &tmp.join("chrome.log"), cdp_port)?;
    let mut host = Host::new(&binary, &cwd, port);
    let mut failures = 0;
    let out: crate::Result<()> = async {
        host.start().await?;
        let url = host.url.clone().expect("started");
        let page = attach(&mut br, Duration::from_secs(30)).await?;
        page.cdp("Runtime.enable", json!({})).await?;
        page.cdp("Page.enable", json!({})).await?;
        page.viewport(i64::from(ww), i64::from(wh)).await?;
        page.open(&url).await?;
        // the page drew its canvas (it read the canvas's state first) before a run acts on it
        page.until("!!document.getElementById('canvas')", 30.0).await?;
        // the blueprint's garage is a cell of the main canvas: hidden, as the frame's own
        // control hides it, so the runs' clicks land on the bare canvas (`Rig::hide_garage`)
        let hid = web_call(port, CANVAS, CANVAS, json!({"type": "hide", "id": super::rig::GARAGE}), 30.0).await?;
        if hid.get("error").is_some() {
            return Err(format!("{CANVAS} hide {}: {hid}", super::rig::GARAGE).into());
        }
        page.until(&format!("!document.querySelector('.agent-frame[data-id=\"{}\"]')", super::rig::GARAGE), 10.0).await?;
        let mut state = State::default();
        for run in sc["runs"].as_array().into_iter().flatten() {
            let bad = step(run, &page, &mut host, &cwd, &url, &mut state).await?;
            println!("  {} {}", if bad.is_empty() { "✓" } else { "✗" }, run["name"].as_str().unwrap_or(""));
            for b in &bad {
                println!("      {b}");
            }
            failures += i32::from(!bad.is_empty());
        }
        Ok(())
    }
    .await;
    if host.running() {
        let _ = host.stop().await;
    }
    br.stop().await;
    out?;
    Ok(failures == 0)
}

/// The scenario file's playing: its title, the runs, then the verdict.
///
/// # Errors
/// The scenario file is unreadable or the harness could not run.
pub async fn run_scenario(sc_path: &Path, code: &str) -> crate::Result<Outcome> {
    let sc: Value = serde_yaml::from_str(&std::fs::read_to_string(sc_path)?)?;
    println!("{code}_{} · {}", sc["id"].as_str().unwrap_or(""), sc["title"].as_str().unwrap_or(""));
    builds::throwaway_home()?;
    let tmp = oslayer::mkdtemp("e2e-canvas-")?;
    let ok = run_all(&sc, &tmp).await;
    if std::env::var("E2E_KEEP").is_ok_and(|v| !v.is_empty()) {
        println!("  kept {}", tmp.display());
    } else {
        let _ = std::fs::remove_dir_all(&tmp);
    }
    let ok = ok?;
    Ok(Outcome::of(ok, if ok { "all runs green" } else { "failures above" }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_announcement_is_the_last_starts() {
        let log = "=== start\nfantastic: the canvas: http://127.0.0.1:1/\n=== start\nnoise\nfantastic: the canvas: http://127.0.0.1:2/ \n";
        assert_eq!(announced(log).as_deref(), Some("http://127.0.0.1:2/"));
        assert_eq!(announced("=== start\nnothing yet\n"), None);
        assert_eq!(last_run("a=== startb"), "b");
    }

    #[test]
    fn a_stream_line_is_id_agent_kind() {
        assert!(matches_stream_line("[12] canvas_root call spawn · x"));
        assert!(!matches_stream_line("fantastic: the canvas: x"));
        assert!(!matches_stream_line("[x] a b"));
        assert!(!matches_stream_line("[3] a"));
    }

    #[test]
    fn the_disk_readers_follow_the_canvas_folder() {
        let d = oslayer::mkdtemp("e2e-unit-disk-").unwrap();
        let kids = d.join(FOLDER).join("agents");
        for (dir, rec) in [
            ("t1", "id: t1\nhandler_module: exec_bridge.tools\n"),
            ("tree", "id: tree\nhandler_module: sidebar.tools\n"),
            ("canvas_garage", "id: canvas_garage\nhandler_module: canvas.tools\n"),
            ("p2", "handler_module: kick\n"),
        ] {
            std::fs::create_dir_all(kids.join(dir)).unwrap();
            std::fs::write(kids.join(dir).join("agent.yaml"), rec).unwrap();
        }
        assert_eq!(records(&d).len(), 4);
        let ms = members(&d);
        assert_eq!(ms.iter().map(|m| m["_dir"].clone()).collect::<Vec<_>>(), vec![json!("p2"), json!("t1")]);
        assert_eq!(ms[0]["id"], "p2", "an id-less record takes its folder's name");
        assert_eq!(tree_cells(&d), vec!["tree".to_string()]);
        assert_eq!(cell_sel(&d), ".agent-frame:not([data-id=\"canvas_garage\"]):not([data-id=\"tree\"])");
        assert_eq!(group_ids(&d), vec!["p2".to_string(), "t1".to_string()]);
        assert!(host_record(&d, "t1").is_some() && host_record(&d, "p2").is_some() && host_record(&d, "zz").is_none());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_web_call_frame_wraps_the_payload() {
        let f = web_call_frame("canvas_root", json!({"type": "state"}));
        assert_eq!(f["type"], "call");
        assert_eq!(f["target"], "canvas_root");
        assert_eq!(f["payload"], json!({"type": "web_call", "payload": {"type": "state"}}));
        assert!(f["id"].as_str().is_some_and(|i| !i.is_empty()));
    }

    #[test]
    fn deep_queries_reach_into_the_shadow_roots() {
        let js = deep_all(".agent-frame", ".xterm-helper-textarea");
        assert!(js.contains("shadowRoot") && js.ends_with("(\".agent-frame\",\".xterm-helper-textarea\")"), "{js}");
    }

    #[test]
    fn xterm_text_keeps_its_newline_escape() {
        assert!(XTERM_TEXT.contains("+'\\n';}"), "{XTERM_TEXT}");
    }
}
