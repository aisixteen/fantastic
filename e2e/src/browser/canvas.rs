//! Run the canvas scenario (E19) — a REAL headless Chrome over CDP, no model
//! 
//!
//! The canvas is a thin web UI: the page holds no store and no AI, and its thin agents
//! are records the host's page loader (`web_loader`, under the host's `canvas_root`
//! node, rooted at `.fantastic/web`) writes as folders under the canvas and hands back
//! on boot; a cell's backend is a direct child of `canvas_root`, beside `static_files`.
//! The runner:
//!
//! 1. builds the product (`fantastic`, whose build packs the canvas app and embeds
//!    `canvas.zip` — the `canvas_page` agent serves it);
//! 2. runs `fantastic canvas --port N` over a fresh directory (it inits from the
//!    blueprint and creates the canvas's page, leg, loader and backend);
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

/// The root view's records, under the page root `canvas`.
pub const ROOT_VIEW: &str = ".fantastic/web/agents/canvas/agents/view_root/agents";

/// The host agent whose view a fresh canvas places as a cell at its left (#698):
/// that tree cell is not this scenario's subject.
pub const TREE_AGENT: &str = "sidebar";

/// The cells' backends on the host: children of `canvas_root`.
pub const FOLDER: &str = ".fantastic/agents/user/agents/web/agents/canvas_page/agents/canvas_root";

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

/// The frame of a call through `user` (as a canvas tab makes one): `forward` to `target`,
/// or `user`'s own verb when `target` is `user`.
#[must_use]
pub fn user_frame(target: &str, payload: Value) -> Value {
    let body = if target == "user" { payload } else { json!({"type": "forward", "target": target, "payload": payload}) };
    json!({"type": "call", "target": "user", "payload": body, "id": crate::ws::token("host-call")})
}

/// A host call the way a canvas tab makes one (see [`user_frame`]).
///
/// # Errors
/// The socket refused, or no answer in 10 s.
pub async fn host_call(port: u16, target: &str, payload: Value) -> crate::Result<Value> {
    fire(port, target, payload, 10.0).await
}

/// [`host_call`] for a call that may take a whole call to answer: each read waits `secs`.
///
/// # Errors
/// The socket refused, or no answer within `secs`.
pub async fn fire(port: u16, target: &str, payload: Value, secs: f64) -> crate::Result<Value> {
    call_on(port, "/user/ws", user_frame(target, payload), Some(&format!("http://127.0.0.1:{port}")), Duration::from_secs_f64(secs)).await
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

/// Every child record of the root view, with its folder as `_dir`.
#[must_use]
pub fn records(cwd: &Path) -> Vec<Value> {
    let d = cwd.join(ROOT_VIEW);
    let mut files: Vec<PathBuf> = std::fs::read_dir(&d)
        .map(|rd| rd.flatten().map(|e| e.path().join("agent.yaml")).filter(|p| p.is_file()).collect())
        .unwrap_or_default();
    files.sort();
    let mut every = Vec::new();
    for f in files {
        // the loader may remove a folder between the listing and the read: a record
        // gone mid-check is simply not there
        if let Ok(mut r) = yaml_of(&f) {
            if let Some(m) = r.as_object_mut() {
                m.insert("_dir".into(), json!(f.parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()));
                every.push(r);
            }
        }
    }
    every
}

/// The tree cells: the root view's cells showing the `TREE_AGENT`'s view.
#[must_use]
pub fn tree_cells(cwd: &Path) -> Vec<String> {
    records(cwd).iter().filter(|m| m["backend_id"] == TREE_AGENT).filter_map(|m| m["_dir"].as_str().map(str::to_string)).collect()
}

/// The root view's cells — every child but its singleton background, a double click's
/// ephemeral selector (the popup's agent, never a cell), its layout and the tree cell.
#[must_use]
pub fn members(cwd: &Path) -> Vec<Value> {
    records(cwd)
        .into_iter()
        .filter(|m| !["background.ts", "selector.ts", "layout.ts"].contains(&m["handler_module"].as_str().unwrap_or("")) && m["backend_id"] != TREE_AGENT)
        .collect()
}

/// The page's cell frames but the tree cell's.
#[must_use]
pub fn cell_sel(cwd: &Path) -> String {
    format!(".agent-frame{}", tree_cells(cwd).iter().map(|i| format!(":not([data-id=\"{i}\"])")).collect::<String>())
}

/// Where `cell` sits in the free canvas: the root view's `layout_canvas` agent's rects
/// (a cell carries no geometry).
#[must_use]
pub fn rect_of(cwd: &Path, cell: &str) -> Value {
    let f = cwd.join(ROOT_VIEW).join("layout_canvas").join("agent.yaml");
    match yaml_of(&f) {
        Ok(v) => v["rects"][cell].as_object().cloned().map_or_else(|| json!({}), Value::Object),
        Err(_) => json!({}),
    }
}

/// The cells' backends: `canvas_root`'s children (a cell names its backend by its own `backend_id`).
#[must_use]
pub fn group_ids(cwd: &Path) -> Vec<String> {
    let d = cwd.join(FOLDER).join("agents");
    let Ok(rd) = std::fs::read_dir(&d) else { return Vec::new() };
    let mut out: Vec<String> = rd
        .flatten()
        .map(|e| e.path().join("agent.yaml"))
        .filter(|f| f.is_file())
        .filter_map(|f| yaml_of(&f).ok())
        .filter_map(|r| r["id"].as_str().map(str::to_string))
        .filter(|id| id != "static_files" && id != "web_loader")
        .collect();
    out.sort();
    out
}

/// The record file of the host agent `agent_id` (outside the page's own store).
#[must_use]
pub fn host_record(cwd: &Path, agent_id: &str) -> Option<PathBuf> {
    oslayer::walk(&cwd.join(".fantastic")).into_iter().find(|f| {
        f.file_name().is_some_and(|n| n == "agent.yaml")
            && !f.to_string_lossy().contains(".fantastic/web")
            && yaml_or_empty(f)["id"] == agent_id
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
    /// The file tree row's agent, read before anything is placed.
    pub pick_bid: Option<String>,
    /// The backend before the last `click`.
    pub prev_backend: Option<Value>,
    /// The member the last check saw.
    pub member: Option<Value>,
    /// Its rect.
    pub rect: Value,
    /// Where the move ended.
    pub moved: Option<(Value, Value)>,
    /// The backend of the member removed offline.
    pub orphan: Option<Value>,
    /// `load_tree`'s `(id, parent_id)` pairs after the last restart.
    pub tree: Vec<(String, Value)>,
    /// The layouts among them.
    pub tree_layouts: Vec<String>,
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
    match offline {
        Some("remove_backend") => {
            let bid = ms.first().and_then(|m| m["backend_id"].as_str());
            match bid.and_then(|b| host_record(cwd, b)) {
                None => bad.push(format!("no backend record to remove ({})", bid.unwrap_or("None"))),
                Some(rec) => std::fs::remove_dir_all(rec.parent().expect("a record sits in its folder"))?,
            }
        }
        Some("remove_member") => match ms.first() {
            None => bad.push("no member folder to remove".into()),
            Some(m) => {
                state.orphan = Some(m["backend_id"].clone());
                std::fs::remove_dir_all(cwd.join(ROOT_VIEW).join(m["_dir"].as_str().unwrap_or("")))?;
            }
        },
        Some(other) => return Err(format!("unknown offline edit {other:?}").into()),
        None => {}
    }
    host.start().await?;
    let tree = host_call(host.port, "web_loader", json!({"type": "load_tree"})).await?;
    let recs = tree["records"].as_array().cloned().unwrap_or_default();
    state.tree = recs.iter().map(|r| (r["id"].as_str().unwrap_or("None").to_string(), r["parent_id"].clone())).collect();
    // a view's layouts (where its cells sit) are no members
    state.tree_layouts = recs.iter().filter(|r| r["handler_module"] == "layout.ts").filter_map(|r| r["id"].as_str().map(str::to_string)).collect();
    page.open(url).await
}

/// Click the middle of `sel` (Shift held when `shift`), once it is shown.
pub async fn click(page: &Page, sel: &str, bad: &mut Vec<String>, shift: bool) -> crate::Result<()> {
    // a target SHOWN a moment after the page: a stopped terminal's ▶ is in the DOM from
    // the start, hidden (0×0 at the corner) until its attach finds the program stopped —
    // a click at that rect lands on nothing
    let q = serde_json::to_string(sel)?;
    page.until(&format!("(()=>{{const e=document.querySelector({q});if(!e) return false; const r=e.getBoundingClientRect(); return r.width>0&&r.height>0;}})()"), 10.0).await?;
    let Some(r) = page.rect(sel).await?.filter(crate::cdp::Rect::shown) else {
        bad.push(format!("nothing shown to click at {sel}"));
        return Ok(());
    };
    let mods = if shift { 8 } else { 0 }; // CDP modifier bit 8: Shift
    let (x, y) = r.center();
    page.mouse("mousePressed", x, y, 1, mods).await?;
    page.mouse("mouseReleased", x, y, 1, mods).await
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
        state.pick_bid = members(cwd).first().and_then(|m| m["backend_id"].as_str().map(str::to_string));
    }
    if crate::value::truthy(&run["restart"]) {
        restart(&run["restart"], page, host, cwd, url, state, &exp, &mut bad).await?;
    }
    if let Some(d) = run.get("dblclick") {
        // the kind placed from the popup: a terminal (default) or the file tree
        let kind = d["kind"].as_str().unwrap_or("terminal");
        let shown_sel = if kind == "terminal" { ".xterm-helper-textarea" } else { ".files-view" };
        let before = page.js(&format!("document.querySelectorAll({}).length", js_str(shown_sel))).await?;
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
        if !page.until(&format!("document.querySelectorAll({}).length > {}", js_str(shown_sel), before), 10.0).await? {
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
        state.prev_backend = Some(members(cwd).first().map_or(Value::Null, |m| m["backend_id"].clone()));
        click(page, sel, &mut bad, false).await?;
    }
    if pick_hidden {
        pick_hidden_step(page, cwd, url, state, &mut bad).await?;
    }
    if let Some(t) = run.get("type") {
        if !page.until("!!document.querySelector('.xterm-helper-textarea')", 10.0).await? {
            bad.push("no terminal to type into".into());
        }
        prompt(page, &mut bad).await?;
        page.type_line(oslayer::for_os(t).as_str().unwrap_or("")).await?;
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
        if !page.until("!!document.querySelector('.xterm-helper-textarea')", 10.0).await? {
            bad.push("no terminal to type into after the reload".into());
        }
        prompt(page, &mut bad).await?;
        page.type_line(oslayer::for_os(t).as_str().unwrap_or("")).await?;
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

/// `pick: hidden`: the file tree's row for the hidden cell's agent, revealed and shown.
async fn pick_hidden_step(page: &Page, cwd: &Path, url: &str, state: &mut State, bad: &mut Vec<String>) -> crate::Result<()> {
    let bid = state.pick_bid.clone().unwrap_or_default();
    let row = format!(".files-view .ft-row.agent[data-agent=\"{bid}\"]");
    // the tree shows the agent's folder through its own verb (`<guid>|<tree>`); the agent
    // folders are read from disk after the tree mounts, so a first `not_found` is asked
    // again for at most 10 s
    // the placed tree's record lands on disk a moment after its frame shows
    let tree_cell = || -> Option<String> {
        members(cwd).iter().find(|m| m["handler_module"] == "files_view.ts").map(|m| m["id"].as_str().or_else(|| m["_dir"].as_str()).unwrap_or("").to_string())
    };
    wait_disk(|| tree_cell().is_some(), 15.0).await;
    let tree = tree_cell();
    if tree.is_none() {
        bad.push(format!("no file tree cell on disk among the members: {:?}", members(cwd).iter().map(|m| m["handler_module"].clone()).collect::<Vec<_>>()));
    }
    let guid = yaml_or_empty(&cwd.join(".fantastic/web/agents/canvas/agent.yaml"))["guid"].clone();
    let port: u16 = crate::cdp::page::origin_of(url).rsplit(':').next().and_then(|p| p.parse().ok()).unwrap_or(0);
    let mut answer = json!({});
    let end = Instant::now() + Duration::from_secs(10);
    if let Some(tree) = &tree {
        while Instant::now() < end {
            answer = host_call(port, &format!("{}|{tree}", guid.as_str().unwrap_or("")), json!({"type": "reveal", "agent": bid})).await?;
            if answer.get("revealed").is_some() || answer["reason"] != "not_found" {
                break;
            }
            // NO EVENT: the tree cell answers not_found until it has loaded; main marks no load
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }
    if answer.get("revealed").is_none() {
        bad.push(format!("the file tree ({}) did not reveal {bid}: {answer}", tree.as_deref().unwrap_or("None")));
    } else if !page.until(&format!("!!document.querySelector({})", js_str(&format!("{row}.hidden"))), 5.0).await? {
        bad.push(format!("the file tree's row for {bid} is not marked hidden"));
    }
    // the row's ↗ views its cell, showing a hidden one (a click only selects a row, and a
    // double-click inside a cell also reaches the canvas's spot popup); the ↗ shows on
    // hover only, so it is clicked in the page
    let go = format!("{row} .go");
    if !page.js_true(&format!("(()=>{{const g=document.querySelector({}); g?.click(); return !!g;}})()", js_str(&go))).await? {
        bad.push(format!("no ↗ on the file tree's row for {bid}"));
    }
    // the shown terminal takes the keys (the row's click moved the focus off it)
    click(page, &format!("{} .xterm-screen", cell_sel(cwd)), bad, false).await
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
            bad.push(format!("{} members under the root view, want {n}: {:?}", members(cwd).len(), members(cwd).iter().map(|m| m["_dir"].clone()).collect::<Vec<_>>()));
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
        state.rect = rect_of(cwd, m["id"].as_str().unwrap_or(""));
    }
    if crate::value::truthy(&exp["not_top_level"]) {
        if let Some(m) = m {
            if cwd.join(".fantastic/web/agents").join(m["id"].as_str().unwrap_or("")).exists() {
                bad.push(format!("{} also written at the loader's top level", m["id"].as_str().unwrap_or("")));
            }
        }
    }
    if crate::value::truthy(&exp["backend_in_group"]) {
        if let Some(m) = m {
            let bid = m["backend_id"].as_str().unwrap_or("").to_string();
            if !wait_disk(|| group_ids(cwd).contains(&bid), 15.0).await {
                bad.push(format!("backend {bid} is not a child of the root view's folder (record at {:?})", host_record(cwd, &bid)));
            }
        }
    }
    if crate::value::truthy(&exp["backend_kept"]) {
        if let Some(m) = m {
            if m["backend_id"] != state.member.as_ref().map_or(Value::Null, |s| s["backend_id"].clone()) {
                bad.push("the page reload changed the backend".into());
            }
        }
    }
    if crate::value::truthy(&exp["view_bound"]) {
        if let Some(m) = m {
            let bid = m["backend_id"].as_str().unwrap_or("").to_string();
            // the cell's `backend_id` names a backend that is on the host, under `canvas_root`
            wait_disk(|| group_ids(cwd).contains(&bid), 15.0).await;
            if !group_ids(cwd).contains(&bid) {
                bad.push(format!("cell {} names backend {bid:?}, not a child of canvas_root: {:?}", m["id"], group_ids(cwd)));
            }
            // the cell's own grant names its backend, and nothing else (the kernel's own `$self` aside)
            let cc: Vec<(&String, &Value)> = m["can_call"].as_object().into_iter().flatten().filter(|(k, _)| k.as_str() != "$self").collect();
            let writes = cc.first().is_some_and(|(_, v)| v.as_array().is_some_and(|a| a.iter().any(|x| x == "write")));
            if cc.len() != 1 || cc[0].0 != &bid || !writes {
                bad.push(format!("cell can_call {:?} does not grant exactly its backend {bid}", cc));
            }
        }
    }
    if crate::value::truthy(&exp["backend_changed"]) {
        if let Some(m) = m {
            if Some(&m["backend_id"]) == state.prev_backend.as_ref() {
                bad.push(format!("the respawn kept backend_id {}", m["backend_id"]));
            }
        }
    }
    if let Some(n) = exp.get("group_size").and_then(Value::as_u64) {
        if !wait_disk(|| group_ids(cwd).len() as u64 == n, 15.0).await {
            bad.push(format!("{} backends in the root view's folder, want {n}: {:?}", group_ids(cwd).len(), group_ids(cwd)));
        }
    }
    if let Some(want) = exp.get("backend_record").map(crate::value::truthy) {
        let bid = state.member.as_ref().and_then(|s| s["backend_id"].as_str()).unwrap_or("").to_string();
        if bid.is_empty() {
            bad.push("no backend_id on the member".into());
        } else if !wait_disk(|| host_record(cwd, &bid).is_some() == want, 15.0).await {
            bad.push(format!("host record of {bid}: {}", if want { "missing" } else { "still there" }));
        }
    }
    if crate::value::truthy(&exp["moved"]) {
        if let Some(m) = m {
            let cell = m["id"].as_str().unwrap_or("").to_string();
            let before = state.rect.clone();
            if !wait_disk(|| rect_of(cwd, &cell)["x"] != before["x"], 15.0).await {
                bad.push(format!("x did not move: {} → {}", before["x"], rect_of(cwd, &cell)["x"]));
            }
            let r = rect_of(cwd, &cell);
            state.moved = Some((r["x"].clone(), r["y"].clone()));
        }
    }
    if crate::value::truthy(&exp["kept_position"]) {
        if let Some(m) = m {
            let r = rect_of(cwd, m["id"].as_str().unwrap_or(""));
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
    if let Some(want) = exp.get("load_tree") {
        let tree: std::collections::HashMap<&str, &Value> = state.tree.iter().map(|(i, p)| (i.as_str(), p)).collect();
        let has = |k: &str| want.as_array().is_some_and(|a| a.iter().any(|x| x == k)) || want.get(k).is_some() || want == k;
        let shown = format!("{:?}", state.tree);
        if has("canvas") {
            if !tree.contains_key("canvas") || tree.get("view_root").copied() != Some(&json!("canvas")) {
                bad.push(format!("load_tree has no canvas with its root view: {shown}"));
            }
            if tree.get("background").copied() != Some(&json!("view_root")) {
                bad.push(format!("load_tree has no background singleton under the root view: {shown}"));
            }
            // the sidebar cell (#608) is seeded under the page root on a first run, like the skin
            // the page's skin (phase 4, #49): a delete-locked singleton under the page root
            if tree.get("skin").copied() != Some(&json!("canvas")) {
                bad.push(format!("load_tree has no skin singleton under the page root: {shown}"));
            }
        }
        let tcs = tree_cells(cwd);
        let mut others: Vec<&str> =
            state.tree.iter().map(|(i, _)| i.as_str()).filter(|i| !["canvas", "view_root", "web_loader", "background", "skin"].contains(i) && !state.tree_layouts.iter().any(|l| l == i) && !tcs.iter().any(|t| t == i)).collect();
        let mut seen = std::collections::HashSet::new();
        others.retain(|i| seen.insert(*i));
        if let Some(parent) = want.get("member_parent") {
            if others.len() != 1 || tree[others[0]] != parent {
                bad.push(format!("load_tree members {:?}, want one under {parent}", others.iter().map(|i| (*i, tree[*i].clone())).collect::<Vec<_>>()));
            }
        } else if !others.is_empty() {
            bad.push(format!("load_tree still has {others:?}"));
        }
    }
    if let Some(n) = exp.get("page_frames") {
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
    fn the_disk_readers_follow_the_loader_layout() {
        let d = oslayer::mkdtemp("e2e-unit-disk-").unwrap();
        let cells = d.join(ROOT_VIEW);
        for (dir, rec) in [
            ("bg", "id: bg\nhandler_module: background.ts\n"),
            ("t1", "id: t1\nhandler_module: terminal_view.ts\nbackend_id: tb\n"),
            ("tree", "id: tree\nhandler_module: files_view.ts\nbackend_id: sidebar\n"),
            ("layout_canvas", "id: layout_canvas\nhandler_module: layout.ts\nrects: {t1: {x: 5, y: 6}}\n"),
        ] {
            std::fs::create_dir_all(cells.join(dir)).unwrap();
            std::fs::write(cells.join(dir).join("agent.yaml"), rec).unwrap();
        }
        assert_eq!(members(&d).len(), 1);
        assert_eq!(members(&d)[0]["_dir"], "t1");
        assert_eq!(tree_cells(&d), vec!["tree".to_string()]);
        assert_eq!(cell_sel(&d), ".agent-frame:not([data-id=\"tree\"])");
        assert_eq!(rect_of(&d, "t1")["x"], 5);
        assert_eq!(rect_of(&d, "none"), json!({}));
        let g = d.join(FOLDER).join("agents");
        for (dir, id) in [("a", "tb"), ("s", "static_files"), ("w", "web_loader")] {
            std::fs::create_dir_all(g.join(dir)).unwrap();
            std::fs::write(g.join(dir).join("agent.yaml"), format!("id: {id}\n")).unwrap();
        }
        assert_eq!(group_ids(&d), vec!["tb".to_string()]);
        assert!(host_record(&d, "tb").is_some() && host_record(&d, "zz").is_none());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn xterm_text_keeps_its_newline_escape() {
        assert!(XTERM_TEXT.contains("+'\\n';}"), "{XTERM_TEXT}");
    }
}
