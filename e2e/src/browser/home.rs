//! Run the home scenario (E24) — the home kernel, in-process in its test host, managing real
//! `fantastic canvas` processes. No model, no browser (`runners/home.py`).
//!
//! The host is `fantastic-home-host --fantastic <bin> --port P` (test-only: the desktop app is
//! the home's only real host). Every fantastic of the run — the ones the home starts, and the
//! one this runner starts itself — shares ONE home dir, so they all write the registry the
//! home reads. It is `HOME`, a level under the throwaway dir, that does not exist yet: the home
//! kernel creates it private itself (`ensure_private_dir`), so the strict check it then makes
//! judges a dir the kernel made, never one the harness did.
//!
//! Every step is checked through the home's own page socket (`user.forward` to `home` over
//! `/user/ws`), on the state stream (`/home/ws`), and on disk.

use super::builds;
use super::canvas::{host_call, tail_of};
use super::home_live::{canonical, lock_pid, registry_files_of, start_host, state_of, stop_fantastic, stop_host, yaml_of, StateLog};
use crate::oslayer::read_lossy;
use crate::host::free_port;
use crate::oslayer;
use crate::verdict::Outcome;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// What the canvas prints when it serves.
pub const CANVAS_ANNOUNCE: &str = "fantastic: the canvas: ";

/// An assertion of the scenario (`AssertionError`): it fails the run, the others stop the harness.
#[derive(Debug)]
pub struct Assertion(pub String);

impl std::fmt::Display for Assertion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Assertion {}

/// `GET url`'s status, 0 when it cannot be reached (loopback only).
pub async fn http_status(url: &str) -> u16 {
    super::rig::http_get(url, 5.0).await.0
}

/// A fantastic this runner starts itself (`fantastic canvas`, in its console).
pub struct Outside {
    binary: PathBuf,
    folder: PathBuf,
    /// Its port, named on the first run.
    pub port: u16,
    /// Its log.
    pub log: PathBuf,
    /// The process.
    pub proc: Option<Child>,
}

impl Outside {
    /// Not started yet.
    #[must_use]
    pub fn new(binary: &Path, folder: &Path, port: u16, log: &Path) -> Self {
        Self { binary: binary.to_path_buf(), folder: folder.to_path_buf(), port, log: log.to_path_buf(), proc: None }
    }

    /// Start it and wait for its canvas announcement.
    ///
    /// # Errors
    /// It exited, or never announced in 60 s.
    pub async fn start(&mut self) -> crate::Result<()> {
        let first = !self.folder.join(".fantastic").exists();
        {
            use std::io::Write;
            std::fs::OpenOptions::new().create(true).append(true).open(&self.log)?.write_all(b"\n=== start\n")?;
        }
        let out = std::fs::OpenOptions::new().create(true).append(true).open(&self.log)?;
        let err = out.try_clone()?;
        let mut cmd = Command::new(&self.binary);
        cmd.arg("canvas");
        if first {
            cmd.args(["--port", &self.port.to_string()]);
        }
        cmd.current_dir(&self.folder).stdin(Stdio::null()).stdout(out).stderr(err);
        oslayer::group_std(&mut cmd);
        let mut child = oslayer::GroupGuard::new(cmd.spawn()?);
        let deadline = Instant::now() + Duration::from_secs(60);
        while Instant::now() < deadline {
            if let Some(st) = child.child().try_wait()? {
                return Err(format!("fantastic canvas in {} exited {}:\n{}", self.folder.display(), st.code().unwrap_or(-1), tail_of(&read_lossy(&self.log), 2000)).into());
            }
            let text = read_lossy(&self.log);
            if text.rsplit("=== start").next().unwrap_or("").lines().any(|l| l.starts_with(CANVAS_ANNOUNCE)) {
                self.proc = Some(child.release());
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Err(format!("fantastic canvas in {} never announced its canvas:\n{}", self.folder.display(), tail_of(&read_lossy(&self.log), 2000)).into())
    }

    /// Wait for it to exit, at most `secs`; whether it did.
    pub async fn wait(&mut self, secs: u64) -> bool {
        let end = Instant::now() + Duration::from_secs(secs);
        let Some(p) = self.proc.as_mut() else { return true };
        while p.try_wait().ok().flatten().is_none() {
            if Instant::now() > end {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        true
    }

    /// Its exit code when it has exited (`proc.poll()`).
    pub fn exited(&mut self) -> Option<i32> {
        self.proc.as_mut()?.try_wait().ok().flatten().map(|s| s.code().unwrap_or(-1))
    }
}

/// The statuses a row went through on the stream, repeats collapsed.
#[must_use]
pub fn statuses(states: &[Value], row_path: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for s in states {
        for r in s["rows"].as_array().into_iter().flatten() {
            let st = r["status"].as_str().unwrap_or("").to_string();
            if r["path"] == row_path && out.last() != Some(&st) {
                out.push(st);
            }
        }
    }
    out
}

/// The raw state stream of the E24 runner: every `state` payload on `home`, whole.
struct Stream {
    log: StateLog,
    raw: std::sync::Arc<std::sync::Mutex<Vec<Value>>>,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    task: tokio::task::JoinHandle<()>,
}

impl Stream {
    async fn open(port: u16) -> crate::Result<Self> {
        // the runner reads each row's `path` and `status`, which `StateLog` does not keep: a
        // second reader of the same socket keeps the payloads whole
        let raw: std::sync::Arc<std::sync::Mutex<Vec<Value>>> = std::sync::Arc::default();
        let log = StateLog::open(port).await?;
        let (mut ws, _) = tokio::time::timeout(Duration::from_secs(30), tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/home/ws")))
            .await
            .map_err(|_| "the home's state socket did not upgrade in 30 s")??;
        let r2 = raw.clone();
        let (stop, mut stopped) = tokio::sync::oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            use futures_util::StreamExt;
            loop {
                tokio::select! {
                    _ = &mut stopped => {
                        let _ = ws.close(None).await;
                        break;
                    }
                    m = ws.next() => {
                        let Some(Ok(tokio_tungstenite::tungstenite::Message::Text(t))) = m else { break };
                        if let Ok(f) = serde_json::from_str::<Value>(&t) {
                            if f["type"] == "event" && f["payload"]["type"] == "state" {
                                r2.lock().expect("raw states").push(f["payload"].clone());
                            }
                        }
                    }
                }
            }
        });
        Ok(Self { log, raw, stop: Some(stop), task })
    }

    fn statuses(&self, row_path: &str) -> Vec<String> {
        statuses(&self.raw.lock().expect("raw states"), row_path)
    }

    /// Close BOTH sockets (the state log's and the raw reader's).
    async fn close(mut self) {
        self.log.close().await;
        if let Some(s) = self.stop.take() {
            let _ = s.send(());
        }
        let _ = tokio::time::timeout(Duration::from_secs(5), &mut self.task).await;
        self.task.abort();
    }
}

/// The scenario's world: two folders, the home host, the outside fantastic.
pub struct Run {
    root: PathBuf,
    home: PathBuf,
    w: PathBuf,
    bin: PathBuf,
    host_bin: PathBuf,
    port: u16,
    host_log: PathBuf,
    host: Option<Child>,
    host_url: String,
    a: PathBuf,
    b: PathBuf,
    outside: Outside,
    stream: Option<Stream>,
    a_id: Value,
    b_id: Value,
}

fn row_of<'a>(state: &'a Value, path: &str) -> Option<&'a Value> {
    state["rows"].as_array()?.iter().find(|r| r["path"] == path)
}

fn running_with_guid(path: String) -> impl Fn(&Value) -> bool {
    move |s| row_of(s, &path).is_some_and(|r| r["status"] == "running" && crate::value::truthy(&r["guid"]))
}

fn status_is(path: String, want: &'static str) -> impl Fn(&Value) -> bool {
    move |s| row_of(s, &path).is_some_and(|r| r["status"] == want)
}

impl Run {
    /// Build the binaries and lay the folders out; `root` is the throwaway home's parent and
    /// `home` the (not yet existing) shared home dir.
    ///
    /// # Errors
    /// A build or a dir failed.
    pub async fn new(tmp: &Path, root: &Path, home: &Path) -> crate::Result<Self> {
        let bin = builds::build_bin(tmp).await?;
        let host_bin = builds::build_home_host(tmp).await?;
        let (a, b) = (tmp.join("A"), tmp.join("B"));
        std::fs::create_dir(&a)?;
        std::fs::create_dir(&b)?;
        Ok(Self {
            root: root.to_path_buf(),
            home: home.to_path_buf(),
            w: home.join("app"),
            outside: Outside::new(&bin, &b, free_port()?, &tmp.join("B.log")),
            bin,
            host_bin,
            port: free_port()?,
            host_log: tmp.join("home-host.log"),
            host: None,
            host_url: String::new(),
            a,
            b,
            stream: None,
            a_id: Value::Null,
            b_id: Value::Null,
        })
    }

    async fn call(&self, payload: Value) -> crate::Result<Value> {
        host_call(self.port, "home", payload).await
    }

    async fn until(&self, what: &str, ok: impl Fn(&Value) -> bool, timeout: f64) -> crate::Result<Value> {
        let deadline = Instant::now() + Duration::from_secs_f64(timeout);
        let mut state = json!({});
        while Instant::now() < deadline {
            state = self.call(json!({"type": "list"})).await?;
            if state["type"] == "state" && ok(&state) {
                return Ok(state);
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        Err(Box::new(Assertion(format!("{what}: not within {timeout:.0} s — last state {}", state.to_string().chars().take(1500).collect::<String>()))))
    }

    fn registry_files(&self) -> Vec<PathBuf> {
        registry_files_of(&self.home)
    }

    fn entry_of(&self, path: &str) -> Option<Value> {
        for f in self.registry_files() {
            let mut doc = yaml_of(&f).unwrap_or_else(|_| json!({}));
            if doc["path"] == path {
                doc["_file"] = json!(f.to_string_lossy());
                return Some(doc);
            }
        }
        None
    }

    async fn start_host(&mut self) -> crate::Result<()> {
        let env = vec![("FANTASTIC_HOME".to_string(), self.home.to_string_lossy().into_owned())];
        let (child, url) = start_host(&self.host_bin, &self.bin, self.port, &self.host_log, &env, &[self.root.clone(), self.home.clone(), self.w.clone()]).await?;
        self.host = Some(child);
        self.host_url = url;
        Ok(())
    }

    async fn stop_host(&mut self) -> crate::Result<i32> {
        let Some(mut h) = self.host.take() else { return Err("no host to stop".into()) };
        stop_host(&mut h).await
    }

    async fn open_stream(&mut self) -> crate::Result<()> {
        self.stream = Some(Stream::open(self.port).await?);
        Ok(())
    }

    fn host_pid(&self) -> u32 {
        self.host.as_ref().map_or(0, Child::id)
    }

    // ── the runs ──
    async fn boot(&mut self, bad: &mut Vec<String>) -> crate::Result<()> {
        self.start_host().await?;
        self.open_stream().await?;
        let code = http_status(&self.host_url).await;
        if code != 200 {
            bad.push(format!("GET {} answered {code}", self.host_url));
        }
        let state = self.until("listed", |s| crate::value::truthy(&s["listed"]), 15.0).await?;
        if state["rows"] != json!([]) {
            bad.push(format!("rows: {}", state["rows"]));
        }
        let run = yaml_of(&self.w.join("home.yaml")).unwrap_or_else(|_| json!({}));
        let want = json!({"pid": self.host_pid(), "port": self.port, "url": self.host_url});
        if run != want {
            bad.push(format!("home.yaml {run} != {want}"));
        }
        if !self.w.join("home.db").is_file() {
            bad.push("no app/home.db".into());
        }
        if self.w.join(".fantastic").exists() {
            bad.push("a .fantastic is nested in app/".into());
        }
        Ok(())
    }

    async fn second_host_refused(&mut self, bad: &mut Vec<String>) -> crate::Result<()> {
        let r = tokio::time::timeout(
            Duration::from_secs(60),
            tokio::process::Command::new(&self.host_bin).arg("--fantastic").arg(&self.bin).env("FANTASTIC_HOME", &self.home).stdin(Stdio::null()).kill_on_drop(true).output(),
        )
        .await
        .map_err(|_| "the second host did not return in 60 s")??;
        let err = String::from_utf8_lossy(&r.stderr).into_owned();
        if r.status.code() != Some(2) {
            bad.push(format!("a second host exited {}, not 2: {}", r.status.code().map_or("None".into(), |c| c.to_string()), tail_of(&err, 500)));
        }
        if !err.contains(&format!("already running (pid {})", self.host_pid())) {
            bad.push(format!("a second host did not name the first's pid: {}", tail_of(&err, 500)));
        }
        Ok(())
    }

    async fn open_adds(&mut self, bad: &mut Vec<String>) -> crate::Result<()> {
        let a = state_of(&self.a);
        let reply = self.call(json!({"type": "open", "paths": [self.a.to_string_lossy()]})).await?;
        if reply["type"] != "state" {
            bad.push(format!("open refused: {reply}"));
            return Ok(());
        }
        let state = self.until("A running", running_with_guid(a.clone()), 30.0).await?;
        let row = row_of(&state, &a).cloned().unwrap_or(Value::Null);
        self.a_id = row["id"].clone();
        let holder = lock_pid(&self.a);
        if row["pid"] != json!(holder) {
            bad.push(format!("row pid {} != A's lock holder {}", row["pid"], holder.map_or("None".into(), |h| h.to_string())));
        }
        if !crate::value::truthy(&row["canvas"]) {
            bad.push(format!("no canvas on {row}"));
        }
        match self.entry_of(&a) {
            None => bad.push("no registry entry names A".into()),
            Some(entry) => {
                if entry["pid"] != json!(holder) || entry["canvas"] != row["canvas"]["url"] {
                    bad.push(format!("the registry entry {entry} does not name pid {} and canvas {}", holder.map_or("None".into(), |h| h.to_string()), row["canvas"]));
                }
                let folder = Path::new(entry["_file"].as_str().unwrap_or("")).parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                if row["guid"] != folder.as_str() {
                    bad.push(format!("the registry folder {folder} is not the guid {}", row["guid"]));
                }
            }
        }
        match row["log"].as_str().filter(|s| !s.is_empty()) {
            Some(log) if Path::new(log).is_file() => {
                if Path::new(log).parent() != Some(self.home.join("logs").as_path()) {
                    bad.push(format!("the launch log is not in <home>/logs: {log}"));
                }
            }
            _ => bad.push(format!("no launch log: {}", row["log"])),
        }
        if state["pages"] != json!([self.a_id]) || state["selection"] != self.a_id {
            bad.push(format!("pages {} selection {}", state["pages"], state["selection"]));
        }
        Ok(())
    }

    async fn stop(&mut self, bad: &mut Vec<String>) -> crate::Result<()> {
        let a = state_of(&self.a);
        let reply = self.call(json!({"type": "stop", "id": self.a_id})).await?;
        if reply["type"] != "state" {
            bad.push(format!("stop refused: {reply}"));
            return Ok(());
        }
        self.until("A stopped", status_is(a.clone(), "stopped"), 20.0).await?;
        let seen = self.stream.as_ref().map(|s| s.statuses(&a)).unwrap_or_default();
        let at = seen.iter().position(|s| s == "stopping");
        if at.is_none() || seen.last().map(String::as_str) != Some("stopped") || at.is_some_and(|i| i as i64 > seen.len() as i64 - 2) {
            bad.push(format!("A's statuses on the stream: {seen:?} (stopping, then stopped)"));
        }
        let entry = self.entry_of(&a).unwrap_or_else(|| json!({}));
        if !entry["pid"].is_null() || !entry["canvas"].is_null() {
            bad.push(format!("after a clean stop the entry names pid {} canvas {}", entry["pid"], entry["canvas"]));
        }
        if lock_pid(&self.a).is_some() || self.a.join(".fantastic/lock.yaml").exists() {
            bad.push("A's lock is still held".into());
        }
        if self.a.join(".fantastic/cli/canvas.yaml").exists() {
            bad.push("A's run file is still there".into());
        }
        Ok(())
    }

    async fn start(&mut self, bad: &mut Vec<String>) -> crate::Result<()> {
        let a = state_of(&self.a);
        let reply = self.call(json!({"type": "start", "id": self.a_id})).await?;
        if reply["type"] != "state" {
            bad.push(format!("start refused: {reply}"));
            return Ok(());
        }
        self.until("A running again", status_is(a, "running"), 30.0).await?;
        Ok(())
    }

    async fn outside_run(&mut self, bad: &mut Vec<String>) -> crate::Result<()> {
        let b = state_of(&self.b);
        self.outside.start().await?;
        let r = host_call(self.outside.port, "user_store", json!({"type": "register_home_folder", "value": true})).await?;
        if r.get("error").is_some_and(crate::value::truthy) {
            bad.push(format!("B's switch: {r}"));
            return Ok(());
        }
        let state = self.until("B running", status_is(b.clone(), "running"), 30.0).await?;
        self.b_id = row_of(&state, &b).map_or(Value::Null, |r| r["id"].clone());
        let reply = self.call(json!({"type": "stop", "id": self.b_id})).await?;
        if reply["type"] != "state" {
            bad.push(format!("stop B refused: {reply}"));
            return Ok(());
        }
        self.until("B stopped", status_is(b.clone(), "stopped"), 20.0).await?;
        if !self.outside.wait(20).await {
            bad.push("B's process did not exit".into());
        }
        let entry = self.entry_of(&b).unwrap_or_else(|| json!({}));
        if !crate::value::truthy(&entry) || !entry["pid"].is_null() || !entry["canvas"].is_null() {
            bad.push(format!("B's entry after its stop: {entry}"));
        }
        Ok(())
    }

    async fn remove(&mut self, bad: &mut Vec<String>) -> crate::Result<()> {
        let b = state_of(&self.b);
        self.outside.start().await?;
        self.until("B running again", status_is(b.clone(), "running"), 30.0).await?;
        let folder = self.entry_of(&b).map(|e| PathBuf::from(e["_file"].as_str().unwrap_or("")));
        let reply = self.call(json!({"type": "remove", "id": self.b_id})).await?;
        if reply["type"] != "state" {
            bad.push(format!("remove refused: {reply}"));
            return Ok(());
        }
        self.until("B gone from the list", |s| row_of(s, &b).is_none(), 20.0).await?;
        if let Some(f) = &folder {
            if f.parent().is_some_and(Path::exists) {
                bad.push(format!("B's registry folder {} is still there", f.parent().unwrap_or(f).display()));
            }
        }
        if let Some(code) = self.outside.exited() {
            bad.push(format!("B stopped running ({code}) when it was removed"));
        }
        if let Some(p) = &self.outside.proc {
            stop_fantastic(&self.bin, p.id());
        }
        if !self.outside.wait(20).await {
            bad.push("B did not stop when asked".into());
        }
        Ok(())
    }

    async fn own_folder(&mut self, bad: &mut Vec<String>) -> crate::Result<()> {
        // the home's own folder is <home> itself, the parent of app/
        let r = self.call(json!({"type": "open", "paths": [self.home.to_string_lossy()]})).await?;
        if r["reason"] != "bad_arg" {
            bad.push(format!("opening the home's own folder: {r}"));
        }
        let own = canonical(&self.home);
        let named: Vec<PathBuf> = self.registry_files().into_iter().filter(|f| yaml_of(f).is_ok_and(|d| d["path"] == own.as_str())).collect();
        if !named.is_empty() {
            bad.push(format!("the registry names the home's own folder: {named:?}"));
        }
        Ok(())
    }

    async fn restart_keeps_pages(&mut self, bad: &mut Vec<String>) -> crate::Result<()> {
        let a = state_of(&self.a);
        let state = self.call(json!({"type": "select", "id": self.a_id})).await?;
        if state["selection"] != self.a_id {
            bad.push(format!("select: {state}"));
        }
        if let Some(s) = self.stream.take() {
            s.close().await;
        }
        let code = self.stop_host().await?;
        if code != 0 {
            bad.push(format!("the host exited {code}"));
        }
        if self.w.join("home.yaml").exists() {
            bad.push("the run file is still there".into());
        }
        if self.w.join("lock.yaml").exists() {
            bad.push("the home's lock is still held".into());
        }
        if lock_pid(&self.a).is_none() {
            bad.push("A stopped with the host".into());
        }
        self.start_host().await?;
        self.open_stream().await?;
        let state = self.until("listed again", |s| crate::value::truthy(&s["listed"]) && row_of(s, &a).is_some_and(|r| r["status"] == "running"), 30.0).await?;
        if state["pages"] != json!([self.a_id]) || state["selection"] != self.a_id {
            bad.push(format!("after a restart: pages {} selection {}", state["pages"], state["selection"]));
        }
        Ok(())
    }

    async fn host_leaves_them_running(&mut self, bad: &mut Vec<String>) -> crate::Result<()> {
        let a = state_of(&self.a);
        let state = self.call(json!({"type": "list"})).await?;
        let url = row_of(&state, &a).and_then(|r| r["canvas"]["url"].as_str().map(str::to_string));
        if let Some(s) = self.stream.take() {
            s.close().await;
        }
        let code = self.stop_host().await?;
        if code != 0 {
            bad.push(format!("the host exited {code}"));
        }
        if lock_pid(&self.a).is_none() {
            bad.push("A's lock is free after the host stopped".into());
        }
        match url {
            Some(u) if http_status(&u).await == 200 => {}
            other => bad.push(format!("A's canvas {} does not answer", other.unwrap_or_else(|| "None".into()))),
        }
        Ok(())
    }

    async fn teardown(&mut self) {
        if let Some(mut h) = self.host.take() {
            let _ = stop_host(&mut h).await;
        }
        if self.outside.proc.is_some() && self.outside.exited().is_none() {
            if let Some(p) = &self.outside.proc {
                stop_fantastic(&self.bin, p.id());
            }
        }
        let pids: Vec<u32> = [lock_pid(&self.a), lock_pid(&self.b)].into_iter().flatten().collect();
        for pid in &pids {
            stop_fantastic(&self.bin, *pid);
        }
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline && pids.iter().any(|p| oslayer::pid_alive(*p)) {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        for pid in &pids {
            if oslayer::pid_alive(*pid) {
                oslayer::kill_group(*pid);
            }
        }
    }

    async fn dispatch(&mut self, name: &str, bad: &mut Vec<String>) -> crate::Result<()> {
        match name {
            "boot" => self.boot(bad).await,
            "second-host-refused" => self.second_host_refused(bad).await,
            "open-adds" => self.open_adds(bad).await,
            "stop" => self.stop(bad).await,
            "start" => self.start(bad).await,
            "outside" => self.outside_run(bad).await,
            "remove" => self.remove(bad).await,
            "own-folder" => self.own_folder(bad).await,
            "restart-keeps-pages" => self.restart_keeps_pages(bad).await,
            "host-leaves-them-running" => self.host_leaves_them_running(bad).await,
            other => Err(format!("the scenario names a run this runner does not know: {other}").into()),
        }
    }
}

/// The runs this runner knows.
pub const RUNS: [&str; 10] = ["boot", "second-host-refused", "open-adds", "stop", "start", "outside", "remove", "own-folder", "restart-keeps-pages", "host-leaves-them-running"];

/// Play the scenario's runs in order (each builds on the one before it); whether all were green.
///
/// # Errors
/// The harness could not run (not an assertion of the scenario).
pub async fn run_all(sc: &Value, tmp: &Path, root: &Path, home: &Path) -> crate::Result<bool> {
    let mut r = Run::new(tmp, root, home).await?;
    let mut failures = 0;
    let out: crate::Result<()> = async {
        for spec in sc["runs"].as_array().into_iter().flatten() {
            let name = spec["name"].as_str().unwrap_or("");
            let mut bad: Vec<String> = Vec::new();
            match r.dispatch(name, &mut bad).await {
                Ok(()) => {}
                Err(e) if e.downcast_ref::<Assertion>().is_some() => bad.push(e.to_string()),
                Err(e) => return Err(e),
            }
            println!("  {} {name}", if bad.is_empty() { "✓" } else { "✗" });
            for b in &bad {
                println!("      {b}");
            }
            if !bad.is_empty() {
                failures += 1;
                break; // each run builds on the one before it
            }
        }
        Ok(())
    }
    .await;
    r.teardown().await;
    if failures > 0 {
        for log in [&r.host_log, &r.outside.log] {
            if log.exists() {
                println!("  ── {} (tail)\n{}", log.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), tail_of(&read_lossy(log), 3000));
            }
        }
    }
    out?;
    Ok(failures == 0)
}

/// The scenario file's playing: its title, the runs, then the verdict.
///
/// # Errors
/// The scenario file is unreadable, names an unknown run, or the harness could not run.
pub async fn run_scenario(sc_path: &Path, code: &str) -> crate::Result<Outcome> {
    let sc: Value = serde_yaml::from_str(&std::fs::read_to_string(sc_path)?)?;
    println!("{code}_{} · {}", sc["id"].as_str().unwrap_or(""), sc["title"].as_str().unwrap_or(""));
    let unknown: Vec<&str> = sc["runs"].as_array().into_iter().flatten().filter_map(|s| s["name"].as_str()).filter(|n| !RUNS.contains(n)).collect();
    if !unknown.is_empty() {
        return Err(format!("the scenario names runs this runner does not know: {unknown:?}").into());
    }
    // the throwaway dir; HOME is a level under it that does not exist yet (the kernel creates it)
    let root = builds::throwaway_home()?;
    let home = root.join("home");
    std::env::set_var("FANTASTIC_HOME", &home);
    let tmp = oslayer::mkdtemp("e2e-home-")?;
    let ok = run_all(&sc, &tmp, &root, &home).await;
    if std::env::var("E2E_KEEP").is_ok_and(|v| !v.is_empty()) {
        println!("  kept {} and {}", tmp.display(), root.display());
    } else {
        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::remove_dir_all(&root);
    }
    let ok = ok?;
    Ok(Outcome::of(ok, if ok { "all runs green" } else { "failures above" }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rows_statuses_collapse_repeats_in_order() {
        let st = |s: &str| json!({"rows": [{"path": "/a", "status": s}, {"path": "/b", "status": "x"}]});
        let states = [st("running"), st("running"), st("stopping"), st("stopping"), st("stopped")];
        assert_eq!(statuses(&states, "/a"), vec!["running", "stopping", "stopped"]);
        assert_eq!(statuses(&states, "/b"), vec!["x"]);
        assert!(statuses(&states, "/none").is_empty());
    }

    #[test]
    fn rows_are_found_by_path_and_the_waits_read_them() {
        let s = json!({"rows": [{"path": "/a", "status": "running", "guid": "g"}, {"path": "/b", "status": "running", "guid": ""}]});
        assert!(running_with_guid("/a".into())(&s));
        assert!(!running_with_guid("/b".into())(&s));
        assert!(status_is("/b".into(), "running")(&s));
        assert!(row_of(&s, "/c").is_none());
    }

    #[test]
    fn the_scenarios_runs_are_all_known() {
        let sc: Value = serde_yaml::from_str(&std::fs::read_to_string(crate::repo_root().join("e2e/tests/scenario/E24_home/scenario.yaml")).unwrap()).unwrap();
        let names: Vec<&str> = sc["runs"].as_array().unwrap().iter().map(|r| r["name"].as_str().unwrap()).collect();
        assert!(names.iter().all(|n| RUNS.contains(n)), "{names:?}");
        assert_eq!(names.len(), RUNS.len());
    }

    #[tokio::test]
    async fn an_outside_that_exits_before_announcing_is_an_error_with_its_log() {
        let d = oslayer::mkdtemp("e2e-unit-outside-").unwrap();
        let sh = d.join("fake.sh");
        std::fs::write(&sh, "#!/bin/sh\necho boom\nexit 3\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&sh, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let mut o = Outside::new(&sh, &d, 1, &d.join("o.log"));
        let e = o.start().await.unwrap_err().to_string();
        assert!(e.contains("exited 3") && e.contains("boom"), "{e}");
        let _ = std::fs::remove_dir_all(d);
    }
}
