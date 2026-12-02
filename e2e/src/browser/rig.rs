//! THE CANVAS TEST FIXTURE — one rig every CLI canvas test shares (the canvas rig;
//! E40 is its base).
//!
//! The fixture is the PRODUCT: the `fantastic-tui` binary, `fantastic canvas` in a fresh
//! directory, a real headless Chrome over CDP. A live test takes its model from the
//! kernel suite's plug (`BACKEND=…`, [`crate::ai::backends`]); a scripted test runs no model.
//!
//! ARTIFACTS stay NEAR, and are safe to wipe: every run writes under
//! `src/tui/e2e/runs/<stamp>/<test id>/` (gitignored) — the host's log (the kernel's
//! message stream), the project dir, the page's final DOM and a summary — and
//! `src/tui/e2e/wipe.sh` clears them. Nothing goes to the system temp dir.
//!
//! A page is opened with [`Rig::page`] and closed with [`Rig::close_page`] (which writes
//! the page's final DOM and errors); an error between them leaves the Chrome to its drop.

use super::builds;
use super::canvas::{host_call, tail_of};
use super::dev_surface::{frame_eval, py};
use crate::ai::backends::{backend, Backend};
use super::host_proc::Proc;
use crate::cdp::chrome::{chrome_path, launch_argv};
use crate::cdp::{attach, Chrome, Page, MAC_CHROME};
use crate::host::free_port;
use crate::oslayer::{self, make_private, private_dirs, read_lossy};
use crate::verdict::Outcome;
use regex::Regex;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

/// The backends the CLI links, and the cargo feature that links each.
pub const FEATURES: [(&str, &str); 5] = [
    ("responses_backend.tools", "responses"),
    ("vllm_backend.tools", "vllm"),
    ("ollama_backend.tools", "ollama"),
    ("anthropic_backend.tools", "anthropic"),
    ("foundation_models_backend.tools", "foundation-models"),
];
/// Where a run's key comes from, per provider (the plug's own environment).
pub const KEY_VARS: [(&str, &str); 2] = [("vllm", "VLLM_API_KEY"), ("responses", "OPENAI_API_KEY")];
/// A cell's geometry — kept in its view's layout (`layout.ts`), never on the cell.
pub const GEOMETRY: [&str; 4] = ["x", "y", "width", "height"];
/// The main canvas's folder on the host (`canvas_root`, under `user`): a cell's backend lives here.
pub const FOLDER: &str = "agents/user/agents/canvas_root";
/// The runner's hard stop per test (the old launcher's hard stop), less a margin for teardown and the verdict line.
pub const HARD_STOP_S: f64 = 15.0 * 60.0 - 30.0;
/// The page size `page()` opens with by default, and the one `init()`'s Chrome is launched for.
pub const DEFAULT_SIZE: (u32, u32) = (1500, 950);
/// The narrowest page that takes over the Chrome `init()` left up.
pub const REUSE_MIN_WIDTH: u32 = 800;
/// A `done` (not awaiting) that holds this long ends the wait.
pub const ENDED_HOLD_S: f64 = 3.0;

/// The `host[:port]` of a URL, lowercased — as the product's `kern/keys`.
#[must_use]
pub fn host_of(endpoint: &str) -> String {
    let rest = endpoint.rsplit("://").next().unwrap_or(endpoint);
    let first = rest.split('/').next().unwrap_or("");
    let first = first.split('?').next().unwrap_or("").split('#').next().unwrap_or("");
    first.rsplit('@').next().unwrap_or("").to_lowercase()
}

/// The home's AI saved set-ups: `user/setups/ai_agent`.
#[must_use]
pub fn saved_dir(home: &Path) -> PathBuf {
    home.join("user").join("setups").join("ai_agent")
}

/// The home's keys (mode, refs, the plain file): `user/keys`.
#[must_use]
pub fn keys_dir(home: &Path) -> PathBuf {
    home.join("user").join("keys")
}

/// A file written owner-only (0600), its dirs 0700.
///
/// # Errors
/// The OS's refusal.
pub fn private_write(p: &Path, text: &str) -> crate::Result<()> {
    private_dirs(p.parent().unwrap_or(Path::new(".")))?;
    std::fs::write(p, text)?;
    make_private(p)?;
    Ok(())
}

fn env(k: &str) -> Option<String> {
    std::env::var(k).ok().filter(|v| !v.is_empty())
}

/// The PRODUCT's key path, seeded the way a user's set-up leaves it: the plain key mode,
/// the ref remembered, its value in the 0600 credentials file. Returns the saved set-up
/// without the plug's own `credentials`: the product names its own ref at spawn.
///
/// # Errors
/// A file cannot be written.
pub fn seed_key(home: &Path, record: &Value) -> crate::Result<Value> {
    let mut rec: Map<String, Value> = record.as_object().cloned().unwrap_or_default().into_iter().filter(|(k, _)| k != "credentials").collect();
    // the window the model has (owner: 262144 for window AND output)
    if let Some(ctx) = env("CTX").and_then(|c| c.parse::<u64>().ok()) {
        rec.entry("context_window").or_insert(json!(ctx));
    }
    // the thought: the RUN's, when it names one; else vllm_backend's own
    if rec.get("handler_module").and_then(Value::as_str) == Some("vllm_backend.tools") {
        if let Some(e) = env("REASONING_EFFORT") {
            rec.insert("reasoning_effort".into(), json!(e));
        }
        if let Some(b) = env("THINKING_TOKEN_BUDGET").and_then(|b| b.parse::<u64>().ok()) {
            rec.insert("thinking_token_budget".into(), json!(b));
        }
    }
    let provider = rec.get("handler_module").and_then(Value::as_str).unwrap_or("").trim_end_matches("_backend.tools").to_string();
    let key = KEY_VARS.iter().find(|(p, _)| *p == provider).and_then(|(_, v)| env(v)).unwrap_or_default();
    let endpoint = rec.get("endpoint").and_then(Value::as_str).unwrap_or("").to_string();
    if key.is_empty() || endpoint.is_empty() {
        return Ok(Value::Object(rec));
    }
    let (r, host) = (format!("{provider}/{}", host_of(&endpoint)), host_of(&endpoint));
    private_write(&keys_dir(home).join("mode"), "plain")?;
    private_write(&keys_dir(home).join("refs.json"), &json!({ r.clone(): host.clone() }).to_string())?;
    // at rest the value carries its HOST (`{host, fields}`): a stored value with no host is refused at read
    let creds = json!({"refs": { r: {"host": host, "fields": {"api_key": key}} }});
    private_write(&keys_dir(home).join("credentials.yaml"), &serde_yaml::to_string(&creds)?)?;
    Ok(Value::Object(rec))
}

/// `(argv, its exact allowed line)` for a job that runs the interpreter on `args`.
#[must_use]
pub fn py_job(args: &[&str]) -> (Vec<String>, String) {
    let mut argv = vec![py()];
    argv.extend(args.iter().map(|a| (*a).to_string()));
    let line = format!("^{}$", super::dev_surface::re_escape(&super::dev_surface::shlex_join(&argv)));
    (argv, line)
}

/// A command line running the interpreter on `args`, as typed into ANY shell (sh, bash,
/// zsh, cmd.exe): the interpreter's path double-quoted, nothing else.
#[must_use]
pub fn py_typed(args: &[&str]) -> String {
    let mut parts = vec![format!("\"{}\"", py())];
    parts.extend(args.iter().map(|a| (*a).to_string()));
    parts.join(" ")
}

/// Where the host's log stands: its newest `[n]` line.
#[must_use]
pub fn log_at(log: &Path) -> String {
    let text = read_lossy(log);
    text.lines().rev().find(|l| l.starts_with('[')).map(|l| l.chars().take(80).collect()).unwrap_or_default()
}

/// A trusted html panel record, as a ported project holds one.
#[must_use]
pub fn html_cell(cid: &str, name: &str, x: i64, y: i64, html: &str, w: i64, h: i64) -> Value {
    json!({"id": cid, "handler_module": "html_agent.ts", "display_name": name, "trusted": true,
           "html": html, "x": x, "y": y, "width": w, "height": h})
}

/// [`html_cell`] at the default 340 x 240.
#[must_use]
pub fn html_cell_default(cid: &str, name: &str, x: i64, y: i64, html: &str) -> Value {
    html_cell(cid, name, x, y, html, 340, 240)
}

/// A cell record with extra fields merged over (`html_cell(..., **extra)`).
#[must_use]
pub fn with(mut cell: Value, extra: Value) -> Value {
    if let (Some(c), Some(e)) = (cell.as_object_mut(), extra.as_object()) {
        for (k, v) in e {
            c.insert(k.clone(), v.clone());
        }
    }
    cell
}

/// A page opened by [`Rig::page`]: the CDP page and the Chrome behind it.
pub struct RigPage {
    /// The page.
    pub pg: Page,
    chrome: Chrome,
}

impl std::ops::Deref for RigPage {
    type Target = Page;
    fn deref(&self) -> &Page {
        &self.pg
    }
}

/// One test's world: its artifacts dir, its binary, its home, its host.
pub struct Rig {
    /// When the rig was made: the runner's HARD STOP counts from here — build and boot included.
    pub born: Instant,
    /// The test's dir.
    pub dir: PathBuf,
    /// Its `test.yaml`.
    pub spec: Value,
    /// Its id.
    pub id: String,
    /// Its `limits:`.
    pub limits: Value,
    /// Its artifacts dir.
    pub art: PathBuf,
    /// The project dir the host runs over.
    pub proj: PathBuf,
    /// The throwaway FANTASTIC_HOME.
    pub home: PathBuf,
    /// The host's log.
    pub log: PathBuf,
    /// A live (model) test.
    pub live: bool,
    /// The model plug, once asked for.
    pub plug: Option<Backend>,
    /// The private copy of the binary.
    pub binary: PathBuf,
    /// The copied cargo example (an embedder), when asked for.
    pub example: Option<PathBuf>,
    host: Option<Proc>,
    warm: Option<Chrome>,
    /// The canvas url.
    pub url: String,
    /// The port the host serves on.
    pub port: u16,
    /// The summary written at `finish`.
    pub summary: Map<String, Value>,
    /// Every page wait that ran out, from the last closed page.
    pub misses: Vec<String>,
}

impl Rig {
    /// A rig for the test in `test_dir` (its `test.yaml` is read), a fresh artifacts dir.
    ///
    /// # Errors
    /// The test.yaml is unreadable, or the artifacts dir cannot be made.
    pub fn new(test_dir: &Path, live: bool) -> crate::Result<Self> {
        let spec: Value = serde_yaml::from_str(&std::fs::read_to_string(test_dir.join("test.yaml"))?)?;
        let id = spec["id"].as_str().ok_or("test.yaml has no id")?.to_string();
        let stamp = env("CANVAS_E2E_STAMP").unwrap_or_else(oslayer::stamp);
        let art = crate::repo_root().join("src").join("tui").join("e2e").join("runs").join(stamp).join(&id);
        if art.exists() {
            std::fs::remove_dir_all(&art)?;
        }
        std::fs::create_dir_all(&art)?;
        let proj = art.join("proj");
        std::fs::create_dir(&proj)?;
        let limits = spec.get("limits").filter(|v| !v.is_null()).cloned().unwrap_or_else(|| json!({}));
        Ok(Self {
            born: Instant::now(),
            dir: test_dir.to_path_buf(),
            spec,
            id: id.clone(),
            limits,
            home: art.join("home"),
            log: art.join("host.log"),
            proj,
            art,
            live,
            plug: None,
            binary: PathBuf::new(),
            example: None,
            host: None,
            warm: None,
            url: String::new(),
            port: free_port()?,
            summary: Map::from_iter([("id".to_string(), json!(id))]),
            misses: Vec::new(),
        })
    }

    // ── the model plug (live tests) ─────────────────────────────────────────
    /// The plug's blockers, or `None` when it can run on this CLI.
    pub fn plug_or_refusal(&mut self) -> crate::Result<Option<String>> {
        let b = backend(None)?;
        let why = if !b.blockers().is_empty() {
            Some(format!("the plug cannot run: {}", b.blockers().join("; ")))
        } else if !FEATURES.iter().any(|(m, _)| *m == b.handler_module) {
            Some(format!("the CLI links no {} — it links {}", b.handler_module, FEATURES.iter().map(|(m, _)| *m).collect::<Vec<_>>().join(", ")))
        } else {
            None
        };
        self.plug = Some(b);
        Ok(why)
    }

    /// The plug's record fields for `create_agent` (no role, no overrides).
    ///
    /// # Panics
    /// When no plug was asked for.
    #[must_use]
    pub fn plug_record(&self) -> Value {
        Value::Object(self.plug().record(None, &Map::new()))
    }

    /// The plug (asked for by [`Rig::plug_or_refusal`]).
    ///
    /// # Panics
    /// When no plug was asked for.
    #[must_use]
    pub fn plug(&self) -> &Backend {
        self.plug.as_ref().expect("plug_or_refusal ran first")
    }

    /// Build the CLI, and copy it to `self.binary`. `example`: also copy that cargo example
    /// of the CLI crate (an embedder) to `self.example` — the run's prebuilt `FANTASTIC_EMBEDDER`, else built here.
    ///
    /// # Errors
    /// The build or a copy failed.
    pub async fn build(&mut self, features: &[&str], example: Option<&str>) -> crate::Result<()> {
        let mut feats: Vec<String> = features.iter().map(|f| (*f).to_string()).collect();
        if let Some(p) = &self.plug {
            if let Some((_, f)) = FEATURES.iter().find(|(m, _)| *m == p.handler_module) {
                feats.push((*f).to_string());
            }
        }
        feats.sort();
        feats.dedup();
        let mut args: Vec<String> = vec!["build".into(), "-p".into(), "fantastic-tui".into()];
        if !feats.is_empty() {
            args.extend(["--features".into(), feats.join(",")]);
        }
        // the build AND the copy under one lock: another test's build (other features) cannot land in between
        let _lock = builds::build_lock(&builds::e2e_target()).await?;
        let src = match builds::prebuilt("FANTASTIC_BIN") {
            Some(p) => p,
            None => {
                let a: Vec<&str> = args.iter().map(String::as_str).collect();
                builds::cargo(&a).await?;
                builds::bin()
            }
        };
        self.binary = oslayer::exe(&self.art.join("fantastic"));
        builds::private_copy(&src, &self.binary)?; // a private copy: another build cannot swap it mid-run
        if let Some(ex) = example {
            // the run's prebuilt embedder (`fantastic-e2e build`), else built here
            let ex_src = match builds::prebuilt("FANTASTIC_EMBEDDER") {
                Some(p) => p,
                None => {
                    let mut a: Vec<&str> = args.iter().map(String::as_str).collect();
                    a.extend(["--example", ex]);
                    builds::cargo(&a).await?;
                    oslayer::exe(&builds::e2e_target().join("debug").join("examples").join(ex))
                }
            };
            let dst = oslayer::exe(&self.art.join(ex));
            builds::private_copy(&ex_src, &dst)?;
            self.example = Some(dst);
        }
        Ok(())
    }

    /// A throwaway FANTASTIC_HOME — with `record` saved as the default, or none.
    ///
    /// # Errors
    /// A file cannot be written.
    pub fn make_home(&self, record: Option<&Value>, name: &str) -> crate::Result<()> {
        private_dirs(&saved_dir(&self.home))?;
        make_private(&self.home)?;
        if let Some(record) = record {
            let record = seed_key(&self.home, record)?;
            private_write(&saved_dir(&self.home).join(format!("{name}.yaml")), &serde_yaml::to_string(&record)?)?;
            private_write(&saved_dir(&self.home).join(".preferred"), name)?;
        }
        Ok(())
    }

    // ── the host ──────────────────────────────────────────────────────────
    /// The host's environment: this process's, with a throwaway `FANTASTIC_HOME`.
    #[must_use]
    pub fn env(&self) -> Vec<(String, String)> {
        vec![("FANTASTIC_HOME".to_string(), self.home.to_string_lossy().into_owned())]
    }

    /// Start `fantastic canvas`, waiting for its url and its send channel.
    ///
    /// # Errors
    /// The host exited, or never announced the canvas or opened its channel.
    pub async fn start(&mut self) -> crate::Result<()> {
        let first = !self.proj.join(".fantastic").exists();
        let mut args = vec!["canvas".to_string()];
        if first {
            args.extend(["--port".into(), self.port.to_string()]);
        }
        self.host = Some(self.launch(&args).await?);
        Ok(())
    }

    /// Start `fantastic <args>` in the project over the host log and hand the process
    /// back: waits for the canvas url and the send channel. A probe that reads the host's
    /// exit code (or runs several) holds the [`Proc`] itself; [`Rig::start`] keeps it.
    ///
    /// # Errors
    /// The host exited, or never announced the canvas or opened its channel.
    pub async fn launch(&mut self, args: &[String]) -> crate::Result<Proc> {
        {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&self.log)?;
            writeln!(f, "\n=== start {}", super::dev_surface::shlex_join(args))?;
        }
        let out = std::fs::OpenOptions::new().create(true).append(true).open(&self.log)?;
        let err = out.try_clone()?;
        let mut cmd = tokio::process::Command::new(&self.binary);
        cmd.args(args).current_dir(&self.proj).envs(self.env()).stdin(Stdio::null()).stdout(out).stderr(err);
        // guarded from the spawn: an error, a cancel or no announcement kills the group
        let mut host = Proc::spawn(&mut cmd)?;
        let announce = Regex::new(r"(?m)^fantastic: the canvas: (\S+)")?;
        let mut found = None;
        for _ in 0..600 {
            if let Some(code) = host.exited() {
                return Err(format!("the host exited {code}: {}", tail_of(&read_lossy(&self.log), 800)).into());
            }
            let log = read_lossy(&self.log);
            let run = log.rsplit("=== start").next().unwrap_or("");
            if let Some(m) = announce.captures(run) {
                found = Some(m[1].to_string());
                break;
            }
            // NO EVENT: the host announces its url only in its log file
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        let Some(url) = found else {
            return Err("the host never announced the canvas".into());
        };
        self.port = url.split_once("://").map_or("", |(_, r)| r).split('/').next().unwrap_or("").rsplit(':').next().and_then(|p| p.parse().ok()).unwrap_or(self.port); // what the host really serves on
        self.url = url;
        // the URL is printed before the kernel's send channel opens: wait for it
        let mcp = self.proj.join(".fantastic").join("cli").join("mcp.yaml");
        for _ in 0..600 {
            if let Some(code) = host.exited() {
                return Err(format!("the host exited {code}: {}", tail_of(&read_lossy(&self.log), 800)).into());
            }
            if mcp.exists() {
                return Ok(host);
            }
            // NO EVENT: the send channel is a file the host writes once it listens
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        Err("the host never opened its send channel".into())
    }

    /// The running host's pid, when it is up.
    #[must_use]
    pub fn host_pid(&self) -> Option<u32> {
        self.host.as_ref().map(Proc::pid)
    }

    /// Stop the host, the whole group: a child of the host that outlives it keeps the state folder's lock.
    pub async fn stop(&mut self) {
        let Some(mut host) = self.host.take() else { return };
        host.stop().await;
    }

    /// A fresh project, then SEEDED the way the product stores it: first boot (inits the
    /// dir), one page load (the canvas root is made, and the tree cell a fresh canvas
    /// places), stop, write the seed records, boot again. Without `tree` the tree cell is
    /// closed before the seeds (a canvas whose person closed it): the scenario's own cells
    /// are the only ones.
    ///
    /// # Errors
    /// The host or the page failed, or a seed could not be written.
    pub async fn init(&mut self, cells: &[Value], host_agents: &[(String, Value)], tree: bool) -> crate::Result<()> {
        self.start().await?;
        self.touch().await?;
        self.stop().await;
        if !tree {
            self.close_tree()?;
        }
        if !cells.is_empty() {
            self.seed_cells(cells)?;
        }
        for (parent, rec) in host_agents {
            self.seed_host_agent(parent, rec)?;
        }
        self.start().await
    }

    async fn touch(&mut self) -> crate::Result<()> {
        // until the page has STORED its root view: seeds written before that land under a
        // view the next boot makes afresh, and never load. The Chrome stays up (self.warm):
        // `page()` takes it over, so a scenario launches ONE Chrome.
        let root = self.cells_dir().parent().expect("cells dir has a parent").join("agent.yaml");
        let mut chrome = self.launch_chrome(DEFAULT_SIZE.0, DEFAULT_SIZE.1, &[])?;
        let pg = self.session(&mut chrome, DEFAULT_SIZE.0, DEFAULT_SIZE.1, false).await?;
        let mut stored = false;
        for _ in 0..120 {
            if root.is_file() {
                stored = true;
                break;
            }
            // NO EVENT: the page stores its root view on disk with no notice to the run
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        if !stored {
            std::fs::write(self.art.join("touch_page_errors.json"), serde_json::to_string_pretty(&pg.logs())?)?;
            std::fs::write(self.art.join("touch_page.html"), pg.js("document.documentElement.outerHTML").await?.as_str().unwrap_or(""))?;
            return Err(format!("the page never stored its root view: {}", root.display()).into());
        }
        // and the tree cell a fresh canvas places (#698), stored like any cell
        for _ in 0..120 {
            if !self.tree_cells().is_empty() {
                break;
            }
            // NO EVENT: the tree cell's record lands on disk with no notice to the run
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        // NO EVENT: the page's remaining store writes after the tree cell carry no mark; the host stops next
        tokio::time::sleep(Duration::from_secs(1)).await;
        // the host stops next: this tab must not sit on a dead canvas, retrying
        pg.cdp("Page.navigate", json!({"url": "about:blank"})).await?;
        pg.close().await;
        self.warm = Some(chrome);
        Ok(())
    }

    // ── the disk: seeding and reading the two trees ─────────────────────────
    /// The root view's cells folder.
    #[must_use]
    pub fn cells_dir(&self) -> PathBuf {
        self.proj.join(".fantastic/web/agents/canvas/agents/view_root/agents")
    }

    fn agent_files(dir: &Path) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
            .map(|rd| rd.flatten().map(|e| e.path().join("agent.yaml")).filter(|p| p.is_file()).collect())
            .unwrap_or_default();
        v.sort();
        v
    }

    /// The root view's cells that show the `sidebar` agent's view (the tree cell).
    #[must_use]
    pub fn tree_cells(&self) -> Vec<String> {
        Self::agent_files(&self.cells_dir())
            .into_iter()
            .filter(|f| super::canvas::yaml_or_empty(f)["backend_id"] == "sidebar")
            .filter_map(|f| f.parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()))
            .collect()
    }

    /// Close the tree cell (host stopped): its record and its rects go, as a close leaves them.
    ///
    /// # Errors
    /// A file cannot be changed.
    pub fn close_tree(&self) -> crate::Result<()> {
        for cid in self.tree_cells() {
            std::fs::remove_dir_all(self.cells_dir().join(&cid))?;
            let Ok(rd) = std::fs::read_dir(self.cells_dir()) else { continue };
            for d in rd.flatten().filter(|e| e.file_name().to_string_lossy().starts_with("layout_")) {
                let f = d.path().join("agent.yaml");
                if !f.is_file() {
                    continue;
                }
                let mut rec = super::canvas::yaml_or_empty(&f);
                if let Some(rects) = rec.get_mut("rects").and_then(Value::as_object_mut) {
                    if rects.remove(&cid).is_some() {
                        std::fs::write(&f, serde_yaml::to_string(&rec)?)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Write page cells into the root view as the page loader stores them (host stopped):
    /// each cell's x/y/width/height into the view's free-canvas layout, never on the cell.
    ///
    /// # Errors
    /// A file cannot be written.
    pub fn seed_cells(&self, cells: &[Value]) -> crate::Result<()> {
        let mut rects = self.rects("canvas");
        for c in cells {
            let obj = c.as_object().cloned().unwrap_or_default();
            let id = obj.get("id").and_then(Value::as_str).ok_or("a seeded cell has an id")?.to_string();
            let mut rec = Map::new();
            rec.insert("parent_id".into(), json!("view_root"));
            for (k, v) in &obj {
                if !GEOMETRY.contains(&k.as_str()) {
                    rec.insert(k.clone(), v.clone());
                }
            }
            let g: Vec<(&str, &Value)> = GEOMETRY.iter().filter_map(|k| obj.get(*k).map(|v| (*k, v))).collect();
            if !g.is_empty() {
                let mut r = json!({"x": 0, "y": 0, "width": 480, "height": 320});
                for (k, v) in rects.get(&id).and_then(Value::as_object).into_iter().flatten() {
                    r[k] = v.clone();
                }
                for (k, v) in g {
                    r[k] = v.clone();
                }
                rects.insert(id.clone(), r);
            }
            let d = self.cells_dir().join(&id);
            std::fs::create_dir_all(&d)?;
            std::fs::write(d.join("agent.yaml"), serde_yaml::to_string(&Value::Object(rec))?)?;
        }
        if !rects.is_empty() {
            let d = self.cells_dir().join("layout_canvas");
            std::fs::create_dir_all(&d)?;
            let rec = json!({"id": "layout_canvas", "parent_id": "view_root", "handler_module": "layout.ts", "rects": rects});
            std::fs::write(d.join("agent.yaml"), serde_yaml::to_string(&rec)?)?;
        }
        Ok(())
    }

    /// The cell pinned in the layout agent `layout_<layout>` (its `pinned`): `mobile` is the column's.
    #[must_use]
    pub fn pinned(&self, layout: &str) -> Option<String> {
        let f = self.cells_dir().join(format!("layout_{layout}")).join("agent.yaml");
        if !f.exists() {
            return None;
        }
        super::canvas::yaml_or_empty(&f)["pinned"].as_str().map(str::to_string)
    }

    /// Where the root view's cells sit in the layout agent `layout_<layout>` (its rects): `canvas` is the free canvas, `mobile` the column.
    #[must_use]
    pub fn rects(&self, layout: &str) -> Map<String, Value> {
        let f = self.cells_dir().join(format!("layout_{layout}")).join("agent.yaml");
        if !f.exists() {
            return Map::new();
        }
        super::canvas::yaml_or_empty(&f)["rects"].as_object().cloned().unwrap_or_default()
    }

    /// Write a HOST agent record under `parent_path` (e.g. [`FOLDER`], the root view's
    /// backend folder) — loaded at the next boot.
    ///
    /// # Errors
    /// A file cannot be written.
    pub fn seed_host_agent(&self, parent_path: &str, rec: &Value) -> crate::Result<()> {
        let id = rec["id"].as_str().ok_or("a seeded agent has an id")?;
        let d = self.proj.join(".fantastic").join(parent_path).join("agents").join(id);
        std::fs::create_dir_all(&d)?;
        std::fs::write(d.join("agent.yaml"), serde_yaml::to_string(rec)?)?;
        Ok(())
    }

    fn host_files(&self, agent_id: &str) -> Vec<PathBuf> {
        oslayer::walk(&self.proj.join(".fantastic"))
            .into_iter()
            .filter(|f| f.file_name().is_some_and(|n| n == "agent.yaml") && f.parent().and_then(|p| p.file_name()).is_some_and(|n| n == agent_id))
            .collect()
    }

    /// Merge `fields` into a HOST agent's record on disk (host stopped).
    ///
    /// # Errors
    /// No such record, or a file cannot be written.
    pub fn patch_host_agent(&self, agent_id: &str, fields: &Value) -> crate::Result<()> {
        let Some(f) = self.host_files(agent_id).into_iter().next() else {
            return Err(format!("no host record {agent_id} to patch").into());
        };
        let mut rec = super::canvas::yaml_or_empty(&f);
        for (k, v) in fields.as_object().into_iter().flatten() {
            rec[k] = v.clone();
        }
        std::fs::write(&f, serde_yaml::to_string(&rec)?)?;
        Ok(())
    }

    /// The root view's cells (every child but the background and the layouts).
    #[must_use]
    pub fn cells(&self) -> Vec<Value> {
        Self::agent_files(&self.cells_dir())
            .into_iter()
            // a cell deleted between the listing and the read is no longer a cell
            .filter_map(|f| super::canvas::yaml_of(&f).ok())
            .filter(|r| !["background.ts", "layout.ts"].contains(&r["handler_module"].as_str().unwrap_or("")))
            .collect()
    }

    /// The canvas page's guid.
    #[must_use]
    pub fn page_guid(&self) -> String {
        let f = self.proj.join(".fantastic/web/agents/canvas/agent.yaml");
        if !f.exists() {
            return String::new();
        }
        super::canvas::yaml_or_empty(&f)["guid"].as_str().unwrap_or("").to_string()
    }

    /// A HOST agent's record on disk, when there is one.
    #[must_use]
    pub fn host_record(&self, agent_id: &str) -> Option<Value> {
        self.host_files(agent_id).into_iter().find_map(|f| super::canvas::yaml_of(&f).ok())
    }

    /// Where the host's log stands: its newest `[n]` line.
    #[must_use]
    pub fn log_at(&self) -> String {
        log_at(&self.log)
    }

    // ── the evidence: the host's own stream ─────────────────────────────────
    /// Every call to a PAGE agent, `<page guid>|<agent> call <verb>` (only a cell's AI holds peer grants).
    #[must_use]
    pub fn page_calls(&self) -> Vec<String> {
        let g = self.page_guid();
        if g.is_empty() {
            return Vec::new();
        }
        let re = Regex::new(&format!(r"^\[\d+\] {}\|\S+ call \S+", regex::escape(&g))).expect("a valid pattern");
        read_lossy(&self.log).lines().filter(|l| re.is_match(l)).map(|l| l.split_once(' ').map_or(String::new(), |x| x.1.to_string())).collect()
    }

    /// How the AI LOOKED at the canvas once its cell existed: every call to a page agent,
    /// and every host-side read of the canvas's records (`web_loader load_tree` — its
    /// control-plane reach allows it) after its view folder's `spawn`.
    #[must_use]
    pub fn looks_since_spawn(&self) -> Vec<String> {
        let g = self.page_guid();
        let spawn = Regex::new(r"^\[\d+\] canvas_root call spawn").expect("a valid pattern");
        let load = Regex::new(r"^\[\d+\] web_loader call load_tree").expect("a valid pattern");
        let call = (!g.is_empty()).then(|| Regex::new(&format!(r"^\[\d+\] {}\|\S+ call \S+", regex::escape(&g))).expect("a valid pattern"));
        let (mut out, mut armed) = (Vec::new(), false);
        for line in read_lossy(&self.log).lines() {
            if spawn.is_match(line) {
                armed = true;
            } else if armed && (load.is_match(line) || call.as_ref().is_some_and(|c| c.is_match(line))) {
                out.push(line.split_once(' ').map_or(String::new(), |x| x.1.to_string()));
            }
        }
        out
    }

    // ── the browser ───────────────────────────────────────────────────────
    fn launch_chrome(&self, width: u32, height: u32, extra: &[String]) -> crate::Result<Chrome> {
        let cdp = free_port()?;
        // CANVAS_HEADFUL=1: a visible Chrome on the real GPU (a load test's frame rate is
        // the GPU's, not the software rasterizer's); headless: software WebGL (SwiftShader)
        // — the terminals draw with WebGL
        let headful = std::env::var("CANVAS_HEADFUL").as_deref() == Ok("1");
        let exe = chrome_path().unwrap_or_else(|_| MAC_CHROME.to_string());
        let mut ex = vec!["--autoplay-policy=no-user-gesture-required".to_string()];
        ex.extend(extra.iter().cloned());
        let argv = launch_argv(&exe, headful, width, height, cdp, &self.art.join("chrome"), &ex);
        if !Path::new(&exe).exists() {
            return Err(format!("no Chrome at {exe}: set CHROME").into());
        }
        Chrome::launch(argv, &self.art.join(format!("chrome-{cdp}.log")), cdp)
    }

    /// Open a page of `width` x `height` on the canvas, drawn. The Chrome `init()` left up
    /// serves the FIRST page opened without extra flags, its window put at this page's size
    /// (what `--window-size` does at launch); a page with extra flags, or a phone-wide one (a
    /// headless window has a width floor, so that window must be launched at its size), closes
    /// it first (one Chrome per user-data-dir) and launches its own.
    ///
    /// # Errors
    /// Chrome or the page failed.
    pub async fn page(&mut self, width: u32, height: u32, extra: &[String]) -> crate::Result<RigPage> {
        let mut warm = self.warm.take();
        if warm.is_some() && (!extra.is_empty() || width < REUSE_MIN_WIDTH) {
            if let Some(mut w) = warm.take() {
                w.stop().await;
            }
        }
        let resize = warm.is_some();
        let mut chrome = match warm {
            Some(c) => c,
            None => self.launch_chrome(width, height, extra)?,
        };
        let pg = self.session(&mut chrome, width, height, resize).await?;
        Ok(RigPage { pg, chrome })
    }

    /// Close a page: its final DOM, its errors and (when kept) its ws log are written; its Chrome stopped.
    ///
    /// # Errors
    /// A file cannot be written.
    pub async fn close_page(&mut self, mut rp: RigPage) -> crate::Result<()> {
        let html = rp.pg.js("document.documentElement.outerHTML").await?;
        std::fs::write(self.art.join("page.html"), html.as_str().unwrap_or(""))?;
        std::fs::write(self.art.join("page_errors.json"), serde_json::to_string_pretty(&rp.pg.logs())?)?;
        if let Some(l) = rp.pg.ws_log() {
            std::fs::write(self.art.join("ws_frames.log"), l.join("\n"))?;
        }
        self.misses = rp.pg.misses();
        rp.pg.close().await;
        rp.chrome.stop().await;
        Ok(())
    }

    /// One CDP session on `chrome`'s tab: the canvas open and drawn.
    async fn session(&self, chrome: &mut Chrome, width: u32, height: u32, resize: bool) -> crate::Result<Page> {
        let pg = attach(chrome, Duration::from_secs(30)).await?;
        let log = self.log.clone();
        pg.set_mark(move || log_at(&log));
        pg.cdp("Runtime.enable", json!({})).await?;
        pg.cdp("Page.enable", json!({})).await?;
        if resize {
            let win = pg.cdp("Browser.getWindowForTarget", json!({})).await?;
            pg.cdp("Browser.setWindowBounds", json!({"windowId": win["windowId"], "bounds": {"width": width, "height": height}})).await?;
            let mut seen = Value::Null;
            for _ in 0..30 {
                // until the window has settled at its size
                let now = pg.js("[innerWidth, innerHeight]").await?;
                if now == seen {
                    break;
                }
                seen = now;
                // NO EVENT: "settled" is two equal reads of the size a beat apart
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
        pg.viewport(i64::from(width), i64::from(height)).await?;
        if env("CANVAS_WS_LOG").as_deref() == Some("1") {
            pg.keep_ws_log();
            pg.cdp("Network.enable", json!({})).await?;
        }
        if env("CANVAS_COUNT_RO").as_deref() == Some("1") {
            // count ResizeObserver callbacks (a load probe's suspect)
            pg.cdp(
                "Page.addScriptToEvaluateOnNewDocument",
                json!({"source": "(()=>{const R=window.ResizeObserver; window.__ro=0;\n                  window.ResizeObserver=class extends R{constructor(cb){super((...a)=>{window.__ro++; return cb(...a)})}}})()"}),
            )
            .await?;
        }
        pg.open(&self.url).await?;
        pg.until("!!document.getElementById('canvas')", 30.0).await?;
        // NO EVENT: the page marks no moment its first state frame is laid out (a mark
        // would be a new field), so the twins take a beat after the canvas exists
        tokio::time::sleep(Duration::from_millis(1500)).await;
        Ok(pg)
    }

    /// Seconds still usable under the runner's 15-minute hard stop, keeping `reserve` for
    /// what must run after (the scripted checks).
    #[must_use]
    pub fn left(&self, reserve: f64) -> f64 {
        (HARD_STOP_S - self.born.elapsed().as_secs_f64() - reserve).max(0.0)
    }

    /// The test's own `limit`, cut to what the hard stop leaves.
    #[must_use]
    pub fn budget(&self, limit: f64, reserve: f64) -> f64 {
        limit.min(self.left(reserve))
    }

    /// Record the summary; the probe returns the outcome this makes.
    pub fn finish(&mut self, ok: bool, note: &str) -> Outcome {
        if let Some(mut w) = self.warm.take() {
            w.terminate();
        }
        self.summary.insert("ok".into(), json!(ok));
        self.summary.insert("note".into(), json!(note));
        self.summary.insert("page_calls".into(), json!(self.page_calls()));
        let _ = std::fs::write(self.art.join("summary.json"), serde_json::to_string_pretty(&self.summary).unwrap_or_default());
        if !ok && !self.misses.is_empty() {
            // every page wait that ran out, when, and where the host's log stood
            let from = self.misses.len().saturating_sub(20);
            println!("waits that ran out:\n  {}", self.misses[from..].join("\n  "));
        }
        if !ok && self.log.exists() {
            // the run's own log: a CI run keeps only what is printed
            let text = read_lossy(&self.log);
            let lines: Vec<&str> = text.lines().collect();
            println!("host.log (tail):\n{}", lines[lines.len().saturating_sub(40)..].join("\n"));
        }
        println!("artifacts: {}", self.art.display());
        Outcome::of(ok, note)
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        if let Some(mut w) = self.warm.take() {
            w.terminate(); // a probe that dies before its page() leaves no Chrome
        }
        // the `Proc` kills its group as it drops
    }
}

// ── page helpers ─────────────────────────────────────────────────────────────
/// Double-click empty canvas at (x, y) and type into the action popup.
///
/// # Errors
/// As [`Page::cdp`].
pub async fn spot(pg: &Page, x: f64, y: f64, text: &str) -> crate::Result<()> {
    for c in [1, 2] {
        pg.mouse("mousePressed", x, y, c, 0).await?;
        pg.mouse("mouseReleased", x, y, c, 0).await?;
    }
    pg.until("!!document.querySelector('.action-popup input')", 10.0).await?;
    pg.cdp("Input.insertText", json!({"text": text})).await?;
    // the popup's input holds the text: Enter goes in after it, not after a beat
    pg.until(&format!("document.querySelector('.action-popup input')?.value === {}", serde_json::to_string(text)?), 5.0).await?;
    pg.cdp("Input.dispatchKeyEvent", json!({"type": "keyDown", "key": "Enter", "code": "Enter", "windowsVirtualKeyCode": 13})).await?;
    Ok(())
}

/// Place a FILE TREE cell (a `files_view.ts` cell) at empty canvas (x, y) — nothing floats:
/// it is a cell from the double-click. Returns the cell's id once the project's folder is
/// listed (`.fantastic` shows), else `None`.
///
/// # Errors
/// As [`Page::cdp`].
pub async fn open_tree(pg: &Page, x: f64, y: f64) -> crate::Result<Option<String>> {
    let frames = "[...document.querySelectorAll('.agent-frame')].filter(f=>f.querySelector('.files-view'))";
    let before = pg.js(&format!("{frames}.length")).await?.as_i64().unwrap_or(0);
    spot(pg, x, y, "file tree").await?;
    if !pg.until(&format!("{frames}.length > {before}"), 10.0).await? {
        return Ok(None);
    }
    // its root is listed from the host (async): ready once `.fantastic` shows
    if !pg.until("!!document.querySelector('.files-view .ft-row[data-path=\".fantastic\"]')", 15.0).await? {
        return Ok(None);
    }
    Ok(pg.js(&format!("{frames}.pop().dataset.id")).await?.as_str().map(str::to_string))
}

// THE CHAT is the html view its agent's `reflect` returns, drawn in the cell's panel
// iframe (`fantastic-ai-core/src/chat_view.html`): the dialog `#dialog` (a bubble is
// `.who.user > .msg` or `.who.assistant > .msg`, a tool-call run `details.tools`, an
// inquiry `.inq`), the input `#text`, `#send`, and the header state `#state`
// (`data-state`, `data-phase`, `data-reason`; its text is the label, hidden while idle).
// `cell` is the chat's frame by order on the page. The panel is SANDBOXED (null origin),
// so the page cannot look inside it: the chat is read and driven through CDP, in the frame
// itself (`dev_surface::frame_eval`).
/// `expr` (JS; `d` is the chat's document) evaluated inside chat cell #cell's panel;
/// `Null` when that chat has not drawn.
///
/// # Errors
/// As [`frame_eval`].
pub async fn chat_eval(pg: &Page, expr: &str, cell: usize) -> crate::Result<Value> {
    let wrapped = format!("(()=>{{const d=document; if(!d.getElementById('dialog')) return null; return {{v:({expr})}};}})()");
    let hits: Vec<Value> = frame_eval(pg, &wrapped, None).await?.into_iter().filter(Value::is_object).collect();
    Ok(hits.get(cell).map_or(Value::Null, |h| h["v"].clone()))
}

/// Until chat cell #cell has drawn its dialog, at most `secs`.
///
/// # Errors
/// As [`chat_eval`].
pub async fn chat_drawn(pg: &Page, secs: f64, cell: usize) -> crate::Result<bool> {
    let end = Instant::now() + Duration::from_secs_f64(secs);
    while Instant::now() < end {
        if crate::value::truthy(&chat_eval(pg, "true", cell).await?) {
            return Ok(true);
        }
        // NO EVENT: the chat draws its dialog inside a panel frame, which marks nothing
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    Ok(false)
}

/// Send a message in chat cell #cell: type into its input and press Send.
///
/// # Errors
/// As [`chat_eval`].
pub async fn say(pg: &Page, text: &str, cell: usize) -> crate::Result<()> {
    chat_eval(
        pg,
        &format!(
            "(()=>{{const i=d.getElementById('text'); i.value={}; i.dispatchEvent(new Event('input',{{bubbles:true}})); d.getElementById('send').click(); return true;}})()",
            serde_json::to_string(text)?
        ),
        cell,
    )
    .await?;
    Ok(())
}

/// Until chat cell #cell's chain is OVER — its header state says idle with a reason that
/// names no work still awaited — or, when that never arrives, until it has answered in
/// words and gone QUIET `quiet` s.
///
/// # Errors
/// As [`chat_eval`].
pub async fn wait_quiet(pg: &Page, total: f64, quiet: f64, cell: usize) -> crate::Result<bool> {
    let deadline = Instant::now() + Duration::from_secs_f64(total);
    let (mut last_n, mut since) = (-1_i64, Instant::now());
    let mut seen_live = false;
    let mut ended: Option<Instant> = None;
    let look = "({n: d.querySelectorAll('#dialog .msg').length, said: [...d.querySelectorAll('#dialog .who.assistant .msg')].some(m=>m.textContent.trim()), phase: d.getElementById('state')?.dataset.phase || '', reason: d.getElementById('state')?.dataset.reason || ''})";
    while Instant::now() < deadline {
        let got = chat_eval(pg, look, cell).await?;
        let n = got["n"].as_i64().unwrap_or(0);
        let said = got["said"].as_bool().unwrap_or(false);
        let phase = got["phase"].as_str().unwrap_or("");
        let reason = got["reason"].as_str().unwrap_or("");
        let thinking = ["thinking", "streaming", "tool_calling"].contains(&phase);
        if thinking {
            seen_live = true;
        }
        if seen_live && said && !thinking && !reason.is_empty() {
            let at = *ended.get_or_insert_with(Instant::now);
            if at.elapsed().as_secs_f64() >= ENDED_HOLD_S {
                return Ok(true);
            }
        } else {
            ended = None;
        }
        if n != last_n || thinking {
            last_n = n;
            since = Instant::now();
        } else if said && since.elapsed().as_secs_f64() >= quiet {
            return Ok(true);
        }
        // NO EVENT: going QUIET is the absence of one, measured on this grain
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    Ok(false)
}

/// The AI's last WORDS: its last assistant message with text, skipping one that is only
/// call markup (a malformed call shows as text but is no answer).
///
/// # Errors
/// As [`chat_eval`].
pub async fn answer(pg: &Page, cell: usize) -> crate::Result<String> {
    let v = chat_eval(
        pg,
        "(()=>{const m=[...d.querySelectorAll('#dialog .who.assistant .msg')].filter(x=>{const t=x.textContent.trim(); return t && !/^(<?\\/?call\\b[^>]*>\\s*)+$/.test(t);}); return m.length ? m[m.length-1].textContent : '';})()",
        cell,
    )
    .await?;
    Ok(v.as_str().unwrap_or("").to_string())
}

/// What chat cell #cell shows: its person and agent bubbles (text), its tool-call runs
/// (title and verbs), its inquiry cards (question, option labels, answered) and the header's state.
///
/// # Errors
/// As [`chat_eval`].
pub async fn chat_rows(pg: &Page, cell: usize) -> crate::Result<Value> {
    let v = chat_eval(
        pg,
        r#"(()=>({
      user: [...d.querySelectorAll('#dialog .who.user .msg')].map(m=>m.textContent),
      agent: [...d.querySelectorAll('#dialog .who.assistant .msg')].map(m=>m.textContent),
      code: [...d.querySelectorAll('#dialog .who.assistant .msg code')].map(m=>m.textContent),
      tools: [...d.querySelectorAll('#dialog details.tools')].map(g=>({n:g.querySelector('.n')?.textContent||'', verbs:g.querySelector('.verbs')?.textContent||'', calls:g.querySelectorAll('.call').length})),
      inquiries: [...d.querySelectorAll('#dialog .inq')].map(q=>({q:q.querySelector('.q')?.textContent||'', options:[...q.querySelectorAll('.row > button')].map(b=>b.textContent), answered:q.classList.contains('answered'), status:q.querySelector('.st')?.textContent||''})),
      state: {badge: d.getElementById('badge')?.dataset.state||'', badge_hidden: !!d.getElementById('badge')?.hidden, pill: d.getElementById('state')?.textContent||'', pill_hidden: !!d.getElementById('state')?.hidden},
      name: d.getElementById('name')?.textContent||'',
    }))()"#,
        cell,
    )
    .await?;
    Ok(if v.is_null() { json!({}) } else { v })
}

/// Evaluate `expr` inside cell `cell_id`'s panel iframe (a trusted panel is same-origin;
/// `doc` is its document).
///
/// # Errors
/// As [`Page::cdp`].
pub async fn in_frame(pg: &Page, cell_id: &str, expr: &str) -> crate::Result<Value> {
    pg.js(&format!(
        "(()=>{{const f=document.querySelector('.agent-frame[data-id='+JSON.stringify({})+']')?.querySelector('iframe'); const doc=f?.contentDocument; if(!doc) return null; return ({expr});}})()",
        serde_json::to_string(cell_id)?
    ))
    .await
}

/// `(status, body)` of a loopback GET; `(0, "")` on any failure.
pub async fn http_get(url: &str, timeout: f64) -> (u16, String) {
    let Some(rest) = url.strip_prefix("http://") else { return (0, String::new()) };
    let (hostport, path) = rest.split_once('/').map_or((rest, "/".to_string()), |(h, p)| (h, format!("/{p}")));
    let (host, port) = hostport.rsplit_once(':').map_or((hostport, "80"), |(h, p)| (h, p));
    if host != "127.0.0.1" && host != "localhost" {
        return (0, String::new());
    }
    let Ok(port) = port.parse::<u16>() else { return (0, String::new()) };
    match crate::http::request(port, "GET", &path, &[], b"", Duration::from_secs_f64(timeout)).await {
        Ok(r) => (r.status, if r.status >= 400 { String::new() } else { String::from_utf8_lossy(&r.body).into_owned() }),
        Err(_) => (0, String::new()),
    }
}

/// The verbs an AI's cell may call on the page's agents: the view's control plane.
pub const VIEW_VERBS: [&str; 11] = ["place", "move", "fit", "update", "wire", "remove", "hide", "show", "open", "terminal_renderer", "reflect"];
/// The cells' own verbs.
pub const CELL_VERBS: [&str; 4] = ["reflect", "get_html", "set_html", "emit"];
/// The backgrounds' verbs.
pub const BG_VERBS: [&str; 5] = ["set_bg", "default_bg", "clear_bg", "get_bg", "reflect"];
/// The backgrounds agent's verbs.
pub const BACKGROUNDS_VERBS: [&str; 9] = ["list", "set", "random", "none", "default", "delete", "restore_stock", "add", "rotate"];
/// The skin's read.
pub const SKIN_VERBS: [&str; 2] = ["get", "schema"];
/// The file tree's verbs.
pub const FILES_VERBS: [&str; 4] = ["select", "expand", "collapse", "reveal"];
/// The previewer's verbs.
pub const PREVIEW_VERBS: [&str; 7] = ["open", "pin", "unpin", "mode", "edit", "save", "revert"];

/// The page reach an AI of the canvas holds: what its cell's view lets it call.
#[must_use]
pub fn peer_grants(rig: &Rig) -> Value {
    let g = rig.page_guid();
    let mut all: Vec<&str> = [&CELL_VERBS[..], &VIEW_VERBS, &BACKGROUNDS_VERBS, &SKIN_VERBS, &FILES_VERBS, &PREVIEW_VERBS].concat();
    all.sort_unstable();
    all.dedup();
    let mut out = Map::new();
    out.insert(format!("{g}|view_root"), json!(VIEW_VERBS));
    out.insert(format!("{g}|skin"), json!(SKIN_VERBS));
    out.insert(format!("{g}|*"), json!(all));
    let Ok(rd) = std::fs::read_dir(rig.cells_dir()) else { return Value::Object(out) };
    let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path().join("agent.yaml")).filter(|p| p.is_file()).collect();
    files.sort();
    for f in files {
        let r = super::canvas::yaml_or_empty(&f);
        if r["handler_module"] == "background.ts" {
            out.insert(format!("{g}|{}", r["id"].as_str().unwrap_or("")), json!(BG_VERBS));
        }
    }
    Value::Object(out)
}

/// Make the canvas's AI and show it: the host spawns the AI from the saved set-up
/// (`canvas_root spawn`, with the canvas's reach), the root view places a cell that shows
/// it at (x, y) (`place {backend_id}`), and the cell draws the html chat view its
/// `reflect` returns. Returns the AI's id once the view is up.
///
/// # Errors
/// The AI was not made, the cell not placed, or the chat view never drew.
pub async fn open_chat(rig: &Rig, pg: &Page, x: i64, y: i64) -> crate::Result<String> {
    let made = host_call(rig.port, "canvas_root", json!({"type": "spawn", "peer_grants": peer_grants(rig)})).await?;
    if made.get("id").is_none() {
        return Err(format!("open_chat: the AI was not made: {made}").into());
    }
    let placed = host_call(
        rig.port,
        &format!("{}|view_root", rig.page_guid()),
        json!({"type": "place", "backend_id": made["id"], "x": x, "y": y, "width": 440, "height": 520}),
    )
    .await?;
    if placed.get("placed").is_none() {
        return Err(format!("open_chat: the cell was not placed: {placed}").into());
    }
    if !chat_drawn(pg, 30.0, 0).await? {
        return Err("open_chat: the chat view never drew".into());
    }
    Ok(made["id"].as_str().map_or_else(|| made["id"].to_string(), str::to_string))
}

/// Open the canvas's AI at (x, y) ([`open_chat`]) and send it `text`. Returns `(done, its last words)`.
///
/// # Errors
/// As [`open_chat`].
pub async fn ask(rig: &Rig, pg: &Page, x: i64, y: i64, text: &str, total: f64, quiet: f64) -> crate::Result<(bool, String)> {
    open_chat(rig, pg, x, y).await?;
    say(pg, text, 0).await?;
    let done = wait_quiet(pg, total, quiet, 0).await?;
    Ok((done, answer(pg, 0).await?))
}

/// The per-OS shell line value (a `{posix, nt}` map) as this OS's text.
#[must_use]
pub fn line_for_os(v: &Value) -> String {
    oslayer::for_os(v).as_str().unwrap_or("").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(id: &str) -> PathBuf {
        let d = oslayer::mkdtemp("e2e-unit-rig-").unwrap();
        std::fs::write(d.join("test.yaml"), format!("id: unit_rig_{id}\ngroup: canvas\nlimits: {{seconds: 30}}\n")).unwrap();
        d
    }

    #[test]
    fn a_host_is_lowercase_host_and_port() {
        assert_eq!(host_of("https://User:pw@Example.COM:8443/v1/x?y#z"), "example.com:8443");
        assert_eq!(host_of("http://h/v1"), "h");
    }

    #[test]
    fn seeded_cells_keep_geometry_in_the_layout_not_on_the_cell() {
        let d = scratch("geometry");
        let mut rig = Rig::new(&d, false).unwrap();
        rig.proj = d.join("proj");
        std::fs::create_dir_all(rig.cells_dir()).unwrap();
        rig.seed_cells(&[html_cell("a", "A", 900, 100, "<p>A</p>", 340, 240), json!({"id": "b", "handler_module": "html_agent.ts"})]).unwrap();
        let cells = rig.cells();
        assert_eq!(cells.len(), 2);
        assert!(cells.iter().all(|c| GEOMETRY.iter().all(|g| c.get(*g).is_none())), "{cells:?}");
        assert_eq!(rig.rects("canvas")["a"], json!({"x": 900, "y": 100, "width": 340, "height": 240}));
        assert!(rig.rects("canvas").get("b").is_none());
        assert_eq!(rig.pinned("mobile"), None);
        let _ = std::fs::remove_dir_all(rig.art.clone());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_tree_cell_is_closed_with_its_rect() {
        let d = scratch("treecell");
        let mut rig = Rig::new(&d, false).unwrap();
        rig.proj = d.join("proj");
        std::fs::create_dir_all(rig.cells_dir()).unwrap();
        rig.seed_cells(&[json!({"id": "tree", "handler_module": "files_view.ts", "backend_id": "sidebar", "x": 1, "y": 2}), html_cell_default("a", "A", 5, 6, "x")]).unwrap();
        assert_eq!(rig.tree_cells(), vec!["tree".to_string()]);
        rig.close_tree().unwrap();
        assert!(rig.tree_cells().is_empty());
        assert!(rig.rects("canvas").get("tree").is_none() && rig.rects("canvas").get("a").is_some());
        rig.patch_host_agent("nope", &json!({})).unwrap_err();
        let _ = std::fs::remove_dir_all(rig.art.clone());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_home_with_a_saved_setup_is_private() {
        let d = scratch("home");
        let rig = Rig::new(&d, false).unwrap();
        rig.make_home(Some(&json!({"handler_module": "vllm_backend.tools", "model": "m", "credentials": {"x": 1}})), "plug").unwrap();
        let saved: Value = serde_yaml::from_str(&std::fs::read_to_string(saved_dir(&rig.home).join("plug.yaml")).unwrap()).unwrap();
        assert_eq!(saved["model"], "m");
        assert!(saved.get("credentials").is_none());
        assert_eq!(std::fs::read_to_string(saved_dir(&rig.home).join(".preferred")).unwrap(), "plug");
        let _ = std::fs::remove_dir_all(rig.art.clone());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_log_stands_at_its_newest_row() {
        let d = oslayer::mkdtemp("e2e-unit-rig-").unwrap();
        std::fs::write(d.join("l"), "=== start\n[1] a call x\nnoise\n[2] b call y\nmore\n").unwrap();
        assert_eq!(log_at(&d.join("l")), "[2] b call y");
        assert_eq!(log_at(&d.join("none")), "");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn peer_grants_name_the_view_the_skin_and_everything_else() {
        let d = scratch("grants");
        let mut rig = Rig::new(&d, false).unwrap();
        rig.proj = d.join("proj");
        std::fs::create_dir_all(rig.proj.join(".fantastic/web/agents/canvas")).unwrap();
        std::fs::write(rig.proj.join(".fantastic/web/agents/canvas/agent.yaml"), "guid: G1\n").unwrap();
        std::fs::create_dir_all(rig.cells_dir().join("bg")).unwrap();
        std::fs::write(rig.cells_dir().join("bg/agent.yaml"), "id: bg\nhandler_module: background.ts\n").unwrap();
        let g = peer_grants(&rig);
        assert_eq!(g["G1|view_root"], json!(VIEW_VERBS));
        assert_eq!(g["G1|bg"], json!(BG_VERBS));
        let all = g["G1|*"].as_array().unwrap();
        assert!(all.iter().any(|v| v == "reveal") && all.iter().any(|v| v == "get_html") && all.iter().any(|v| v == "revert"));
        assert!(all.windows(2).all(|w| w[0].as_str() < w[1].as_str()), "sorted, unique");
        let _ = std::fs::remove_dir_all(rig.art.clone());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_typed_python_line_quotes_only_the_interpreter() {
        let t = py_typed(&["-c", "pass"]);
        assert!(t.starts_with('"') && t.ends_with("\" -c pass"), "{t}");
        let (argv, line) = py_job(&["x.py"]);
        assert_eq!(argv.len(), 2);
        assert!(line.starts_with('^') && line.ends_with("x\\.py$"), "{line}");
    }

    #[tokio::test]
    async fn only_loopback_is_fetched() {
        assert_eq!(http_get("http://example.com/x", 1.0).await, (0, String::new()));
        assert_eq!(http_get("https://127.0.0.1/x", 1.0).await.0, 0);
    }
}
