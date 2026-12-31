//! Run the canvas scenario (E19) — a REAL headless Chrome over CDP, no model
//!
//!
//! The canvas page is a thin client: it holds no store, no agents and no AI. Every cell
//! is an AGENT, a child of the canvas (`canvas_root`, under the root); where it sits (and
//! hidden/min/max/pin) is the canvas's state in `memory`, read with the canvas's
//! `state`. The page calls the agents' own verbs, as its leg.
//! The runner:
//!
//! 1. builds the product (`fantastic`, whose build embeds the canvas app's module files —
//!    the `canvas_page` agent serves them);
//! 2. runs `fantastic canvas` over a fresh directory (it inits from the blueprint; its web
//!    host binds a port the OS picks and records it);
//! 3. drives the page in headless Chrome (dblclick, typing, drag, close) and restarts
//!    the host between runs;
//! 4. checks every step on the page AND on disk.
//!
//! Chrome is required (`CHROME` or the macOS app path); a missing one fails loud.

use super::builds;
use super::host_proc::Proc;
use crate::cdp::chrome::{chrome_path, launch_argv};
use crate::cdp::{attach, Chrome, Page};
use crate::oslayer;
use crate::ui::Ui;
use crate::verdict::Outcome;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;

/// The main canvas: the page opened without `?canvas`.
pub const CANVAS: &str = "canvas_root";

/// The tree agent's bundle: a frame showing it is the tree cell, not this scenario's subject.
pub const TREE_MODULE: &str = "agents.tools";

/// A canvas's own bundle: a nested canvas (the blueprint's garage) is no scenario cell.
pub const CANVAS_MODULE: &str = "canvas.tools";

/// The main canvas's folder in a project: its children (the cells) are in `agents/`.
pub const FOLDER: &str = ".fantastic/agents/canvas_root";

// ── the host: the product, headless ───────────────────────────────────────────
/// `fantastic canvas` over a project dir.
pub struct Host {
    /// The product binary.
    pub binary: PathBuf,
    /// The project dir it runs over.
    pub cwd: PathBuf,
    /// The port its web host serves on: its record, read at each start.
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
    pub fn new(binary: &Path, cwd: &Path) -> Self {
        let log = cwd.parent().unwrap_or(cwd).join("host.log");
        Self {
            binary: binary.to_path_buf(),
            cwd: cwd.to_path_buf(),
            port: 0,
            child: None,
            log,
            url: None,
        }
    }

    /// Start it, waiting for the canvas url it announces. No port is named: the first run's
    /// web host binds one the OS picks and records it, a later run serves on the recorded one,
    /// and the port is read from that record.
    ///
    /// # Errors
    /// The host exited, or never announced the canvas in 30 s.
    pub async fn start(&mut self) -> crate::Result<()> {
        {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.log)?;
            f.write_all(b"\n=== start\n")?;
        }
        let out = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log)?;
        let err = out.try_clone()?;
        let mut cmd = tokio::process::Command::new(&self.binary);
        cmd.arg("canvas")
            .current_dir(&self.cwd)
            .stdin(Stdio::null())
            .stdout(out)
            .stderr(err);
        // guarded from the spawn: an error, a cancel or no announcement kills the group
        let mut child = Proc::spawn(&mut cmd)?;
        // the host log's own file events end the wait; the host's exit ends it too
        let log = self.log.clone();
        let mut url = None;
        tokio::select! {
            _ = crate::fswatch::until(&self.log, || { url = announced(&oslayer::read_lossy(&log)); url.is_some() }, 30.0) => {}
            code = child.exit() => {
                return Err(format!("host exited {code}:\n{}", tail_of(&oslayer::read_lossy(&self.log), 2000)).into());
            }
        }
        if let Some(u) = url {
            let web = self.cwd.join(".fantastic/agents/web");
            let rec = web.join("agent.yaml");
            self.port = crate::host::bound_port(
                &web,
                || crate::host::recorded_port(&rec),
                child.exit(),
                &self.log,
            )
            .await?;
            self.url = Some(u);
            self.child = Some(child);
            return Ok(());
        }
        Err(format!(
            "the host never announced the canvas:\n{}",
            tail_of(&oslayer::read_lossy(&self.log), 2000)
        )
        .into())
    }

    /// Stop it with its SIGTERM; its exit code.
    ///
    /// # Errors
    /// It did not stop in 20 s.
    pub async fn stop(&mut self) -> crate::Result<i32> {
        let Some(mut child) = self.child.take() else {
            return Ok(0);
        };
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
    last_run(log).lines().find_map(|l| {
        l.strip_prefix("fantastic: the canvas: ")
            .map(|u| u.trim().to_string())
    })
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
pub async fn call_on(
    port: u16,
    path: &str,
    frame: Value,
    origin: Option<&str>,
    per_read: Duration,
) -> crate::Result<Value> {
    let fid = frame["id"].clone();
    let mut req = format!("ws://127.0.0.1:{port}{path}").into_client_request()?;
    if let Some(origin) = origin {
        req.headers_mut().insert("Origin", origin.parse()?);
    }
    let (mut ws, _) = tokio::time::timeout(
        Duration::from_secs(30),
        tokio_tungstenite::connect_async(req),
    )
    .await
    .map_err(|_| "call_on: no upgrade in 30 s")??;
    ws.send(Message::Text(frame.to_string())).await?;
    loop {
        let m = tokio::time::timeout(per_read, ws.next())
            .await
            .map_err(|_| format!("call_on: no answer in {} s", per_read.as_secs()))?
            .ok_or("call_on: the socket closed")??;
        let Message::Text(t) = m else { continue };
        let Ok(v) = serde_json::from_str::<Value>(&t) else {
            continue;
        };
        if let Some(answer) = crate::ws::call_answer(&v, &fid) {
            let _ = ws.close(None).await;
            return Ok(answer);
        }
    }
}

/// The frame of a call the way the canvas page sends one: `call {target, payload}`, the
/// payload the agent's own verb.
#[must_use]
pub fn page_call_frame(target: &str, payload: Value) -> Value {
    json!({"type": "call", "target": target, "payload": payload, "id": crate::ws::token("page-call")})
}

/// A call as the page of canvas `canvas` makes it: a socket on `/<canvas>/ws` (the page's
/// origin), the call judged as the page's leg; the settle's data (a refusal is data).
/// Each read waits `secs`.
///
/// # Errors
/// The socket refused, or no answer within `secs`.
pub async fn page_call(
    port: u16,
    canvas: &str,
    target: &str,
    payload: Value,
    secs: f64,
) -> crate::Result<Value> {
    call_on(
        port,
        &format!("/{canvas}/ws"),
        page_call_frame(target, payload),
        Some(&format!("http://127.0.0.1:{port}")),
        Duration::from_secs_f64(secs),
    )
    .await
}

/// ONE EVENT put on agent `target` from a socket of the host: connect to `path` (the page's
/// origin), send the wire's `emit` frame; every watcher of `target` hears `payload`.
///
/// # Errors
/// The socket refused.
pub async fn emit_on(port: u16, path: &str, target: &str, payload: &Value) -> crate::Result<()> {
    let mut req = format!("ws://127.0.0.1:{port}{path}").into_client_request()?;
    req.headers_mut()
        .insert("Origin", format!("http://127.0.0.1:{port}").parse()?);
    let (mut ws, _) = tokio::time::timeout(
        Duration::from_secs(30),
        tokio_tungstenite::connect_async(req),
    )
    .await
    .map_err(|_| "emit: no upgrade in 30 s")??;
    ws.send(Message::Text(
        json!({"type": "emit", "target": target, "payload": payload}).to_string(),
    ))
    .await?;
    // an `emit` is fire-and-forget (no ack): the close handshake is the event. The host reads
    // its frames in order, so its answer to the close says the emit before it was taken
    // (the guard bounds a host that never answers)
    let _ = ws.close(None).await;
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        while ws.next().await.is_some() {}
    })
    .await;
    Ok(())
}

/// The state of canvas `canvas`: its own `state`.
///
/// # Errors
/// As [`page_call`].
pub async fn canvas_state(port: u16, canvas: &str) -> crate::Result<Value> {
    page_call(port, canvas, canvas, json!({"type": "state"}), 10.0).await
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
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path().join("agent.yaml"))
                .filter(|p| p.is_file())
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    let mut every = Vec::new();
    for f in files {
        // a delete may remove a folder between the listing and the read: a record gone
        // mid-check is simply not there
        if let Ok(mut r) = yaml_of(&f) {
            if let Some(m) = r.as_object_mut() {
                let dir = f
                    .parent()
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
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
    records(cwd)
        .iter()
        .filter(|m| m["handler_module"] == TREE_MODULE)
        .filter_map(|m| m["_dir"].as_str().map(str::to_string))
        .collect()
}

/// Whether `agent` is one of the blueprint's own cells ([`super::rig::SHIPPED`]), no cell of the scenario.
fn shipped(agent: &Value) -> bool {
    super::rig::SHIPPED.iter().any(|id| agent["id"] == *id)
}

/// The scenario's cells: the main canvas's children but the tree cell and a nested canvas.
#[must_use]
pub fn members(cwd: &Path) -> Vec<Value> {
    records(cwd)
        .into_iter()
        .filter(|m| {
            ![TREE_MODULE, CANVAS_MODULE].contains(&m["handler_module"].as_str().unwrap_or(""))
        })
        .filter(|m| !shipped(m))
        .collect()
}

/// The agent ids of the scenario's cells on the page: the frames but the tree cell's and a nested canvas's ([`members`]).
///
/// # Errors
/// The page's.
pub async fn cell_frames(page: &Page, cwd: &Path) -> crate::Result<Vec<String>> {
    let skip: Vec<String> = records(cwd)
        .into_iter()
        .filter(|m| {
            [TREE_MODULE, CANVAS_MODULE].contains(&m["handler_module"].as_str().unwrap_or(""))
        })
        .filter_map(|m| m["_dir"].as_str().map(str::to_string))
        .collect();
    Ok(Ui::new(page)
        .canvas()
        .cells()
        .await?
        .into_iter()
        .filter(|c| !skip.contains(c))
        .collect())
}

/// The first scenario cell's agent id.
fn first_cell(cwd: &Path) -> Option<String> {
    members(cwd)
        .first()
        .and_then(|m| m["id"].as_str().map(str::to_string))
}

/// The scenario cell the page draws a frame for (an older cell may sit hidden on disk first); the first member when none is drawn.
async fn shown_cell(page: &Page, cwd: &Path) -> String {
    let ui = Ui::new(page);
    // a cell just placed draws a moment after its record is on disk
    let _ = ui
        .until(10.0, || async {
            let frames = ui.frames().await?;
            Ok(members(cwd)
                .iter()
                .filter_map(|m| m["id"].as_str())
                .any(|id| frames.iter().any(|f| f == id)))
        })
        .await;
    let frames = ui.frames().await.unwrap_or_default();
    members(cwd)
        .iter()
        .filter_map(|m| m["id"].as_str())
        .find(|id| frames.iter().any(|f| f == id))
        .map(str::to_string)
        .or_else(|| first_cell(cwd))
        .unwrap_or_default()
}

/// Where `cell` sits on the main canvas: its `place` in the canvas's state (`{}` when the
/// canvas holds none for it or does not answer).
pub async fn rect_of(port: u16, cell: &str) -> Value {
    let Ok(st) = canvas_state(port, CANVAS).await else {
        return json!({});
    };
    st["cells"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|c| c["id"] == cell)
        .map_or_else(|| json!({}), |c| c["place"].clone())
}

/// The scenario's cells' ids ([`members`]), sorted.
#[must_use]
pub fn group_ids(cwd: &Path) -> Vec<String> {
    let mut out: Vec<String> = members(cwd)
        .iter()
        .filter_map(|r| r["id"].as_str().map(str::to_string))
        .collect();
    out.sort();
    out
}

/// The record file of the host agent `agent_id`.
#[must_use]
pub fn host_record(cwd: &Path, agent_id: &str) -> Option<PathBuf> {
    oslayer::walk(&cwd.join(".fantastic"))
        .into_iter()
        .find(|f| {
            f.file_name().is_some_and(|n| n == "agent.yaml")
                && (f
                    .parent()
                    .and_then(|p| p.file_name())
                    .is_some_and(|n| n == agent_id)
                    || yaml_or_empty(f)["id"] == agent_id)
        })
}

/// Wait until `cond` holds, resuming on each file change under `root`, at most `timeout` s
/// (the failure guard); it is read once more at the guard.
pub async fn wait_disk(root: &Path, cond: impl FnMut() -> bool, timeout: f64) -> bool {
    crate::fswatch::until(root, cond, timeout).await
}

/// [`wait_disk`] for a condition that asks the host: asked again every 200 ms, at most `timeout` s, once more at the deadline.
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
    // a login shell under load (a busy machine) takes a while: the wait ends on the prompt
    if !Ui::new(page)
        .until(60.0, || async {
            Ok(!Ui::new(page).terminals_text().await?.trim().is_empty())
        })
        .await?
    {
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
    /// The agent a `close: hide` step hid: the one a later `pick: hidden` shows again (another agent
    /// may sit hidden too: a shell that exited has its view closed).
    pub hid: Option<String>,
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
pub async fn restart(
    spec: &Value,
    page: &Page,
    host: &mut Host,
    cwd: &Path,
    url: &str,
    state: &mut State,
    exp: &Value,
    bad: &mut Vec<String>,
) -> crate::Result<()> {
    // ONE KERNEL PER DIRECTORY: while it runs, ANY argument is refused, exit 2,
    // "already running" — even a --port that would change it (a swallowed command
    // confuses more than a refusal).
    if spec.get("wrong_port").is_some_and(crate::value::truthy) {
        let r = tokio::time::timeout(
            Duration::from_secs(60),
            tokio::process::Command::new(&host.binary)
                .args(["canvas", "--port", &(host.port + 1).to_string()])
                .current_dir(cwd)
                .kill_on_drop(true)
                .output(),
        )
        .await
        .map_err(|_| "the refused start did not return in 60 s")??;
        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&r.stdout),
            String::from_utf8_lossy(&r.stderr)
        );
        if r.status.code() != Some(2) || !said.contains("already running") {
            bad.push(format!(
                "an argument against the running kernel was not refused: exit {}: {:?}",
                r.status.code().map_or("None".into(), |c| c.to_string()),
                tail_of(&said, 300)
            ));
        }
    }
    let code = host.stop().await?;
    if code != 0 {
        bad.push(format!("host exited {code} on SIGTERM"));
    }
    if crate::value::truthy(&exp["lock_released_between"])
        && cwd.join(".fantastic/lock.yaml").exists()
    {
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
                std::fs::remove_dir_all(
                    cwd.join(FOLDER)
                        .join("agents")
                        .join(m["_dir"].as_str().unwrap_or("")),
                )?;
            }
        },
        Some(other) => return Err(format!("unknown offline edit {other:?}").into()),
        None => {}
    }
    host.start().await?;
    let st = canvas_state(host.port, CANVAS).await?;
    state.tree = st["cells"].as_array().cloned().unwrap_or_default();
    state.tree_canvas = st["canvas"].clone();
    reopen(page, url).await
}

/// Open the page again, until its free canvas is up.
async fn reopen(page: &Page, url: &str) -> crate::Result<()> {
    page.open(url).await?;
    super::canvas_user::ready(page).await?;
    Ok(())
}

/// Type `text` into the first terminal and press Enter.
///
/// # Errors
/// As [`Page::cdp`].
pub async fn type_term(page: &Page, text: &str) -> crate::Result<()> {
    let ui = Ui::new(page);
    let Some(id) = ui.canvas().terminals().await?.into_iter().next() else {
        return Err("type_term: no terminal on the page".into());
    };
    ui.terminal(&id).type_raw(text).await
}

/// What the exec agent `id` itself holds of its terminal: its last lines, as printed. Read with
/// `tail`, never `output`: a re-attaching page's `output` clears what the page has not taken yet.
/// What cannot be read is said, never an error: this is told beside a failure.
async fn terminal_record(port: u16, id: &str) -> String {
    let status = match page_call(port, CANVAS, id, json!({"type": "status"}), 10.0).await {
        Ok(v) => v,
        Err(e) => return format!("status of {id}: {e}"),
    };
    let Some(job) = terminal_job(&status) else {
        return format!("{id} holds no terminal job: {status}");
    };
    let ask = json!({"type": "tail", "job_id": job, "lines": 20});
    match page_call(port, CANVAS, id, ask, 10.0).await {
        Ok(v) => said_of_job(&v),
        Err(e) => format!("tail of {id}, job {job}: {e}"),
    }
}

/// The newest terminal job in an exec agent's `status`, running or ended.
fn terminal_job(status: &Value) -> Option<i64> {
    status["jobs"]
        .as_array()?
        .iter()
        .filter(|j| j["pty"] == true)
        .filter_map(|j| j["job_id"].as_i64())
        .max()
}

/// A job's `tail` in one line: its state, how many lines it printed, the last of them. An answer
/// with no lines (a refusal) is told as it came.
fn said_of_job(tail: &Value) -> String {
    let Some(lines) = tail["lines"].as_array() else {
        return tail.to_string();
    };
    let text: Vec<&str> = lines.iter().filter_map(|l| l["line"].as_str()).collect();
    format!(
        "job {} is {}, {} lines printed, the last {:?}",
        tail["job_id"],
        tail["status"].as_str().unwrap_or("?"),
        tail["printed"],
        tail_of(&text.join("\n"), 1000)
    )
}

/// Right-click a cell's head, then pick `intent` (`hide` | `delete`) from the menu it opens.
pub async fn head_menu(
    page: &Page,
    cwd: &Path,
    intent: &str,
    bad: &mut Vec<String>,
) -> crate::Result<()> {
    let ui = Ui::new(page);
    let id = shown_cell(page, cwd).await;
    if id.is_empty() {
        bad.push("no cell to right-click".into());
        return Ok(());
    }
    ui.cell(&id).part("frame-head").right_click().await?;
    ui.at(&[
        crate::ui::Q::part("cell-menu"),
        crate::ui::Q::part(&format!("menu:{intent}")),
    ])
    .click()
    .await
}

/// How many cells of `kind` (`terminal`, the file tree) the page draws.
async fn kind_cells(ui: &Ui<'_>, kind: &str) -> crate::Result<usize> {
    if kind == "terminal" {
        return Ok(ui.canvas().terminals().await?.len());
    }
    let mut n = 0;
    for c in ui.canvas().cells().await? {
        n += usize::from(ui.tree(&c).drawn().await?);
    }
    Ok(n)
}

fn js_str(s: &str) -> String {
    serde_json::to_string(s).expect("a string is JSON")
}

fn num(v: &Value) -> f64 {
    v.as_f64().unwrap_or(0.0)
}

/// One run of the scenario: its actions, then its expectations; the failures.
#[allow(clippy::too_many_lines)]
pub async fn step(
    run: &Value,
    page: &Page,
    host: &mut Host,
    cwd: &Path,
    url: &str,
    state: &mut State,
) -> crate::Result<Vec<String>> {
    let mut bad: Vec<String> = Vec::new();
    let exp = run
        .get("expect")
        .filter(|v| !v.is_null())
        .cloned()
        .unwrap_or_else(|| json!({}));
    // `pick: hidden` — the file tree's row for the agent of the hidden cell, read before
    // anything else is placed (a placed file tree is a member too) (#133)
    let pick_hidden = run["pick"] == "hidden";
    if pick_hidden {
        state.pick_bid = state.hid.clone().or_else(|| {
            members(cwd)
                .first()
                .and_then(|m| m["id"].as_str().map(str::to_string))
        });
    }
    if crate::value::truthy(&run["restart"]) {
        restart(&run["restart"], page, host, cwd, url, state, &exp, &mut bad).await?;
    }
    if let Some(d) = run.get("dblclick") {
        // the kind placed from the popup: a terminal (default) or the file tree
        let kind = d["kind"].as_str().unwrap_or("terminal");
        let ui = Ui::new(page);
        let before = kind_cells(&ui, kind).await?;
        let (x, y) = (num(&d["x"]), num(&d["y"]));
        // the scenario's spot is the canvas pane's own; the nearest bare spot is the one used (columns and docks may cover the rest)
        let origin = ui
            .canvas()
            .pane()
            .rect()
            .await?
            .map_or((0.0, 0.0), |r| (r.x, r.y));
        let Some((x, y)) = ui.canvas().free_spot(origin.0 + x, origin.1 + y).await? else {
            bad.push(format!("no bare spot on the canvas for the {kind}"));
            return Ok(bad);
        };
        // the double click opens the SPOT INPUT (after the presets' host call): `kind` is typed into it and Enter placed
        if let Err(e) = ui.popup().spot(x, y, kind).await {
            bad.push(format!("no {kind} placed from the action popup: {e}"));
            return Ok(bad);
        }
        if !ui
            .until(10.0, || async { Ok(kind_cells(&ui, kind).await? > before) })
            .await?
        {
            bad.push(format!("no {kind} appeared after the double click"));
        }
        wait_disk(cwd, || !members(cwd).is_empty(), 15.0).await;
    }
    if let Some(d) = run.get("drag") {
        let ui = Ui::new(page);
        let id = shown_cell(page, cwd).await;
        match ui.cell(&id).part("frame-head").rect().await? {
            None => bad.push("no frame head to drag".into()),
            Some(r) => {
                let (x0, y0) = (r.x + r.w / 2.0 - 40.0, r.y + r.h / 2.0);
                // the head shows while the pointer is on the cell: point at the content
                // first, then up onto the head, as a hand does
                if let Some(body) = ui.cell(&id).body().rect().await? {
                    page.cdp("Input.dispatchMouseEvent", json!({"type": "mouseMoved", "x": body.x + body.w / 2.0, "y": body.y + 20.0})).await?;
                    page.cdp(
                        "Input.dispatchMouseEvent",
                        json!({"type": "mouseMoved", "x": x0, "y": y0}),
                    )
                    .await?;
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
        let id = shown_cell(page, cwd).await;
        if run["close"] == "hide" {
            state.hid = Some(id.clone());
        }
        let cell = Ui::new(page).cell(&id);
        // the agent that stays behind a hidden cell is a running shell: hidden before it has started, it would come back stopped
        if run["close"] == "hide" {
            prompt(page, &mut bad).await?;
        }
        // a cell under another one: a click on its head raises it first
        if let Some(h) = cell.part("frame-head").rect().await? {
            page.mouse("mouseMoved", h.x + h.w / 2.0 - 40.0, h.y + h.h / 2.0, 0, 0)
                .await?;
            page.mouse(
                "mousePressed",
                h.x + h.w / 2.0 - 40.0,
                h.y + h.h / 2.0,
                1,
                0,
            )
            .await?;
            page.mouse(
                "mouseReleased",
                h.x + h.w / 2.0 - 40.0,
                h.y + h.h / 2.0,
                1,
                0,
            )
            .await?;
        }
        let close = cell.part("close");
        if run["close"] == "delete" {
            close.click_shift().await?;
        } else {
            close.click().await?;
        }
    }
    if let Some(intent) = run.get("contextmenu").and_then(Value::as_str) {
        head_menu(page, cwd, intent, &mut bad).await?;
    }
    // a part of the cell: `terminal-start` (the human's ▶ on a stopped terminal)
    if let Some(part) = run.get("click").and_then(Value::as_str) {
        state.prev_backend = Some(
            members(cwd)
                .first()
                .map_or(Value::Null, |m| m["id"].clone()),
        );
        let ui = Ui::new(page);
        let id = shown_cell(page, cwd).await;
        // after a restart the page draws the terminal anew: its part is waited for
        let target = ui.cell(&id).part(part);
        ui.until(30.0, || async { target.shown().await }).await?;
        if let Err(e) = target.click().await {
            bad.push(format!("nothing shown to click at {part}: {e}"));
        }
    }
    if pick_hidden {
        pick_hidden_step(page, host.port, cwd, state, &mut bad).await?;
    }
    if let Some(t) = run.get("type") {
        if !Ui::new(page)
            .until(10.0, || async {
                Ok(!Ui::new(page).canvas().terminals().await?.is_empty())
            })
            .await?
        {
            bad.push("no terminal to type into".into());
        }
        prompt(page, &mut bad).await?;
        type_term(page, oslayer::for_os(t).as_str().unwrap_or("")).await?;
    }
    if let Some(w) = run.get("before_reload_xterm").and_then(Value::as_str) {
        // a login shell under load can take a while to answer; this returns on the hit
        if !Ui::new(page)
            .until(30.0, || async {
                Ok(Ui::new(page).terminals_text().await?.contains(w))
            })
            .await?
        {
            // #1424: whether the keys reached the shell, and whether only the page misses its answer
            let ui = Ui::new(page);
            let shows = ui.terminals_text().await?;
            let id = ui.canvas().terminals().await?.into_iter().next();
            let holds = match id {
                Some(id) => terminal_record(host.port, &id).await,
                None => "no terminal on the page to ask".into(),
            };
            bad.push(format!(
                "the shell never answered {w:?} before the reload; the page shows {:?}; the exec agent: {holds}",
                tail_of(shows.trim_end(), 400)
            ));
        }
    }
    if crate::value::truthy(&run["reload_page"]) {
        reopen(page, url).await?;
    }
    if let Some(t) = run.get("type_after") {
        if !Ui::new(page)
            .until(10.0, || async {
                Ok(!Ui::new(page).canvas().terminals().await?.is_empty())
            })
            .await?
        {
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
        bad.push(format!(
            "page: {}",
            line.chars().take(240).collect::<String>()
        ));
    }
    page.clear_logs();
    Ok(bad)
}

/// `pick: hidden`: the hidden cell shown again — the canvas's own `show` (the page's
/// control) — its frame back on the page, its terminal taking the keys.
async fn pick_hidden_step(
    page: &Page,
    port: u16,
    cwd: &Path,
    state: &mut State,
    bad: &mut Vec<String>,
) -> crate::Result<()> {
    let bid = state.pick_bid.clone().unwrap_or_default();
    let answer = page_call(
        port,
        CANVAS,
        CANVAS,
        json!({"type": "show", "id": bid}),
        10.0,
    )
    .await?;
    if answer.get("error").is_some() || answer.get("place").is_none() {
        bad.push(format!("the canvas did not show {bid}: {answer}"));
    }
    let ui = Ui::new(page);
    if !ui
        .until(10.0, || async { ui.cell(&bid).frame().shown().await })
        .await?
    {
        bad.push(format!("the frame of {bid} is not shown"));
    }
    // the shown terminal takes the keys: its renderer draws a moment after the frame is shown
    let drawn = ui
        .until(20.0, || async {
            Ok(ui.canvas().terminals().await?.contains(&bid))
        })
        .await?;
    if !drawn {
        bad.push(format!("the terminal of {bid} is not drawn in its frame"));
    }
    if let Err(e) = ui.cell(&bid).part("terminal").click().await {
        bad.push(format!("nothing shown to click in the terminal: {e}"));
    }
    let _ = cwd;
    Ok(())
}

fn matches_stream_line(l: &str) -> bool {
    // `^\[\d+\] \S+ \S+`
    let Some(rest) = l.strip_prefix('[') else {
        return false;
    };
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 || !rest[digits..].starts_with("] ") {
        return false;
    }
    let mut it = rest[digits + 2..].split(' ');
    let a = it.next().unwrap_or("");
    let b = it.next().unwrap_or("");
    !a.is_empty()
        && !b.is_empty()
        && !a.contains(char::is_whitespace)
        && !b.starts_with(char::is_whitespace)
}

/// The checks of a run: the page, the disk, the host's stream.
#[allow(clippy::too_many_lines)]
async fn checks(
    exp: &Value,
    page: &Page,
    host: &Host,
    cwd: &Path,
    url: &str,
    state: &mut State,
    bad: &mut Vec<String>,
) -> crate::Result<()> {
    let list = |k: &str| -> Vec<String> {
        exp[k]
            .as_array()
            .into_iter()
            .flatten()
            .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_string))
            .collect()
    };
    for word in list("page_contains") {
        if !page
            .until(
                &format!("document.body.innerText.includes({})", js_str(&word)),
                10.0,
            )
            .await?
        {
            bad.push(format!("page lacks {word:?}"));
        }
    }
    for word in list("xterm_contains") {
        let ui = Ui::new(page);
        if !ui
            .until(10.0, || async {
                Ok(ui.terminals_text().await?.contains(&word))
            })
            .await?
        {
            let txt = ui.terminals_text().await?;
            bad.push(format!("xterm lacks {word:?}: {:?}", tail_of(&txt, 200)));
        }
    }
    for p in list("files_exist") {
        if !wait_disk(cwd, || cwd.join(&p).exists(), 15.0).await {
            bad.push(format!("missing {p}"));
        }
    }
    for p in list("files_absent") {
        if cwd.join(&p).exists() {
            bad.push(format!("present {p} (must not exist)"));
        }
    }
    if let Some(n) = exp.get("canvas_members").and_then(Value::as_u64) {
        if !wait_disk(cwd, || members(cwd).len() as u64 == n, 15.0).await {
            bad.push(format!(
                "{} members under the canvas, want {n}: {:?}",
                members(cwd).len(),
                members(cwd)
                    .iter()
                    .map(|m| m["_dir"].clone())
                    .collect::<Vec<_>>()
            ));
        }
    }
    if let Some(want) = exp.get("member").and_then(Value::as_object) {
        wait_disk(
            cwd,
            || {
                members(cwd).first().is_some_and(|m| {
                    want.iter()
                        .all(|(k, v)| m.get(k).unwrap_or(&Value::Null) == v)
                })
            },
            15.0,
        )
        .await;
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
            bad.push(format!(
                "member folder {} holds id {}",
                m["_dir"].as_str().unwrap_or(""),
                m["id"]
            ));
        }
        state.member = Some(m.clone());
        state.rect = rect_of(host.port, m["id"].as_str().unwrap_or("")).await;
    }
    // a cell is its agent, a child of the canvas: never written beside the canvas, under the root
    if crate::value::truthy(&exp["not_top_level"]) {
        if let Some(m) = m {
            if cwd
                .join(".fantastic/agents")
                .join(m["id"].as_str().unwrap_or(""))
                .exists()
            {
                bad.push(format!(
                    "{} also written at the top level",
                    m["id"].as_str().unwrap_or("")
                ));
            }
        }
    }
    if crate::value::truthy(&exp["backend_in_group"]) {
        if let Some(m) = m {
            let bid = m["id"].as_str().unwrap_or("").to_string();
            if !wait_disk(cwd, || group_ids(cwd).contains(&bid), 15.0).await {
                bad.push(format!(
                    "agent {bid} is not a child of the canvas's folder (record at {:?})",
                    host_record(cwd, &bid)
                ));
            }
        }
    }
    if crate::value::truthy(&exp["backend_kept"]) {
        if let Some(m) = m {
            if m["id"]
                != state
                    .member
                    .as_ref()
                    .map_or(Value::Null, |s| s["id"].clone())
            {
                bad.push("the page reload changed the agent".into());
            }
        }
    }
    // a terminal cell is an exec agent placed under the canvas
    if crate::value::truthy(&exp["view_bound"]) {
        if let Some(m) = m {
            let bid = m["id"].as_str().unwrap_or("").to_string();
            wait_disk(cwd, || group_ids(cwd).contains(&bid), 15.0).await;
            if !group_ids(cwd).contains(&bid) {
                bad.push(format!(
                    "cell {bid:?} is not a child of canvas_root: {:?}",
                    group_ids(cwd)
                ));
            }
            if m["handler_module"] != "exec_bridge.tools" {
                bad.push(format!(
                    "cell {bid:?} is a {}, not an exec agent",
                    m["handler_module"]
                ));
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
        if !wait_disk(cwd, || group_ids(cwd).len() as u64 == n, 15.0).await {
            bad.push(format!(
                "{} agents in the canvas's folder, want {n}: {:?}",
                group_ids(cwd).len(),
                group_ids(cwd)
            ));
        }
    }
    if let Some(want) = exp.get("backend_record").map(crate::value::truthy) {
        let bid = state
            .member
            .as_ref()
            .and_then(|s| s["id"].as_str())
            .unwrap_or("")
            .to_string();
        if bid.is_empty() {
            bad.push("no id on the member".into());
        } else if !wait_disk(cwd, || host_record(cwd, &bid).is_some() == want, 15.0).await {
            bad.push(format!(
                "host record of {bid}: {}",
                if want { "missing" } else { "still there" }
            ));
        }
    }
    if crate::value::truthy(&exp["moved"]) {
        if let Some(m) = m {
            let cell = m["id"].as_str().unwrap_or("").to_string();
            let before = state.rect.clone();
            let port = host.port;
            if !wait_async(
                || {
                    let (c, b) = (cell.clone(), before["x"].clone());
                    async move { rect_of(port, &c).await["x"] != b }
                },
                15.0,
            )
            .await
            {
                bad.push(format!(
                    "x did not move: {} → {}",
                    before["x"],
                    rect_of(port, &cell).await["x"]
                ));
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
                bad.push(format!(
                    "position after restart {now:?} != {:?}",
                    state.moved
                ));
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
        let has = |k: &str| {
            want.as_array().is_some_and(|a| a.iter().any(|x| x == k))
                || want.get(k).is_some()
                || want == k
        };
        let shown = format!(
            "{:?}",
            state
                .tree
                .iter()
                .map(|c| c["id"].clone())
                .collect::<Vec<_>>()
        );
        if has("canvas") && state.tree_canvas != CANVAS {
            bad.push(format!(
                "the canvas state names no {CANVAS} ({}): {shown}",
                state.tree_canvas
            ));
        }
        let mut others: Vec<String> = state
            .tree
            .iter()
            .filter(|c| {
                ![TREE_MODULE, CANVAS_MODULE].contains(&c["handler_module"].as_str().unwrap_or(""))
            })
            .filter(|c| !shipped(c))
            .filter_map(|c| c["id"].as_str().map(str::to_string))
            .collect();
        let mut seen = std::collections::HashSet::new();
        others.retain(|i| seen.insert(i.clone()));
        if let Some(parent) = want.get("member_parent") {
            if others.len() != 1 || &state.tree_canvas != parent {
                bad.push(format!(
                    "canvas cells {others:?} under {}, want one under {parent}",
                    state.tree_canvas
                ));
            }
        } else if !others.is_empty() {
            bad.push(format!("the canvas still has {others:?}"));
        }
    }
    if let Some(n) = exp.get("page_frames") {
        // the frame count lands at `n` the moment the page draws it; the guard bounds a miss
        let want = n.as_u64().unwrap_or(0) as usize;
        page.until_fn(5.0, || async {
            Ok(cell_frames(page, cwd).await?.len() == want)
        })
        .await?;
        // No event says "nothing more will be drawn": the count is read after the page has
        // drawn six more frames, so an extra frame drawn late (got = n + 1) is caught
        page.frames(6).await?;
        let got = cell_frames(page, cwd).await?.len();
        if got != want {
            bad.push(format!("{got} frames on the page, want {want}"));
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
    let side = |k: &str| {
        w[k].as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .ok_or_else(|| format!("the scenario's window names no {k}"))
    };
    Ok((side("width")?, side("height")?))
}

/// Run the scenario's runs; whether every one was green.
///
/// # Errors
/// The harness could not run (build, Chrome, host).
pub async fn run_all(sc: &Value, tmp: &Path) -> crate::Result<bool> {
    let cwd = tmp.join("work");
    std::fs::create_dir_all(&cwd)?;
    let binary = builds::build_bin(tmp).await?;
    let w = &sc["window"];
    let (ww, wh) = window(w)?;
    let exe = chrome_path()?;
    let user_data = tmp.join("chrome");
    let argv = launch_argv(&exe, false, ww, wh, &user_data, &[]);
    let mut br = Chrome::launch(argv, &tmp.join("chrome.log"), &user_data)?;
    let mut host = Host::new(&binary, &cwd);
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
        Ui::new(&page)
            .expect("the canvas", 30.0, || async {
                Ui::new(&page).canvas().present().await
            })
            .await?;
        // the scenario places, drags and closes cells on the free canvas
        Ui::new(&page).canvas().free().await?;
        // the blueprint's own cells of the main canvas are hidden, as the frame's own control
        // hides them, so the runs' clicks land on the bare canvas (`Rig::hide_shipped`)
        for id in super::rig::SHIPPED {
            let hide = json!({"type": "hide", "id": id});
            let hid = page_call(host.port, CANVAS, CANVAS, hide, 30.0).await?;
            if hid.get("error").is_some() {
                return Err(format!("{CANVAS} hide {id}: {hid}").into());
            }
            Ui::new(&page)
                .expect(&format!("{id} hidden"), 10.0, || async {
                    Ok(!Ui::new(&page).cell(id).present().await?)
                })
                .await?;
        }
        let mut state = State::default();
        for run in sc["runs"].as_array().into_iter().flatten() {
            let bad = step(run, &page, &mut host, &cwd, &url, &mut state).await?;
            println!(
                "  {} {}",
                if bad.is_empty() { "✓" } else { "✗" },
                run["name"].as_str().unwrap_or("")
            );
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
    println!(
        "{code}_{} · {}",
        sc["id"].as_str().unwrap_or(""),
        sc["title"].as_str().unwrap_or("")
    );
    builds::throwaway_home()?;
    let tmp = oslayer::mkdtemp("e2e-canvas-")?;
    let ok = run_all(&sc, &tmp).await;
    if std::env::var("E2E_KEEP").is_ok_and(|v| !v.is_empty()) {
        println!("  kept {}", tmp.display());
    } else {
        let _ = std::fs::remove_dir_all(&tmp);
    }
    let ok = ok?;
    Ok(Outcome::of(
        ok,
        if ok {
            "all runs green"
        } else {
            "failures above"
        },
    ))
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
            ("tree", "id: tree\nhandler_module: agents.tools\n"),
            (
                "canvas_garage",
                "id: canvas_garage\nhandler_module: canvas.tools\n",
            ),
            ("p2", "handler_module: kick\n"),
        ] {
            std::fs::create_dir_all(kids.join(dir)).unwrap();
            std::fs::write(kids.join(dir).join("agent.yaml"), rec).unwrap();
        }
        assert_eq!(records(&d).len(), 4);
        let ms = members(&d);
        assert_eq!(
            ms.iter().map(|m| m["_dir"].clone()).collect::<Vec<_>>(),
            vec![json!("p2"), json!("t1")]
        );
        assert_eq!(
            ms[0]["id"], "p2",
            "an id-less record takes its folder's name"
        );
        assert_eq!(tree_cells(&d), vec!["tree".to_string()]);
        assert_eq!(group_ids(&d), vec!["p2".to_string(), "t1".to_string()]);
        assert!(
            host_record(&d, "t1").is_some()
                && host_record(&d, "p2").is_some()
                && host_record(&d, "zz").is_none()
        );
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_terminals_record_is_its_newest_terminal_jobs_last_lines() {
        let status = json!({"jobs": [
            {"job_id": 4, "status": "exited", "pty": true},
            {"job_id": 9, "status": "running", "pty": true},
            {"job_id": 12, "status": "running", "pty": false}]});
        assert_eq!(terminal_job(&status), Some(9), "a pipe job is no terminal");
        assert_eq!(terminal_job(&json!({"jobs": []})), None);
        assert_eq!(terminal_job(&json!({"error": "no"})), None);
        let tail = json!({"job_id": 9, "status": "running", "printed": 2, "dropped": 0, "lines": [
            {"n": 1, "stream": "pty", "line": "$ echo set-$FC_MARK"},
            {"n": 2, "stream": "pty", "line": "set-7"}]});
        assert_eq!(
            said_of_job(&tail),
            r#"job 9 is running, 2 lines printed, the last "$ echo set-$FC_MARK\nset-7""#
        );
        let refused = said_of_job(&json!({"error": "no such job"}));
        assert!(refused.contains("no such job"), "{refused}");
    }

    #[test]
    fn a_page_call_frame_carries_the_verb_as_its_payload() {
        let f = page_call_frame("canvas_root", json!({"type": "state"}));
        assert_eq!(f["type"], "call");
        assert_eq!(f["target"], "canvas_root");
        assert_eq!(f["payload"], json!({"type": "state"}));
        assert!(f["id"].as_str().is_some_and(|i| !i.is_empty()));
    }
}
