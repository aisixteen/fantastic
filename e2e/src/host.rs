//! A SPAWNED KERNEL, driven over its REST face — the harness's one transport.
//!
//! ONE FACE. Every call is from the surface agent `rest` — an AGENT, gated like any
//! other; it is the test's operator BY ITS SEEDED LINES: it reaches its own tree by
//! position and holds a written `create` line on itself, so everything a probe
//! creates under it is its to create, update, delete and hand lines out on.
//!
//! EVERYTHING IS ASYNC (#795). [`HostKernel::post`] answers the ACK; the result is
//! the leg's `settle`, read off its watch stream ([`HostKernel::send`] does both).
//!
//! STOPPED WHOLE. The kernel leads its own process group; [`HostKernel::close`] and
//! `Drop` stop the group, and a probe process asked to stop (SIGTERM from the
//! launcher's no-progress stop) stops every kernel it booted first ([`stop_all`]).

use crate::oslayer;
use crate::stores::{self, CREDS, MEMORY};
use crate::value::json_ascii;
use crate::ws::{Reply, SettleFollower};
use crate::{lines, Result};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::Mutex;
use std::time::Duration;
use tokio::sync::OnceCell;

/// The header carrying a caller-chosen execution id.
pub const EXEC_ID_HEADER: &str = "X-Fantastic-Execution-Id";
const PAYLOAD_HEADER: &str = "X-Fantastic-Payload";
const BYTES_FIELD_HEADER: &str = "X-Fantastic-Bytes-Field";
/// The record store's id (`seed`).
pub const RECORDS: &str = "records";
/// A call's default hang guard.
pub const SEND_TIMEOUT: Duration = Duration::from_secs(300);

/// How to run the kernel under test.
#[derive(Debug, Clone)]
pub struct KernelSpec {
    /// The command (the packaged binary first).
    pub cmd: Vec<PathBuf>,
    /// The root's id: the persistence loader, `kernel_state`.
    pub root_id: String,
    /// Extra env for the kernel.
    pub env: Vec<(String, String)>,
}

/// The host runtimes this driver spawns.
pub const RUNTIMES: [&str; 1] = ["rust"];

/// The runtime under test — NAMED (`RUNTIME`), never guessed.
///
/// # Errors
/// An unnamed or unknown runtime.
pub fn runtime(name: &str) -> Result<String> {
    if RUNTIMES.contains(&name) {
        Ok(name.to_string())
    } else {
        Err(format!(
            "RUNTIME must be named: {}{}",
            RUNTIMES.join(" | "),
            if name.is_empty() {
                String::new()
            } else {
                format!(" (got {name:?})")
            }
        )
        .into())
    }
}

/// The kernel this binary's harness names (base's PACKAGED ARTIFACT, or a product's
/// binary the launcher built) and the spec that runs it.
///
/// # Errors
/// An unknown runtime, or a failed staging.
pub fn ensure_runtime(repo: &Path, name: &str) -> Result<KernelSpec> {
    let name = runtime(name)?;
    // a probe process: this binary's own harness names its kernel
    let bin = crate::artifacts::kernel_bin(&crate::harness().kernel, repo, &name)?;
    if !bin.exists() {
        return Err(format!("{name}: no staged artifact at {}", bin.display()).into());
    }
    Ok(KernelSpec {
        cmd: vec![bin],
        root_id: lines::ROOT.to_string(),
        env: Vec::new(),
    })
}

/// True when the run left runtime `name` out (`--exclude-runtime`).
#[must_use]
pub fn excluded(name: &str) -> bool {
    std::env::var("E2E_EXCLUDE_RUNTIME")
        .unwrap_or_default()
        .split(',')
        .any(|r| r == name)
}

/// The ports [`free_port`] gives: below every range a system hands out by itself (Linux from
/// 32768, macOS and Windows from 49152). A port of that range is free when it is picked, and
/// another test's kernel, or any connection, may hold it a moment later (#1443).
const PICKED: std::ops::Range<u16> = 20_000..32_768;

/// A free loopback port: a random one of [`PICKED`] that a listener binds now.
///
/// # Errors
/// When none of 200 picks can be bound.
pub fn free_port() -> Result<u16> {
    use std::hash::{BuildHasher, Hasher};
    let width = u64::from(PICKED.end - PICKED.start);
    for _ in 0..200 {
        // a new `RandomState` is a new random key
        let random = std::hash::RandomState::new().build_hasher().finish() % width;
        let port = PICKED.start + u16::try_from(random)?;
        if std::net::TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return Ok(port);
        }
    }
    Err(format!("no free port in {PICKED:?}").into())
}

/// The port a web host's record holds once its listener bound (`port` in the record at `file`;
/// `0` or none is not bound yet).
#[must_use]
pub fn recorded_port(file: &Path) -> Option<u16> {
    std::fs::read_to_string(file)
        .ok()
        .and_then(|t| serde_yaml::from_str::<Value>(&t).ok())
        .and_then(|r| r["port"].as_u64())
        .and_then(|p| u16::try_from(p).ok())
        .filter(|p| *p != 0)
}

/// The port a process bound on `0` (the OS picked it), once it says it: `read` answers it (a web
/// host writes it to its record, [`recorded_port`]) and each file event under `watch` wakes the
/// read. `exited` resolves when the process ends, with how it ended: a process that dies first
/// reports at once, with the tail of its `log`. 120 s is the failure guard.
///
/// # Errors
/// The process exited first, or said no port in 120 s.
pub async fn bound_port<S: std::fmt::Display>(
    watch: &Path,
    mut read: impl FnMut() -> Option<u16>,
    exited: impl std::future::Future<Output = S>,
    log: &Path,
) -> Result<u16> {
    let mut got = None;
    tokio::select! {
        _ = crate::fswatch::until(watch, || { got = read(); got.is_some() }, 120.0) => {}
        how = exited => {
            return Err(format!("exited ({how}) before it bound a port; its log:\n{}", crate::webdriver::tail(log, 40)).into());
        }
    }
    got.ok_or_else(|| {
        format!(
            "no bound port in 120 s; its log:\n{}",
            crate::webdriver::tail(log, 40)
        )
        .into()
    })
}

/// Resolves when `child` has exited, with its status: the exit is the event (each SIGCHLD
/// wakes the check, armed before it, so an exit between the check and the wait is not lost).
async fn exit_of(child: &mut Child) -> String {
    let mut exits = oslayer::ChildExits::arm();
    loop {
        match child.try_wait() {
            Ok(Some(st)) => return st.to_string(),
            Err(e) => return e.to_string(),
            Ok(None) => exits.next(SEND_TIMEOUT).await,
        }
    }
}

/// Is a POST's body an ACK (`{pid, status: "accepted"}`) — a call launched whose
/// result is its settle?
#[must_use]
pub fn is_ack(r: &Value) -> bool {
    r.is_object() && r["status"] == "accepted" && r.get("error").is_none()
}

/// The kernels this process booted and has not closed: `(pid, kernel log)`.
static LIVE: Mutex<Vec<(u32, PathBuf)>> = Mutex::new(Vec::new());

/// Stop every kernel this process booted (SIGTERM to each group, then a kill past
/// 10 s) and print their output. The probe process runs it when asked to stop.
pub async fn stop_all() {
    let live: Vec<(u32, PathBuf)> = std::mem::take(&mut *LIVE.lock().expect("live kernels"));
    for (pid, _) in &live {
        oslayer::stop_group(*pid);
    }
    let end = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut left: Vec<u32> = live.iter().map(|(p, _)| *p).collect();
    // each exit is a SIGCHLD: the wait moves on it; 10 s is the guard before the kill
    let mut exits = oslayer::ChildExits::arm();
    loop {
        left.retain(|p| !oslayer::reaped(*p));
        let now = tokio::time::Instant::now();
        if left.is_empty() || now >= end {
            break;
        }
        exits.next(end - now).await;
    }
    for (pid, log) in &live {
        oslayer::kill_group(*pid);
        print_log(log);
    }
}

fn print_log(path: &Path) {
    let raw = std::fs::read(path).unwrap_or_default();
    println!("\n  ── kernel stdout+stderr · {} bytes ──", raw.len());
    if !raw.is_empty() {
        let tail = String::from_utf8_lossy(&raw[raw.len().saturating_sub(4000)..]).to_string();
        println!(
            "{}",
            if raw.len() <= 4000 {
                tail
            } else {
                format!("…\n{tail}")
            }
        );
    }
}

/// A record as the kernel writes it (`agent.yaml`): block style, key order kept.
fn dump_yaml(rec: &Value) -> Result<String> {
    Ok(serde_yaml::to_string(rec)?)
}

/// A spawned kernel, reachable over REST.
pub struct HostKernel {
    /// The command it runs.
    pub cmd: Vec<PathBuf>,
    /// The root's id.
    pub root_id: String,
    env: Vec<(String, String)>,
    /// The tree under test (the kernel's cwd).
    pub workdir: PathBuf,
    /// Ids OUTSIDE `rest`'s tree that the legs call (lines seeded on the legs, for
    /// the ids the tree holds a record of when it is seeded).
    pub reach: Vec<String>,
    /// `ws` and `web` also hold `watch` on the root.
    pub watch_root: bool,
    /// The REST port.
    pub port: u16,
    fixed_port: Option<u16>,
    child: Option<Child>,
    /// The kernel's own stdout+stderr, on disk and OUTSIDE the tree under test: a
    /// pipe nobody reads blocks the kernel at 64 KB, and a file under `workdir`
    /// would be scanned as the kernel's output.
    pub klog_path: PathBuf,
    dumped: bool,
    settles: OnceCell<SettleFollower>,
}

/// What [`HostKernel::boot_with`] takes beyond the spec and the tree.
#[derive(Debug, Clone, Default)]
pub struct Faces {
    /// Ids outside `rest`'s tree the legs call.
    pub reach: Vec<String>,
    /// `ws`/`web` hold `watch` on the root.
    pub watch_root: bool,
    /// Serve on THIS port (a kernel coming back where it was), not a free one.
    pub port: Option<u16>,
}

/// One call's options beyond target and payload.
#[derive(Debug, Clone, Default)]
pub struct Call<'a> {
    /// The hang guard (default [`SEND_TIMEOUT`]).
    pub timeout: Option<Duration>,
    /// Names the execution (ensure semantics from the wire).
    pub execution_id: Option<&'a str>,
    /// More request headers.
    pub headers: Vec<(&'a str, String)>,
    /// The binary leg: `(field, bytes)` — the bytes ARE the body.
    pub blob: Option<(&'a str, &'a [u8])>,
}

impl HostKernel {
    /// A kernel handle with nothing running yet.
    fn unbooted(spec: &KernelSpec, workdir: &Path, faces: Faces, klog_path: PathBuf) -> Self {
        Self {
            cmd: spec.cmd.clone(),
            root_id: spec.root_id.clone(),
            env: spec.env.clone(),
            workdir: workdir.to_path_buf(),
            reach: faces.reach,
            watch_root: faces.watch_root,
            port: 0,
            fixed_port: faces.port,
            child: None,
            klog_path,
            dumped: false,
            settles: OnceCell::new(),
        }
    }

    /// Write the seed [`HostKernel::boot_with`] would, and spawn nothing: for a kernel that runs
    /// somewhere this driver does not spawn it (a container on the same tree). Returns the REST
    /// port (`faces.port`, else a free one).
    ///
    /// # Errors
    /// A seed that cannot be written.
    pub fn seed_tree(spec: &KernelSpec, workdir: &Path, faces: Faces) -> Result<u16> {
        let k = Self::unbooted(spec, workdir, faces, PathBuf::new());
        let port = match k.fixed_port {
            Some(p) => p,
            None => free_port()?,
        };
        k.seed(port)?;
        Ok(port)
    }

    /// A handle on a kernel somebody else runs, reachable over REST on `port` (its tree was
    /// seeded by [`HostKernel::seed_tree`]). It spawns and stops nothing.
    #[must_use]
    pub fn attach(spec: &KernelSpec, workdir: &Path, port: u16) -> Self {
        let mut k = Self::unbooted(spec, workdir, Faces::default(), PathBuf::new());
        k.port = port;
        k
    }

    /// Seed `workdir`, spawn the kernel, wait on its port.
    ///
    /// # Errors
    /// A seed that cannot be written, a kernel that cannot start or never serves.
    pub async fn boot(spec: &KernelSpec, workdir: &Path) -> Result<Self> {
        Self::boot_with(spec, workdir, Faces::default()).await
    }

    /// [`HostKernel::boot`] with extra faces on the legs.
    ///
    /// # Errors
    /// As [`HostKernel::boot`].
    pub async fn boot_with(spec: &KernelSpec, workdir: &Path, faces: Faces) -> Result<Self> {
        let out_dir = oslayer::mkdtemp("fantastic-kernel-out-")?;
        let mut k = Self::unbooted(spec, workdir, faces, out_dir.join("kernel.out"));
        // THE KERNEL PICKS ITS PORT (`port: 0`): a free port named here could be taken by another
        // run's listener before this kernel binds it, and the wait below would reach that one
        k.seed(k.fixed_port.unwrap_or(0))?;
        let log = std::fs::File::create(&k.klog_path)?;
        let mut cmd = std::process::Command::new(&k.cmd[0]);
        cmd.args(&k.cmd[1..])
            .current_dir(&k.workdir)
            .envs(k.env.iter().map(|(a, b)| (a, b)))
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log);
        let child = oslayer::group_std(&mut cmd).spawn()?;
        LIVE.lock()
            .expect("live kernels")
            .push((child.id(), k.klog_path.clone()));
        k.child = Some(child);
        k.port = match k.fixed_port {
            Some(p) => p,
            None => {
                // the web host's record says the port once it serves; the kernel's exit ends the wait too
                let web = k.workdir.join(".fantastic/agents/web");
                let file = web.join("agent.yaml");
                let child = k.child.as_mut().ok_or("no kernel process")?;
                bound_port(&web, || recorded_port(&file), exit_of(child), &k.klog_path).await?
            }
        };
        // WAIT ON THE PORT, never on a guessed sleep — long enough for a hydrated
        // host (a boot may recall context first): 120 s, bounded.
        for _ in 0..1200 {
            if tokio::net::TcpStream::connect(("127.0.0.1", k.port))
                .await
                .is_ok()
            {
                return Ok(k);
            }
            if let Some(Ok(Some(st))) = k.child.as_mut().map(Child::try_wait) {
                return Err(format!("kernel exited before it served on :{} ({st})", k.port).into());
            }
            // NO EVENT: the port opens with no notice to the run (the kernel's output
            // goes to its log file); a refused connect is the only read of it
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Err(format!("kernel did not serve on :{}", k.port).into())
    }

    /// Write the faces the driver needs, before the daemon starts. A line must name an
    /// agent the tree holds (#918: a line naming no agent is refused at load), so a
    /// `reach` id gets its lines only once its record is in the tree: an agent the
    /// fixture makes later sits in `rest`'s tree, which `rest` reaches by position.
    /// A REOPEN (the same tree booted again) keeps the stores the first seed wrote. The web
    /// host's record asks for `port` (`0`: the kernel picks one and writes it back).
    fn seed(&self, port: u16) -> Result<()> {
        let w = self.workdir.join(".fantastic");
        let root_file = w.join("agent.yaml");
        if !root_file.exists() {
            std::fs::create_dir_all(&w)?;
            std::fs::write(
                &root_file,
                dump_yaml(
                    &json!({"id": self.root_id, "handler_module": "kernel_state.tools", "daemon": true}),
                )?,
            )?;
        }
        let rest_dir = w.join("agents/web/agents/rest");
        std::fs::create_dir_all(&rest_dir)?;
        let mem_dir = rest_dir.join("agents").join(MEMORY);
        if !mem_dir.join("agent.yaml").exists() {
            let mut root: Value = serde_yaml::from_str(&std::fs::read_to_string(&root_file)?)?;
            if let Some(m) = root.as_object_mut() {
                m.insert("memory_store_id".into(), json!(MEMORY));
                m.insert("store_id".into(), json!(RECORDS));
            }
            std::fs::write(&root_file, dump_yaml(&root)?)?;
            std::fs::create_dir_all(&mem_dir)?;
            std::fs::write(
                mem_dir.join("agent.yaml"),
                dump_yaml(&stores::memory_record("rest"))?,
            )?;
            let rec_dir = w.join("agents").join(RECORDS);
            std::fs::create_dir_all(&rec_dir)?;
            std::fs::write(
                rec_dir.join("agent.yaml"),
                dump_yaml(
                    &json!({"id": RECORDS, "handler_module": "file_bridge.tools",
                                  "parent_id": self.root_id, "root": ".fantastic", "allow": ["."]}),
                )?,
            )?;
            let creds_dir = rest_dir.join("agents").join(CREDS);
            std::fs::create_dir_all(&creds_dir)?;
            std::fs::write(
                creds_dir.join("agent.yaml"),
                dump_yaml(&stores::creds_record("rest", &stores::env_refs()))?,
            )?;
        }
        let mut reach = Map::new();
        for t in &self.reach {
            if t != &self.root_id
                && t != "kernel"
                && self.stored(t)?.as_object().is_some_and(|m| !m.is_empty())
            {
                reach.insert(t.clone(), lines::all());
            }
        }
        let watch: Vec<&str> = if self.watch_root {
            vec!["watch"]
        } else {
            vec![]
        };
        let verbs = |extra: &[&str]| -> Value {
            let mut v = vec!["reflect"];
            v.extend_from_slice(extra);
            lines::call(&v)
        };
        let with = |base: &Map<String, Value>, extra: &[(&str, Value)]| -> Value {
            let mut m = base.clone();
            for (k, v) in extra {
                m.insert((*k).to_string(), v.clone());
            }
            Value::Object(m)
        };
        let root = self.root_id.as_str();
        // `rest` reads the task table (`ps` on the root, [`HostKernel::quiet`]): a line
        // on the root, held by its parent `web` too (the cap, #1295)
        let web_root: Vec<&str> = watch.iter().copied().chain(["ps"]).collect();
        std::fs::write(
            w.join("agents/web/agent.yaml"),
            dump_yaml(
                &json!({"id": "web", "handler_module": "web.tools", "parent_id": root, "port": port,
                              "can": with(&reach, &[(root, verbs(&web_root))])}),
            )?,
        )?;
        std::fs::create_dir_all(w.join("agents/web/agents/ws"))?;
        std::fs::write(
            w.join("agents/web/agents/ws/agent.yaml"),
            dump_yaml(
                &json!({"id": "ws", "handler_module": "web_ws.tools", "parent_id": "web",
                              "can": with(&reach, &[(root, verbs(&watch)), ("rest", lines::all())])}),
            )?,
        )?;
        std::fs::write(
            rest_dir.join("agent.yaml"),
            dump_yaml(
                &json!({"id": "rest", "handler_module": "web_rest.tools", "parent_id": "web",
                              "can": with(&reach, &[(root, verbs(&["ps"])), ("rest", lines::create_any())])}),
            )?,
        )?;
        Ok(())
    }

    /// The kernel's pid (its process group's id).
    #[must_use]
    pub fn pid(&self) -> Option<u32> {
        self.child.as_ref().map(Child::id)
    }

    /// This kernel's REST settles, followed over its ws face (one socket, made on
    /// first use, live before it is returned).
    ///
    /// # Errors
    /// The follower could not connect or come live.
    pub async fn settles(&self) -> Result<&SettleFollower> {
        self.settles
            .get_or_try_init(|| SettleFollower::connect(self.port, "rest"))
            .await
    }

    /// One call: the POST answers its ACK, the result is the leg's settle. A
    /// refusal at launch (or an HTTP error) is the answer at once.
    ///
    /// # Errors
    /// No settle within the hang guard, or a transport failure.
    pub async fn send(&self, target: &str, payload: Value) -> Result<Reply> {
        self.call(target, payload, &Call::default()).await
    }

    /// [`HostKernel::send`] bounded by `timeout`.
    ///
    /// # Errors
    /// As [`HostKernel::send`].
    pub async fn send_timeout(
        &self,
        target: &str,
        payload: Value,
        timeout: Duration,
    ) -> Result<Reply> {
        self.call(
            target,
            payload,
            &Call {
                timeout: Some(timeout),
                ..Call::default()
            },
        )
        .await
    }

    /// [`HostKernel::send`] on the binary leg: `field` carries raw `bytes`.
    ///
    /// # Errors
    /// As [`HostKernel::send`].
    pub async fn send_blob(
        &self,
        target: &str,
        payload: Value,
        field: &str,
        bytes: &[u8],
    ) -> Result<Reply> {
        self.call(
            target,
            payload,
            &Call {
                blob: Some((field, bytes)),
                ..Call::default()
            },
        )
        .await
    }

    /// One call with options.
    ///
    /// # Errors
    /// As [`HostKernel::send`].
    pub async fn call(&self, target: &str, payload: Value, opts: &Call<'_>) -> Result<Reply> {
        // ONE DEADLINE for the whole call: the follower, the POST and the settle share
        // it, so a slow ACK shortens the wait for the settle instead of adding to it.
        let deadline = tokio::time::Instant::now() + opts.timeout.unwrap_or(SEND_TIMEOUT);
        let left = || deadline.saturating_duration_since(tokio::time::Instant::now());
        let follow = tokio::time::timeout(left(), self.settles())
            .await
            .map_err(|_| format!("call {target}: the settle follower did not come up in time"))??;
        let ack = self
            .post(
                target,
                payload,
                &Call {
                    timeout: Some(left()),
                    ..opts.clone()
                },
            )
            .await?;
        if !is_ack(&ack) {
            return Ok(Reply::json(ack));
        }
        follow.wait(&ack["pid"], left()).await
    }

    /// One POST, its body as it came: the ACK, or a refusal / an HTTP error.
    ///
    /// # Errors
    /// A transport failure or a body that is not JSON.
    pub async fn post(&self, target: &str, payload: Value, opts: &Call<'_>) -> Result<Value> {
        let mut headers: Vec<(String, String)> = Vec::new();
        let body = if let Some((field, bytes)) = opts.blob {
            let mut rest = payload;
            if let Some(m) = rest.as_object_mut() {
                m.shift_remove(field);
            }
            headers.push(("content-type".into(), "application/octet-stream".into()));
            headers.push((PAYLOAD_HEADER.into(), json_ascii(&rest)));
            headers.push((BYTES_FIELD_HEADER.into(), field.to_string()));
            bytes.to_vec()
        } else {
            headers.push(("content-type".into(), "application/json".into()));
            serde_json::to_vec(&payload)?
        };
        if let Some(id) = opts.execution_id {
            headers.push((EXEC_ID_HEADER.into(), id.to_string()));
        }
        headers.extend(
            opts.headers
                .iter()
                .map(|(k, v)| ((*k).to_string(), v.clone())),
        );
        let timeout = opts.timeout.unwrap_or(SEND_TIMEOUT);
        let r = crate::http::request(
            self.port,
            "POST",
            &format!("/rest/{target}"),
            &headers,
            &body,
            timeout,
        )
        .await?;
        if r.status >= 400 {
            let text: String = String::from_utf8_lossy(&r.body).chars().take(300).collect();
            return Ok(json!({"error": format!("HTTP {}", r.status), "body": text}));
        }
        if r.body.is_empty() {
            return Ok(Value::Null);
        }
        Ok(serde_json::from_slice(&r.body)?)
    }

    /// Create an agent (under `rest` by its `parent_id`). A create the kernel
    /// refuses is an error here: nothing is widened after the fact.
    ///
    /// # Errors
    /// The refusal, or a transport failure.
    pub async fn create(&self, meta: Value) -> Result<Reply> {
        let mut payload = json!({"type": "create_agent"});
        if let (Some(p), Some(m)) = (payload.as_object_mut(), meta.as_object()) {
            p.extend(m.clone());
        }
        let rec = self.send(&self.root_id, payload).await?;
        if rec.get("error").is_some_and(crate::value::truthy) {
            return Err(format!("create_agent refused: {}", rec.data).into());
        }
        Ok(rec)
    }

    /// Is each of `ids` QUIET now: no task of its own in `ps`, and no pass in flight
    /// (`status.generating`)?
    ///
    /// # Errors
    /// A transport failure.
    pub async fn quiet(&self, ids: &[&str]) -> Result<bool> {
        let ps = self.send("kernel", json!({"type": "ps"})).await?;
        if let Some(tasks) = ps["tasks"].as_array() {
            if tasks.iter().any(|t| ids.iter().any(|i| t["agent"] == *i)) {
                return Ok(false);
            }
        }
        for aid in ids {
            let st = self.send(aid, json!({"type": "status"})).await?;
            if crate::value::truthy(&st["generating"]) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Every execution row minted before this call is IN the kernel's memory store.
    /// The kernel's flusher writes rows in order, one batch per wake: a marker call's
    /// own row landing proves every row before it landed too. So the wait ends on the
    /// marker's row, never on a beat; `bound` is the failure guard.
    ///
    /// # Errors
    /// A transport failure, or the marker not landing within `bound`: the test fails.
    pub async fn flushed(&self, bound: Duration) -> Result<()> {
        let end = tokio::time::Instant::now() + bound;
        let ack = self
            .post(
                MEMORY,
                json!({"type": "dump"}),
                &Call {
                    timeout: Some(bound),
                    ..Call::default()
                },
            )
            .await?;
        let Some(marker) = ack["pid"].as_i64() else {
            return Err(format!("flushed: the marker call was refused: {ack}").into());
        };
        let left = || end.saturating_duration_since(tokio::time::Instant::now());
        let expired = || -> crate::Error {
            format!("flushed: the marker (row {marker}) did not land in {bound:?}").into()
        };
        // a step cut by the bound is the marker not landing in time
        let past = |e: crate::Error| {
            if left().is_zero() {
                Err(expired())
            } else {
                Err(e)
            }
        };
        if let Err(e) = self.settles().await?.wait(&ack["pid"], left()).await {
            return past(e);
        }
        // each dump is itself a new row, so it wakes the flusher: the marker lands
        // on the next batch, and every dump's own settle paces the loop
        while !left().is_zero() {
            let d = match self
                .send_timeout(MEMORY, json!({"type": "dump"}), left())
                .await
            {
                Ok(d) => d,
                Err(e) => return past(e),
            };
            if d["tables"]["rows"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|r| r["row"]["id"].as_i64() == Some(marker))
            {
                return Ok(());
            }
        }
        Err(expired())
    }

    /// `aid`'s RECORD as the kernel keeps it: its `agent.yaml` in the state folder
    /// (the operator's view). `{}` when there is none.
    ///
    /// # Errors
    /// A record that is not YAML.
    pub fn stored(&self, aid: &str) -> Result<Value> {
        let want = Path::new("agents").join(aid).join("agent.yaml");
        let hit = oslayer::walk(&self.workdir.join(".fantastic"))
            .into_iter()
            .find(|p| p.ends_with(&want));
        match hit {
            Some(p) => Ok(serde_yaml::from_str::<Value>(&std::fs::read_to_string(p)?)?),
            None => Ok(json!({})),
        }
    }

    /// The operator's stop: SIGTERM to the kernel's group, then wait (30 s). Returns
    /// the exit code; the kernel's output is still printed by `close`.
    ///
    /// # Errors
    /// No kernel process, or one that did not stop in 30 s.
    pub async fn stop(&mut self) -> Result<i32> {
        let child = self.child.as_mut().ok_or("stop: no kernel process")?;
        let mut exits = oslayer::ChildExits::arm();
        if child.try_wait()?.is_none() {
            oslayer::stop_group(child.id());
        }
        // the exit is a SIGCHLD: the wait moves on it; 30 s is the failure guard
        let end = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(st) = child.try_wait()? {
                return Ok(st.code().unwrap_or(-1));
            }
            let now = tokio::time::Instant::now();
            if now >= end {
                return Err("stop: the kernel did not exit in 30 s".into());
            }
            exits.next(end - now).await;
        }
    }

    /// Wait up to `bound` for the kernel to exit on its own (the operator signalled it
    /// from outside): its exit code (`-1` when a signal ended it), `None` past the bound.
    ///
    /// # Errors
    /// No kernel process, or a wait that failed.
    pub async fn wait_exit(&mut self, bound: Duration) -> Result<Option<i32>> {
        let child = self.child.as_mut().ok_or("wait_exit: no kernel process")?;
        let end = tokio::time::Instant::now() + bound;
        // the exit is a SIGCHLD: the wait moves on it; `bound` is the guard
        let mut exits = oslayer::ChildExits::arm();
        loop {
            if let Some(st) = child.try_wait()? {
                return Ok(Some(st.code().unwrap_or(-1)));
            }
            let now = tokio::time::Instant::now();
            if now >= end {
                return Ok(None);
            }
            exits.next(end - now).await;
        }
    }

    /// Stop the kernel's whole process group (a kill past 10 s), then print its
    /// output. Idempotent. Awaited, it never blocks a runtime thread.
    pub async fn close(&mut self) {
        if let Some(mut child) = self.child.take() {
            let pid = child.id();
            // each exit is a SIGCHLD: the waits move on it; 10 s is the guard before the kill
            let mut exits = oslayer::ChildExits::arm();
            if matches!(child.try_wait(), Ok(None)) {
                oslayer::stop_group(pid);
                let end = tokio::time::Instant::now() + Duration::from_secs(10);
                loop {
                    let now = tokio::time::Instant::now();
                    if !matches!(child.try_wait(), Ok(None)) || now >= end {
                        break;
                    }
                    exits.next(end - now).await;
                }
                if matches!(child.try_wait(), Ok(None)) {
                    oslayer::kill_group(pid);
                    while matches!(child.try_wait(), Ok(None)) {
                        exits.next(Duration::from_secs(1)).await;
                    }
                }
            }
            LIVE.lock()
                .expect("live kernels")
                .retain(|(p, _)| *p != pid);
        }
        self.finish();
    }

    /// [`HostKernel::close`] for `Drop` (a probe that errored before it closed): the
    /// same stop, its waits moved off the runtime's workers (`block_in_place`).
    fn close_now(&mut self) {
        let Some(mut child) = self.child.take() else {
            self.finish();
            return;
        };
        let pid = child.id();
        let stop = move || {
            if matches!(child.try_wait(), Ok(None)) {
                oslayer::stop_group(pid);
                // the exit is the event: a thread blocks in `wait` and says so; 10 s is
                // the guard before the kill
                let (tx, rx) = std::sync::mpsc::channel();
                let waiter = std::thread::spawn(move || {
                    let _ = child.wait();
                    let _ = tx.send(());
                });
                if rx.recv_timeout(Duration::from_secs(10)).is_err() {
                    oslayer::kill_group(pid);
                }
                let _ = waiter.join();
            }
        };
        match tokio::runtime::Handle::try_current() {
            Ok(h) if h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
                tokio::task::block_in_place(stop)
            }
            _ => stop(),
        }
        LIVE.lock()
            .expect("live kernels")
            .retain(|(p, _)| *p != pid);
        self.finish();
    }

    fn finish(&mut self) {
        drop(self.settles.take());
        if !self.dumped && self.klog_path.exists() {
            self.dumped = true;
            print_log(&self.klog_path);
        }
    }
}

impl Drop for HostKernel {
    fn drop(&mut self) {
        self.close_now();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_free_port_is_none_the_system_hands_out_itself() {
        let ports: Vec<u16> = (0..50).map(|_| free_port().unwrap()).collect();
        assert!(ports.iter().all(|p| PICKED.contains(p)), "{ports:?}");
        let mut each = ports.clone();
        each.sort_unstable();
        each.dedup();
        assert!(each.len() > 40, "the picks are spread: {ports:?}");
        if cfg!(target_os = "linux") {
            let own = std::fs::read_to_string("/proc/sys/net/ipv4/ip_local_port_range").unwrap();
            let first: u16 = own.split_whitespace().next().unwrap().parse().unwrap();
            assert!(first >= PICKED.end, "the system hands out from {first}");
        }
    }

    #[test]
    fn acks_and_runtimes() {
        assert!(is_ack(&json!({"pid": 1, "status": "accepted"})));
        assert!(!is_ack(
            &json!({"pid": 1, "status": "accepted", "error": "x"})
        ));
        assert!(!is_ack(&json!({"error": "HTTP 500"})));
        assert!(runtime("rust").is_ok());
        assert!(runtime("")
            .unwrap_err()
            .to_string()
            .starts_with("RUNTIME must be named: rust"));
    }

    #[test]
    fn a_recorded_port_is_a_bound_one() {
        let wd = oslayer::mkdtemp("e2e-unit-port-").unwrap();
        let f = wd.join("agent.yaml");
        assert_eq!(recorded_port(&f), None, "no record");
        std::fs::write(&f, "id: web\nport: 0\n").unwrap();
        assert_eq!(recorded_port(&f), None, "0 asks for one: not bound yet");
        std::fs::write(&f, "id: web\nport: 4321\n").unwrap();
        assert_eq!(recorded_port(&f), Some(4321));
        std::fs::remove_dir_all(&wd).unwrap();
    }

    #[tokio::test]
    async fn the_bound_port_is_read_when_the_record_says_it() {
        let wd = oslayer::mkdtemp("e2e-unit-bound-").unwrap();
        let f = wd.join("agent.yaml");
        std::fs::write(&f, "id: web\nport: 0\n").unwrap();
        let w = f.clone();
        let writer = tokio::spawn(async move {
            tokio::task::yield_now().await;
            std::fs::write(&w, "id: web\nport: 4321\n").unwrap();
        });
        let got = bound_port(
            &wd,
            || recorded_port(&f),
            std::future::pending::<&str>(),
            &wd.join("none"),
        )
        .await
        .unwrap();
        writer.await.unwrap();
        assert_eq!(got, 4321);
        std::fs::remove_dir_all(&wd).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_kernel_that_dies_at_boot_reports_at_once_with_its_log() {
        let wd = oslayer::mkdtemp("e2e-unit-died-").unwrap();
        let log = wd.join("kernel.out");
        let out = std::fs::File::create(&log).unwrap();
        let mut child = std::process::Command::new("sh")
            .args(["-c", "echo boot refused: no such bundle >&2; exit 3"])
            .stdout(out.try_clone().unwrap())
            .stderr(out)
            .spawn()
            .unwrap();
        let f = wd.join("agent.yaml");
        let t0 = std::time::Instant::now();
        let e = bound_port(&wd, || recorded_port(&f), exit_of(&mut child), &log)
            .await
            .unwrap_err()
            .to_string();
        assert!(
            t0.elapsed() < Duration::from_secs(60),
            "not the 120 s guard"
        );
        assert!(e.contains("exited (exit status: 3)"), "{e}");
        assert!(e.contains("boot refused: no such bundle"), "{e}");
        std::fs::remove_dir_all(&wd).unwrap();
    }

    #[test]
    fn the_seed_writes_the_legs_and_keeps_the_stores() {
        let wd = oslayer::mkdtemp("e2e-unit-seed-").unwrap();
        let k = HostKernel {
            cmd: vec![],
            root_id: lines::ROOT.into(),
            env: vec![],
            workdir: wd.clone(),
            reach: vec!["outside".into(), "later".into(), lines::ROOT.into()],
            watch_root: true,
            port: 0,
            fixed_port: None,
            child: None,
            klog_path: wd.join("none"),
            dumped: true,
            settles: OnceCell::new(),
        };
        std::fs::create_dir_all(wd.join(".fantastic/agents/outside")).unwrap();
        std::fs::write(
            wd.join(".fantastic/agents/outside/agent.yaml"),
            "id: outside\n",
        )
        .unwrap();
        k.seed(4321).unwrap();
        let port = 4321;
        let read = |p: &str| {
            serde_yaml::from_str::<Value>(&std::fs::read_to_string(wd.join(p)).unwrap()).unwrap()
        };
        let root = read(".fantastic/agent.yaml");
        assert_eq!(root["memory_store_id"], "memory");
        assert_eq!(
            root["daemon"],
            json!(true),
            "the fantastic_kernel binary serves only a root that says so"
        );
        let web = read(".fantastic/agents/web/agent.yaml");
        assert_eq!(web["port"], json!(port));
        assert_eq!(
            web["can"]["kernel_state"],
            json!({"call": ["reflect", "watch", "ps"]})
        );
        assert_eq!(web["can"]["outside"], lines::all());
        assert!(
            web["can"].get("later").is_none(),
            "an id the tree holds no record of gets no line yet"
        );
        let ws = read(".fantastic/agents/web/agents/ws/agent.yaml");
        assert_eq!(
            ws["can"]["kernel_state"],
            json!({"call": ["reflect", "watch"]})
        );
        assert_eq!(ws["can"]["rest"], lines::all());
        let rest = read(".fantastic/agents/web/agents/rest/agent.yaml");
        assert_eq!(rest["can"]["rest"], lines::create_any());
        assert_eq!(
            rest["can"]["kernel_state"],
            json!({"call": ["reflect", "ps"]})
        );
        assert_eq!(
            read(".fantastic/agents/records/agent.yaml")["root"],
            ".fantastic"
        );
        // a reopen keeps what the stores hold
        std::fs::write(
            wd.join(".fantastic/agents/web/agents/rest/agents/memory/agent.yaml"),
            "id: memory\nx: 1\n",
        )
        .unwrap();
        k.seed(0).unwrap();
        assert_eq!(
            read(".fantastic/agents/web/agents/rest/agents/memory/agent.yaml")["x"],
            json!(1)
        );
        assert_eq!(
            k.stored("records").unwrap()["handler_module"],
            "file_bridge.tools"
        );
        assert_eq!(k.stored("nobody").unwrap(), json!({}));
        std::fs::remove_dir_all(&wd).unwrap();
    }
}
