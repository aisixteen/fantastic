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
use super::canvas::{tail_of, yaml_of, yaml_or_empty, CANVAS, TREE_MODULE};
use super::dev_surface::py;
use super::host_proc::Proc;
use crate::ai::backends::{backend, Backend};
use crate::cdp::chrome::{chrome_path, launch_argv};
use crate::cdp::{attach, Chrome, Page};
use crate::oslayer::{self, make_private, private_dirs, read_lossy};
use crate::verdict::Outcome;
use regex::Regex;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

/// The backends the CLI links, and the cargo feature that links each.
pub const FEATURES: [(&str, &str); 5] = [
    ("responses_backend.tools", "responses"),
    ("openai_backend.tools", "openai"),
    ("vllm_backend.tools", "vllm"),
    ("ollama_backend.tools", "ollama"),
    ("anthropic_backend.tools", "anthropic"),
];
/// Where a run's key comes from, per provider (the plug's own environment).
pub const KEY_VARS: [(&str, &str); 3] = [
    ("vllm", "VLLM_API_KEY"),
    ("responses", "OPENAI_API_KEY"),
    ("openai", "OPENAI_API_KEY"),
];
/// The column view (a page under 768px, or col chosen) is up: its dock's host is drawn, and no cell has a frame of its own (#1099).
const COLUMN_VIEW_UP: &str = "!!document.querySelector('[data-part=\"col-dock\"]:not([hidden])')";

/// A seeded record's geometry keys: taken OFF the record and sent as the create's `meta`
/// (`{x, y, w, h}`, pixels); the canvas keeps them in its state, never on the record.
pub const GEOMETRY: [&str; 4] = ["x", "y", "w", "h"];

/// The tree cell [`Rig::init`] places when asked for one: the agent list (`agents.tools`) as a
/// cell of the main canvas, at its left edge, (x, y, w, h). The stock `sidebar` (with its `kernels`
/// and `agents`) sits under the kernel's root, out of the canvas's sight: a test's tree cell is the
/// canvas's own agent list.
pub const TREE_CELL: (&str, (i64, i64, i64, i64)) = ("tree", (0, 0, 360, 860));
/// The main canvas's folder on the host (`canvas_root`, under the root), under `.fantastic`: its children live in `agents/`.
pub const FOLDER: &str = "agents/canvas_root";
/// The blueprint's garage: a nested canvas on the main canvas.
pub const GARAGE: &str = "canvas_garage";
/// The canvas's seeded AI ([`Rig::init_with_chat`]).
pub const AI: &str = "canvas_ai";
/// A panel's bundle program helper, in the repo: copied into every seeded panel bundle.
pub const PY_HELPER: &str = "src/lib/rust/crates/bundles/fantastic-py-agent/res/fantastic_agent.py";
/// The page size `page()` opens with by default, and the one `init()`'s Chrome is launched for.
pub const DEFAULT_SIZE: (u32, u32) = (1500, 950);
/// The narrowest page that takes over the Chrome `init()` left up.
pub const REUSE_MIN_WIDTH: u32 = 800;

/// The page size a probe's Chrome page takes in `run`, from the registry's `runs:` config.
///
/// # Errors
/// `run` is driven by WebKitGTK, not Chrome.
pub fn run_viewport(
    cfg: &crate::ui_registry::Config,
    run: crate::ui_registry::Run,
) -> crate::Result<(u32, u32)> {
    match cfg.driver(run) {
        crate::ui_registry::Driver::Chrome => Ok(cfg.viewport(run)),
        crate::ui_registry::Driver::Webkitgtk => Err(format!(
            "the {} run drives WebKitGTK (crate::webdriver); this probe opens a Chrome page",
            run.name()
        )
        .into()),
    }
}

/// The `host[:port]` of a URL, lowercased — as the product's `kern/keys`.
#[must_use]
pub fn host_of(endpoint: &str) -> String {
    let rest = endpoint.rsplit("://").next().unwrap_or(endpoint);
    let first = rest.split('/').next().unwrap_or("");
    let first = first
        .split('?')
        .next()
        .unwrap_or("")
        .split('#')
        .next()
        .unwrap_or("");
    first.rsplit('@').next().unwrap_or("").to_lowercase()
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

/// The plug's record as a seeded provider holds it: without the plug's own `credentials`, the
/// run's window and effort laid over it.
fn tuned(record: &Value) -> Map<String, Value> {
    let mut rec: Map<String, Value> = record
        .as_object()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|(k, _)| k != "credentials")
        .collect();
    // the window the model has (owner: 262144 for window AND output)
    if let Some(ctx) = env("CTX").and_then(|c| c.parse::<u64>().ok()) {
        rec.entry("context_window").or_insert(json!(ctx));
    }
    // the thought: the RUN's effort (#965), when it names one; else none is sent
    if rec.get("handler_module").and_then(Value::as_str) == Some("vllm_backend.tools") {
        if let Some(e) = env("EFFORT") {
            rec.insert("effort".into(), json!(e));
        }
    }
    rec
}

/// `(ref, host, variable)` of the key the run holds for `rec`'s provider at its endpoint (the
/// variable its value is in); none when the run holds no key or the record names no endpoint.
fn key_of(rec: &Map<String, Value>) -> Option<(String, String, String)> {
    let provider = rec
        .get("handler_module")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim_end_matches("_backend.tools")
        .to_string();
    let var = KEY_VARS
        .iter()
        .find(|(p, _)| *p == provider)
        .filter(|(_, v)| env(v).is_some())
        .map(|(_, v)| (*v).to_string())?;
    let endpoint = rec
        .get("endpoint")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if endpoint.is_empty() {
        return None;
    }
    Some((
        format!("{provider}/{}", host_of(&endpoint)),
        host_of(&endpoint),
        var,
    ))
}

/// THE PAGE'S KEY STORE as its own record says, for the key the run holds for `rec`'s provider:
/// env-backed, the ref declared for the endpoint's host and read from the run's variable (the
/// key is never written to disk). None when the run holds no key for it.
#[must_use]
pub fn key_store(rec: &Map<String, Value>) -> Option<Value> {
    let (r, host, var) = key_of(rec)?;
    Some(json!({
        "id": KEY_STORE,
        "handler_module": "credential_store.tools",
        "backend": "env",
        "refs": {r: {"host": host, "env": {"api_key": var}}},
    }))
}

/// The memory store, the system block's bridge and the page's key store the canvas hands
/// to a chat it makes (the blueprint's ids).
const STORE: &str = "memory";
const PROMPT_BRIDGE: &str = "prompt_file";
const KEY_STORE: &str = "page_credentials";
/// The canvas verbs a probe's AI calls: reading the canvas, placing its cells,
/// making and deleting them.
pub const CANVAS_VERBS: [&str; 10] = [
    "reflect", "state", "move", "lock", "hide", "show", "min", "max", "create", "delete",
];

/// The lines a canvas probe's AI holds on the canvas and its work folder: the canvas verbs above
/// with the creates it allows, and the folder's bridge. None on an agent seeded beside the AI:
/// a probe names those in its own `lines`.
///
/// The creates are the cells these probes ask for: a panel (`py_agent`), a program or a terminal
/// (`exec_bridge`), a file view or the bridge its files are written through (`file_bridge`). The
/// line forces the environment of the two that have one: `PATH` and `HOME`, so no agent the
/// model makes holds the run's key (#1286).
#[must_use]
pub fn canvas_hand() -> Map<String, Value> {
    let mut m = Map::new();
    m.insert(
        CANVAS.to_string(),
        json!({"call": CANVAS_VERBS, "create": {"who": ["*"], "what": {
            "file_bridge.tools": {"*": "*"},
            "py_agent.tools": {"*": "*", "inherit_env": ["PATH", "HOME"]},
            "exec_bridge.tools": {"*": "*", "inherit_env": ["PATH", "HOME"]},
        }}}),
    );
    // the project's files as the main canvas holds them (its blueprint line): a child gets
    // no more than its parent holds
    m.insert(
        "files".to_string(),
        json!({"call": ["list", "read", "watch_path", "unwatch_path", "watch", "read_stream"]}),
    );
    m
}

/// ONE AI as the product's records hold it (the E158 pattern), made from the plug's record
/// `plug` (its provider's handler, endpoint, model, knobs): the CHAT `id` (`ai_chat.tools`,
/// `provider_id` its provider) and its PROVIDER `<id>_provider`, with every line in the
/// record itself: the memory store, the system block, the provider's
/// verbs, the provider's own key line, and `lines` (the probe's own, which win on a clash).
/// `key`: the ref of the key the provider reads from the page's store, when the run holds one.
/// Returns `(chat, provider)`.
#[must_use]
pub fn chat_pair(
    plug: &Map<String, Value>,
    id: &str,
    lines: &Map<String, Value>,
    key: Option<&str>,
) -> (Value, Value) {
    let provider_id = format!("{id}_provider");
    // the kernel suite's one split: a field the chat reads (its call form among them) is on
    // the chat, the request knobs on the provider (#632, #1149)
    let (mut provider, mut chat) = crate::ai::connect::split_record(plug, &Map::new());
    chat.insert("id".into(), json!(id));
    chat.insert("handler_module".into(), json!("ai_chat.tools"));
    chat.insert("provider_id".into(), json!(provider_id));
    chat.insert("memory_store_id".into(), json!(STORE));
    chat.insert("file_bridge_id".into(), json!(PROMPT_BRIDGE));
    chat.insert("system_prompt_file".into(), json!("prompt.md"));
    let store = json!({"call": ["append", "read", "copy", "search"]});
    let mut can = Map::new();
    can.insert(STORE.into(), store.clone());
    can.insert(PROMPT_BRIDGE.into(), json!({"call": ["read", "watch"]}));
    can.insert(
        provider_id.clone(),
        json!({"call": ["complete", "watch", "capabilities"]}),
    );
    can.extend(lines.clone());
    chat.insert("can".into(), Value::Object(can));
    provider.insert("id".into(), json!(provider_id));
    provider.insert("memory_store_id".into(), json!(STORE));
    let mut pcan = Map::new();
    pcan.insert(STORE.into(), store);
    if let Some(r) = key {
        provider.insert("credentials".into(), json!({"store": KEY_STORE, "ref": r}));
        pcan.insert(KEY_STORE.into(), json!({"call": ["get"]}));
    }
    provider.insert("can".into(), Value::Object(pcan));
    (Value::Object(chat), Value::Object(provider))
}

/// Where a seeded AI's provider sits: under its chat; one that reads a key from the page's store
/// sits in the garage, as the product makes it: the garage holds the line on `page_credentials`
/// that caps the provider's key line, and the chat holds none.
fn provider_home(provider: &Value) -> String {
    if provider.get("credentials").is_some() {
        format!("{FOLDER}/agents/{GARAGE}")
    } else {
        format!("{FOLDER}/agents/{AI}")
    }
}

/// A provider that is never asked (nothing listens at its endpoint), every count named so
/// nothing is read from it: the plug of a chat a probe needs only as a cell.
#[must_use]
pub fn idle_plug() -> Value {
    json!({"handler_module": "vllm_backend.tools", "endpoint": "http://127.0.0.1:9", "model": "none",
        "context_window": 32768, "max_tokens": 4096, "kv_slots": 4, "kv_overflow": "evict"})
}

/// Chats as records, for [`Rig::init`]: per `(id, [x, y, w, h])` the chat's cell ([`chat_pair`]
/// on `plug`, no line of the probe's own, no key) placed there, and its provider beneath it as
/// a host agent.
#[must_use]
pub fn chat_cells(plug: &Value, chats: &[(&str, [i64; 4])]) -> (Vec<Value>, Vec<(String, Value)>) {
    let plug = plug.as_object().cloned().unwrap_or_default();
    let (mut cells, mut agents) = (Vec::new(), Vec::new());
    for (id, at) in chats {
        let (mut chat, provider) = chat_pair(&plug, id, &Map::new(), None);
        for (k, v) in GEOMETRY.iter().zip(at) {
            chat[*k] = json!(v);
        }
        cells.push(chat);
        agents.push((format!("{FOLDER}/agents/{id}"), provider));
    }
    (cells, agents)
}

/// `(argv, its exact allowed line)` for a job that runs the interpreter on `args`.
#[must_use]
pub fn py_job(args: &[&str]) -> (Vec<String>, String) {
    let mut argv = vec![py()];
    argv.extend(args.iter().map(|a| (*a).to_string()));
    let line = format!(
        "^{}$",
        super::dev_surface::re_escape(&super::dev_surface::shlex_join(&argv))
    );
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
    text.lines()
        .rev()
        .find(|l| l.starts_with('['))
        .map(|l| l.chars().take(80).collect())
        .unwrap_or_default()
}

/// The `[n] <agent> call <verb>` rows of `log` whose receiver is `agent`, each without its `[n] `.
#[must_use]
pub fn calls_to(log: &str, agent: &str) -> Vec<String> {
    let re = Regex::new(&format!(r"^\[\d+\] {} call \S+", regex::escape(agent)))
        .expect("a valid pattern");
    log.lines()
        .filter(|l| re.is_match(l))
        .map(|l| l.split_once(' ').map_or(String::new(), |x| x.1.to_string()))
        .collect()
}

/// A seeded record split for `create_agent`: the record without [`GEOMETRY`], and its
/// `meta` `{x, y, w, h}` when it named any of them (a missing side is left out: the
/// canvas fills it). No geometry = no `meta` (the canvas picks free space).
#[must_use]
pub fn split_place(rec: &Value) -> (Map<String, Value>, Option<Value>) {
    let mut out = rec.as_object().cloned().unwrap_or_default();
    let mut meta = Map::new();
    for k in GEOMETRY {
        if let Some(v) = out.shift_remove(k) {
            meta.insert(k.to_string(), v);
        }
    }
    (out, (!meta.is_empty()).then_some(Value::Object(meta)))
}

/// The py_agent settings of a seeded panel, for its program folder `folder`: the program
/// `agent.py` under the test's interpreter (`command`), its `verbs` the YAML mapping
/// `verbs_yaml` (empty = none), its `renderer` `renderer.js`, and the PATH it inherits.
///
/// # Errors
/// `verbs_yaml` is not a YAML mapping.
pub fn panel_settings(name: &str, folder: &Path, verbs_yaml: &str) -> crate::Result<Value> {
    let verbs: Value = if verbs_yaml.trim().is_empty() {
        json!({})
    } else {
        serde_yaml::from_str(verbs_yaml)?
    };
    if !verbs.is_object() {
        return Err(format!("panel {name}: verbs_yaml is no mapping").into());
    }
    Ok(json!({
        "command": py(),
        "args": ["agent.py"],
        "verbs": verbs,
        "renderer": "renderer.js",
        "folder": folder.display().to_string(),
        "inherit_env": ["PATH"],
    }))
}

/// A record with extra fields merged over.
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
    /// The main canvas's page: `http://127.0.0.1:<port>/canvas_page/file/index.html?canvas=canvas_root`.
    pub url: String,
    /// The port the host serves on: its web host's record, read at each start.
    pub port: u16,
    /// The summary written at `finish`.
    pub summary: Map<String, Value>,
    /// Every page wait that ran out, from the last closed page.
    pub misses: Vec<String>,
    /// The canvas view the browser starts with (#905: the page's own default is `fit`). A probe
    /// drawn for the free canvas keeps the stock `spatial`; the view probe sets `None` (the
    /// page's default) and chooses by the switch.
    pub view: Option<String>,
    /// The canvas names a left column (`sidebar_id`): the page draws the agents and kernels lists
    /// beside it and the view switch over it. Off: the blueprint's own page, the free canvas alone
    /// (#1366). Set before [`Rig::init`], which writes it to the canvas's record.
    pub lists: bool,
    /// The probe reads the page's semantic state through the debug page hook (#922: `Ui::state()`):
    /// [`Rig::build`] then takes the run's prebuilt debug CLI, or builds one here, even when the
    /// run gives a prebuilt `FANTASTIC_BIN` (the CI e2e run's is a release build, whose page has
    /// no hook).
    pub page_hook: bool,
}

/// Where [`Rig::build`] takes the CLI from: one the run prebuilt, or a debug build here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BinSource {
    /// the prebuilt binary at this path
    Prebuilt(PathBuf),
    /// a debug build of `fantastic-tui` in the e2e target
    DebugBuild,
}

/// The CLI a probe runs: a probe that reads the page hook needs a debug build, so it takes
/// `debug_cli` (the run's prebuilt debug CLI) and never `prebuilt`, whose profile is unknown; any
/// other takes `prebuilt`. Where the one it needs is not there, it is built here.
#[must_use]
pub fn bin_source(
    page_hook: bool,
    prebuilt: Option<PathBuf>,
    debug_cli: Option<PathBuf>,
) -> BinSource {
    let ready = if page_hook { debug_cli } else { prebuilt };
    ready.map_or(BinSource::DebugBuild, BinSource::Prebuilt)
}

impl Rig {
    /// A rig for the test in `test_dir` (its `test.yaml` is read), a fresh artifacts dir.
    ///
    /// # Errors
    /// The test.yaml is unreadable, or the artifacts dir cannot be made.
    pub fn new(test_dir: &Path, live: bool) -> crate::Result<Self> {
        Self::made(test_dir, live, "")
    }

    /// [`Rig::new`] for the pass in the page's own default view, `fit` (#905): its artifacts beside the first's, as `<id>_fit`.
    ///
    /// # Errors
    /// As [`Rig::new`].
    pub fn new_fit(test_dir: &Path, live: bool) -> crate::Result<Self> {
        let mut rig = Self::made(test_dir, live, "_fit")?;
        rig.view = None;
        Ok(rig)
    }

    /// A rig for one part of the test in `test_dir`, its artifacts in `<id>_<name>` (a test that
    /// runs several kernels one after another, as a scenario probe does, keeps each one's logs).
    ///
    /// # Errors
    /// As [`Rig::new`].
    pub fn new_as(test_dir: &Path, live: bool, name: &str) -> crate::Result<Self> {
        Self::made(test_dir, live, &format!("_{name}"))
    }

    fn made(test_dir: &Path, live: bool, suffix: &str) -> crate::Result<Self> {
        let spec: Value =
            serde_yaml::from_str(&std::fs::read_to_string(test_dir.join("test.yaml"))?)?;
        let id = spec["id"]
            .as_str()
            .ok_or("test.yaml has no id")?
            .to_string();
        let stamp = env("CANVAS_E2E_STAMP").unwrap_or_else(oslayer::stamp);
        let art = crate::repo_root()
            .join("src")
            .join("tui")
            .join("e2e")
            .join("runs")
            .join(stamp)
            .join(format!("{id}{suffix}"));
        if art.exists() {
            std::fs::remove_dir_all(&art)?;
        }
        std::fs::create_dir_all(&art)?;
        let proj = art.join("proj");
        std::fs::create_dir(&proj)?;
        let limits = spec
            .get("limits")
            .filter(|v| !v.is_null())
            .cloned()
            .unwrap_or_else(|| json!({}));
        Ok(Self {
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
            port: 0,
            summary: Map::from_iter([("id".to_string(), json!(id))]),
            misses: Vec::new(),
            view: Some("spatial".to_string()),
            lists: false,
            page_hook: false,
        })
    }

    // ── the model plug (live tests) ─────────────────────────────────────────
    /// The plug's blockers, or `None` when it can run on this CLI.
    pub fn plug_or_refusal(&mut self) -> crate::Result<Option<String>> {
        let b = backend(None)?;
        let why = if !b.blockers().is_empty() {
            Some(format!("the plug cannot run: {}", b.blockers().join("; ")))
        } else if !FEATURES.iter().any(|(m, _)| *m == b.handler_module) {
            Some(format!(
                "the CLI links no {} — it links {}",
                b.handler_module,
                FEATURES
                    .iter()
                    .map(|(m, _)| *m)
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
        } else {
            None
        };
        self.plug = Some(b);
        Ok(why)
    }

    /// The plug's record fields for `create_agent` (no agent id, no overrides).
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
        let src = match bin_source(
            self.page_hook,
            builds::prebuilt("FANTASTIC_BIN"),
            builds::prebuilt_debug(),
        ) {
            BinSource::Prebuilt(p) => p,
            BinSource::DebugBuild => {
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

    /// A throwaway FANTASTIC_HOME, owner-only.
    ///
    /// # Errors
    /// A folder cannot be made.
    pub fn make_home(&self) -> crate::Result<()> {
        private_dirs(&self.home)?;
        make_private(&self.home)?;
        Ok(())
    }

    // ── the host ──────────────────────────────────────────────────────────
    /// The host's environment: this process's, with a throwaway `FANTASTIC_HOME`.
    #[must_use]
    pub fn env(&self) -> Vec<(String, String)> {
        vec![(
            "FANTASTIC_HOME".to_string(),
            self.home.to_string_lossy().into_owned(),
        )]
    }

    /// Start `fantastic canvas`, waiting for its url and its send channel. No port is named: the
    /// first boot's web host binds one the OS picks and records it, and a later start serves on
    /// the recorded one.
    ///
    /// # Errors
    /// The host exited, or never announced the canvas or opened its channel.
    pub async fn start(&mut self) -> crate::Result<()> {
        self.host = Some(self.launch(&["canvas".to_string()]).await?);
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
            let mut f = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.log)?;
            writeln!(f, "\n=== start {}", super::dev_surface::shlex_join(args))?;
        }
        let out = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log)?;
        let err = out.try_clone()?;
        let mut cmd = tokio::process::Command::new(&self.binary);
        cmd.args(args)
            .current_dir(&self.proj)
            .envs(self.env())
            .stdin(Stdio::null())
            .stdout(out)
            .stderr(err);
        // guarded from the spawn: an error, a cancel or no announcement kills the group
        let mut host = Proc::spawn(&mut cmd)?;
        let announce = Regex::new(r"(?m)^fantastic: the canvas: (\S+)")?;
        // the host log's own file events end the wait; the host's exit ends it too
        let said = {
            let log = self.log.clone();
            let mut seen = None;
            let look = || {
                let text = read_lossy(&log);
                let run = text.rsplit("=== start").next().unwrap_or("");
                seen = announce.captures(run).map(|m| m[1].to_string());
                seen.is_some()
            };
            tokio::select! {
                _ = crate::fswatch::until(&self.log, look, 120.0) => {}
                code = host.exit() => {
                    return Err(format!("the host exited {code}: {}", tail_of(&read_lossy(&self.log), 800)).into());
                }
            }
            seen
        };
        if said.is_none() {
            return Err("the host never announced the canvas".into());
        }
        // what the host really serves on: the port its web host bound and wrote to its record
        let web = self.state().join("agents").join("web");
        let rec = web.join("agent.yaml");
        self.port = crate::host::bound_port(
            &web,
            || crate::host::recorded_port(&rec),
            host.exit(),
            &self.log,
        )
        .await?;
        self.url = self.url_of(CANVAS);
        // the URL is printed before the kernel's send channel opens: wait for it
        let state = self.proj.join(".fantastic");
        // the MCP channel is a socket the host binds in this user's channel folder once it
        // listens: its creation there is the event
        let folder = crate::mcp::session::channel_watch(&state)?;
        let opened = tokio::select! {
            ok = crate::fswatch::until(&folder, || crate::mcp::session::channel(&state, "mcp.sock").exists(), 120.0) => ok,
            code = host.exit() => {
                return Err(format!("the host exited {code}: {}", tail_of(&read_lossy(&self.log), 800)).into());
            }
        };
        if opened {
            return Ok(host);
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
        let Some(mut host) = self.host.take() else {
            return;
        };
        host.stop().await;
    }

    /// Place host agents INSIDE the main canvas: the page and the sidebar see only what the
    /// canvas holds, so a test that draws `files` (or any other agent of the user tree) in
    /// its tree has it moved under `canvas_root`, host stopped, and the host started again.
    /// An agent already there stays.
    ///
    /// # Errors
    /// No such record on disk, or a folder cannot be moved.
    pub async fn adopt(&mut self, ids: &[&str]) -> crate::Result<()> {
        self.stop().await;
        let home = self.state().join(FOLDER).join("agents");
        std::fs::create_dir_all(&home)?;
        for id in ids {
            let to = home.join(id);
            if to.join("agent.yaml").is_file() {
                continue;
            }
            let Some(from) = self
                .host_files(id)
                .into_iter()
                .next()
                .and_then(|f| f.parent().map(Path::to_path_buf))
            else {
                return Err(format!("no host record {id} to place in the canvas").into());
            };
            std::fs::rename(&from, &to)?;
        }
        self.start().await
    }

    /// The page of canvas `canvas` (one canvas per tab, opened by URL).
    #[must_use]
    pub fn url_of(&self, canvas: &str) -> String {
        format!(
            "http://127.0.0.1:{}/canvas_page/file/index.html?canvas={canvas}",
            self.port
        )
    }

    /// The state folder (`<proj>/.fantastic`): the operator's channel and the records.
    #[must_use]
    pub fn state(&self) -> PathBuf {
        self.proj.join(".fantastic")
    }

    /// A fresh project, then SEEDED: first boot (inits the dir), the tree cell closed
    /// (its record removed) unless `tree`, and with `tree` seeded when the canvas has none (the blueprint seeds
    /// no sidebar: a view that needs the tree makes it a cell, [`TREE_CELL`]); then —
    /// when there are any — each of `cells` (a child of the main canvas, its
    /// [`GEOMETRY`] left out) and the `host_agents` written to disk with the
    /// host stopped, and a second boot (the canvas places them in free space). A seed's
    /// `can` lines are records, as the blueprint's are: no leg hands them out (a file
    /// view's line on `files`). Each cell that named a [`GEOMETRY`] is then moved there
    /// as the page moves a frame (the canvas's `move`). Last, one page load
    /// ([`Rig::touch`]) leaves a Chrome up for [`Rig::page`].
    ///
    /// # Errors
    /// The host or the page failed, or a seed could not be written or moved.
    pub async fn init(
        &mut self,
        cells: &[Value],
        host_agents: &[(String, Value)],
        tree: bool,
    ) -> crate::Result<()> {
        self.start().await?;
        self.hide_garage().await?;
        let trees = self.tree_cells();
        let mut cells = cells.to_vec();
        if tree && trees.is_empty() {
            let (x, y, w, h) = TREE_CELL.1;
            cells.insert(0, json!({"id": TREE_CELL.0, "handler_module": TREE_MODULE, "x": x, "y": y, "w": w, "h": h}));
        }
        let closing = if tree { Vec::new() } else { trees };
        if self.lists || !cells.is_empty() || !host_agents.is_empty() || !closing.is_empty() {
            self.stop().await;
            if self.lists {
                self.patch_host_agent(CANVAS, &json!({"sidebar_id": "sidebar"}))?;
            }
            for id in &closing {
                if let Some(d) = self
                    .host_files(id)
                    .into_iter()
                    .next()
                    .and_then(|f| f.parent().map(Path::to_path_buf))
                {
                    std::fs::remove_dir_all(d)?;
                }
            }
            for c in &cells {
                let (fields, _) = split_place(c);
                self.seed_host_agent(FOLDER, &Value::Object(fields))?;
            }
            for (parent, rec) in host_agents {
                self.seed_host_agent(parent, rec)?;
            }
            self.start().await?;
            for c in &cells {
                if let (fields, Some(meta)) = split_place(c) {
                    let id = fields
                        .get("id")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    self.move_cell(CANVAS, &id, &meta).await?;
                }
            }
        }
        self.touch().await
    }

    /// [`Rig::init`] with the canvas's AI SEEDED (the E158 pattern): its chat [`AI`] and the
    /// provider beneath it are record files with every line in the record ([`chat_pair`]:
    /// the canvas's hand ([`canvas_hand`]) and `lines`, the probe's own, on top), the chat's
    /// cell at (x, y), 440 x 520; the AI a probe hands an exec is seeded with the line on it.
    /// When the run holds a key for the plug, the page's key store is seeded too
    /// ([`key_store`]).
    ///
    /// # Errors
    /// As [`Rig::init`].
    ///
    /// # Panics
    /// When no plug was asked for.
    pub async fn init_with_chat(
        &mut self,
        at: (i64, i64),
        lines: &Value,
        cells: &[Value],
        host_agents: &[(String, Value)],
    ) -> crate::Result<()> {
        let (mut cells, mut agents) = (cells.to_vec(), host_agents.to_vec());
        let (chat, provider) = self.seeded_chat(at, lines);
        cells.push(chat);
        agents.push((provider_home(&provider), provider));
        if let Some(store) = key_store(&tuned(&self.plug_record())) {
            agents.push((String::new(), store));
        }
        self.init(&cells, &agents, false).await
    }

    /// The seeded AI's chat cell (placed at `at`) and provider record ([`Rig::init_with_chat`]).
    ///
    /// # Panics
    /// When no plug was asked for.
    #[must_use]
    pub fn seeded_chat(&self, at: (i64, i64), lines: &Value) -> (Value, Value) {
        let plug = tuned(&self.plug_record());
        let key = key_of(&plug).map(|k| k.0);
        let mut hand = canvas_hand();
        hand.extend(lines.as_object().cloned().unwrap_or_default());
        let (mut chat, provider) = chat_pair(&plug, AI, &hand, key.as_deref());
        for (k, v) in [("x", at.0), ("y", at.1), ("w", 440), ("h", 520)] {
            chat[k] = json!(v);
        }
        (chat, provider)
    }

    /// One page load on the main canvas, until it shows a frame for every child the canvas
    /// has on disk (in the page's own default, fit, the first one alone); the Chrome stays up
    /// (self.warm): `page()` takes it over, so a test launches ONE Chrome.
    ///
    /// # Errors
    /// Chrome failed, or the frames never showed (the page's DOM and errors are kept).
    pub async fn touch(&mut self) -> crate::Result<()> {
        // a hidden garage draws no frame ([`Rig::hide_garage`])
        let children = self
            .children(CANVAS)
            .iter()
            .filter(|c| c["id"] != GARAGE)
            .count();
        // the page's own default with lists (fit, no view remembered) draws the first agent alone
        let want = if self.view.is_none() && self.lists {
            children.min(1)
        } else {
            children
        };
        let mut chrome = self.launch_chrome(DEFAULT_SIZE.0, DEFAULT_SIZE.1, &[])?;
        let pg = self
            .session(&mut chrome, DEFAULT_SIZE.0, DEFAULT_SIZE.1, false)
            .await?;
        if !pg
            .until(
                &format!("document.querySelectorAll('.agent-frame').length >= {want}"),
                30.0,
            )
            .await?
        {
            std::fs::write(
                self.art.join("touch_page_errors.json"),
                serde_json::to_string_pretty(&pg.logs())?,
            )?;
            std::fs::write(
                self.art.join("touch_page.html"),
                pg.js("document.documentElement.outerHTML")
                    .await?
                    .as_str()
                    .unwrap_or(""),
            )?;
            let shown = pg
                .js("document.querySelectorAll('.agent-frame').length")
                .await?;
            pg.close().await;
            chrome.stop().await;
            return Err(format!(
                "the page shows {shown} frames, want {want} (the canvas's children)"
            )
            .into());
        }
        // a test may stop the host next: this tab must not sit on a dead canvas, retrying
        pg.cdp("Page.navigate", json!({"url": "about:blank"}))
            .await?;
        pg.close().await;
        self.warm = Some(chrome);
        Ok(())
    }

    // ── the page ───────────────────────────────────────────────────────────
    // a test's agents are seeded as records ([`Rig::seed`], [`Rig::place`]) and driven
    // through the page ([`Rig::cell_call`], [`Rig::page_call`]), as the person drives them

    /// A cell's own page route on the main canvas: the call its renderer makes
    /// ([`Rig::page_call`] on [`CANVAS`]), its answer (a refusal is data).
    ///
    /// # Errors
    /// As [`Rig::page_call`].
    pub async fn cell_call(&self, id: &str, payload: Value) -> crate::Result<Value> {
        self.page_call(CANVAS, id, payload).await
    }

    /// A call the page of `canvas` makes (`{type: call, target, payload}`, the payload the
    /// target's own verb), judged as the page's leg; the settle's data (a refusal is data).
    ///
    /// # Errors
    /// The socket refused, or no answer in 30 s.
    pub async fn page_call(
        &self,
        canvas: &str,
        target: &str,
        payload: Value,
    ) -> crate::Result<Value> {
        super::canvas::page_call(self.port, canvas, target, payload, 30.0).await
    }

    /// Move cell `id` of `canvas` to `meta` (`{x, y, w, h}`), as the page moves a frame
    /// (the canvas's `move`).
    ///
    /// # Errors
    /// The move was refused.
    pub async fn move_cell(&self, canvas: &str, id: &str, meta: &Value) -> crate::Result<Value> {
        let mut p = json!({"type": "move", "id": id});
        for k in GEOMETRY {
            p[k] = meta.get(k).cloned().unwrap_or(json!(0));
        }
        let r = self.page_call(canvas, canvas, p).await?;
        if r.get("error").is_some() {
            return Err(format!("{canvas} move {id}: {r}").into());
        }
        Ok(r)
    }

    /// Seed `rec` as a child of `canvas` at (x, y), w x h: its record written with the
    /// host stopped, loaded at the next boot (the operator's, at load), then moved
    /// there as the page moves a frame.
    ///
    /// # Errors
    /// A file cannot be written, the host did not come back, or the move was refused.
    #[allow(clippy::too_many_arguments)]
    pub async fn place(
        &mut self,
        canvas: &str,
        rec: &Value,
        x: i64,
        y: i64,
        w: i64,
        h: i64,
    ) -> crate::Result<Value> {
        let (fields, _) = split_place(rec);
        self.create_under(
            canvas,
            fields,
            Some(json!({"x": x, "y": y, "w": w, "h": h})),
        )
        .await
    }

    /// Seed a record as a child of `canvas`: its [`GEOMETRY`] keys become its place; with
    /// none the canvas picks free space at its default size.
    ///
    /// # Errors
    /// As [`Rig::place`].
    pub async fn seed(&mut self, canvas: &str, rec: &Value) -> crate::Result<Value> {
        let (fields, meta) = split_place(rec);
        self.create_under(canvas, fields, meta).await
    }

    async fn create_under(
        &mut self,
        canvas: &str,
        mut fields: Map<String, Value>,
        meta: Option<Value>,
    ) -> crate::Result<Value> {
        fields.shift_remove("parent_id");
        let id = fields
            .get("id")
            .and_then(Value::as_str)
            .ok_or("a seeded agent names its id")?
            .to_string();
        let folder = self.folder_of(canvas)?;
        self.stop().await;
        self.seed_host_agent(&folder, &Value::Object(fields))?;
        self.start().await?;
        if let Some(m) = meta {
            let watch = crate::fswatch::Watch::tree(&self.state());
            self.move_cell(canvas, &id, &m).await?;
            self.held(canvas, &id, &m, &watch).await?;
        }
        Ok(json!({"id": id}))
    }

    /// Wait until the canvas's SAVED state (its `canvas` blob in `memory.db`) holds cell `id` at
    /// `meta`'s place. `move` answers when the kernel has taken the new place; the canvas applies and
    /// saves it as it follows that event, a moment later, and its `state` verb reads the document in
    /// RAM: a host stopped before the save boots with the cell in free space. The state tree is
    /// watched (the store's writes land in it) and each change wakes a read; 10 s is the guard.
    async fn held(
        &self,
        canvas: &str,
        id: &str,
        meta: &Value,
        watch: &crate::fswatch::Watch,
    ) -> crate::Result<()> {
        let mut want = [0.0_f64; 4];
        for (i, k) in GEOMETRY.iter().enumerate() {
            want[i] = meta
                .get(*k)
                .and_then(Value::as_f64)
                .ok_or_else(|| format!("{canvas}: cell {id}: the place {meta} names no `{k}`"))?;
        }
        let end = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            if self.saved_place(canvas, id) == Some(want) {
                return Ok(());
            }
            let left = end.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() || tokio::time::timeout(left, watch.event()).await.is_err() {
                return Err(format!("{canvas}: cell {id} was never saved at {meta}").into());
            }
        }
    }

    /// Cell `id`'s `[x, y, w, h]` as canvas `canvas` last SAVED it (the `canvas` blob of its owner row
    /// in the sqlite store `memory.db`); `None` while the store, the blob or the cell is not there yet.
    fn saved_place(&self, canvas: &str, id: &str) -> Option<[f64; 4]> {
        let db = rusqlite::Connection::open_with_flags(
            self.state().join("memory.db"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .ok()?;
        let mut q = db
            .prepare("SELECT owner, data FROM blobs WHERE ref = 'canvas'")
            .ok()?;
        let rows: Vec<(String, Vec<u8>)> = q
            .query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
            })
            .ok()?
            .flatten()
            .collect();
        let tail = format!("|{canvas}");
        let (_, data) = rows.into_iter().find(|(owner, _)| owner.ends_with(&tail))?;
        let doc: Value = serde_json::from_slice(&data).ok()?;
        let p = &doc["cells"][id];
        Some([
            p["x"].as_f64()?,
            p["y"].as_f64()?,
            p["w"].as_f64()?,
            p["h"].as_f64()?,
        ])
    }

    /// The state-relative folder of agent `id`'s record (the main canvas: [`FOLDER`]).
    fn folder_of(&self, id: &str) -> crate::Result<String> {
        if id == CANVAS {
            return Ok(FOLDER.to_string());
        }
        let f = self
            .host_files(id)
            .into_iter()
            .next()
            .ok_or_else(|| format!("no record {id} on disk"))?;
        let dir = f.parent().ok_or("a record sits in a folder")?;
        Ok(dir
            .strip_prefix(self.state())?
            .to_string_lossy()
            .into_owned())
    }

    /// Remove child `id` (its frame goes with it): its record folder removed with the
    /// host stopped, then the host started again.
    ///
    /// # Errors
    /// No such record, a folder cannot be removed, or the host did not come back.
    pub async fn remove_cell(&mut self, id: &str) -> crate::Result<Value> {
        let f = self
            .host_files(id)
            .into_iter()
            .next()
            .ok_or_else(|| format!("no record {id} on disk"))?;
        self.stop().await;
        std::fs::remove_dir_all(f.parent().ok_or("a record sits in a folder")?)?;
        self.start().await?;
        Ok(json!({"deleted": true, "id": id}))
    }

    /// Start `argv` on terminal agent `id` (an exec agent placed on a canvas, see
    /// [`super::term_probe::term_cell`]): its page route `start` on an 80 x 24 PTY, its ack.
    ///
    /// # Errors
    /// The start was refused.
    pub async fn start_term(&self, id: &str, argv: &[String]) -> crate::Result<Value> {
        let r = self
            .cell_call(id, super::term_probe::start_payload(argv, 80, 24))
            .await?;
        if r.get("error").is_some() {
            return Err(format!("{id} start: {r}").into());
        }
        Ok(r)
    }

    /// Seed a PANEL: its program folder (`renderer.js`, `agent.py`, the helper
    /// `fantastic_agent.py`; see [`Rig::panel_folder`]), then a `py_agent` agent `id` placed on
    /// the main canvas at `rect` (`[x, y, w, h]`), its display name `name`, its settings
    /// (`command`, `verbs` from `verbs_yaml`, `renderer`, `folder`) on its own record, with
    /// `web` merged into it (the lines its web handlers call with), and the two agents it goes
    /// through as its children ([`crate::pyexec::bridged`]).
    ///
    /// # Errors
    /// A file cannot be written or the create was refused.
    #[allow(clippy::too_many_arguments)]
    pub async fn panel(
        &mut self,
        id: &str,
        name: &str,
        rect: [i64; 4],
        renderer_js: &str,
        verbs_yaml: &str,
        program_py: &str,
        web: &Value,
    ) -> crate::Result<Value> {
        let rec = self.panel_record(id, name, renderer_js, verbs_yaml, program_py, web)?;
        let r = self
            .place(CANVAS, &rec, rect[0], rect[1], rect[2], rect[3])
            .await;
        // a probe that seeds many panels writes as it goes: the launcher's no-progress stop
        println!("  · panel {id} placed");
        r
    }

    /// The `py_agent` record of panel `id` (see [`Rig::panel`]), its program files written.
    ///
    /// # Errors
    /// A file cannot be written, the helper not read, or `verbs_yaml` is no mapping.
    pub fn panel_record(
        &self,
        id: &str,
        name: &str,
        renderer_js: &str,
        verbs_yaml: &str,
        program_py: &str,
        web: &Value,
    ) -> crate::Result<Value> {
        let d = self.panel_folder(name);
        std::fs::create_dir_all(&d)?;
        let helper = std::fs::read_to_string(crate::repo_root().join(PY_HELPER))?;
        for (f, text) in [
            ("fantastic_agent.py", helper),
            ("agent.py", program_py.to_string()),
            ("renderer.js", renderer_js.to_string()),
        ] {
            let p = d.join(f);
            if std::fs::read_to_string(&p).ok().as_deref() != Some(text.as_str()) {
                std::fs::write(&p, text)?;
            }
        }
        let rec = with(
            json!({"id": id, "handler_module": "py_agent.tools", "display_name": name}),
            panel_settings(name, &d, verbs_yaml)?,
        );
        // its two bridges with it: the exec agent runs the program in the panel's folder,
        // the file agent serves `panels/`
        Ok(crate::pyexec::bridged(
            with(rec, web.clone()),
            id,
            &format!("panels/{name}"),
            "panels",
            name,
        ))
    }

    /// The program folder of panel `name` (see [`Rig::panel`]): where its files are written.
    #[must_use]
    pub fn panel_folder(&self, name: &str) -> PathBuf {
        self.proj.join("panels").join(name)
    }

    // ── the canvas's own verbs (what the page calls) ─────────────────────
    /// The canvas's state: `{canvas, display_name, cells: [{id, display_name,
    /// handler_module, has_renderer, delete_lock, place: {x, y, w, h, hidden, min, max,
    /// }}], order, terminal_renderer}`.
    ///
    /// # Errors
    /// As [`Rig::page_call`].
    pub async fn canvas_state(&self, canvas: &str) -> crate::Result<Value> {
        self.page_call(canvas, canvas, json!({"type": "state"}))
            .await
    }

    /// Where the canvas's children sit: id → its `place` `{x, y, w, h, hidden, min, max}`.
    ///
    /// # Errors
    /// As [`Rig::canvas_state`].
    pub async fn rects(&self, canvas: &str) -> crate::Result<Map<String, Value>> {
        let st = self.canvas_state(canvas).await?;
        Ok(st["cells"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| {
                c["id"]
                    .as_str()
                    .map(|i| (i.to_string(), c["place"].clone()))
            })
            .collect())
    }

    // ── the disk: the records ───────────────────────────────────────────────
    fn agent_files(dir: &Path) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.path().join("agent.yaml"))
                    .filter(|p| p.is_file())
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    }

    /// The folder agent `canvas`'s children live in (`…/<canvas>/agents`), when it is on disk.
    #[must_use]
    pub fn children_dir(&self, canvas: &str) -> Option<PathBuf> {
        if canvas == CANVAS {
            return Some(self.state().join(FOLDER).join("agents"));
        }
        self.host_files(canvas)
            .into_iter()
            .next()
            .and_then(|f| f.parent().map(|p| p.join("agents")))
    }

    /// The children of `canvas` on disk: their records, each with its `id` (the folder's name when the record names none).
    #[must_use]
    pub fn children(&self, canvas: &str) -> Vec<Value> {
        let Some(d) = self.children_dir(canvas) else {
            return Vec::new();
        };
        Self::agent_files(&d)
            .into_iter()
            // a child deleted between the listing and the read is no longer one
            .filter_map(|f| {
                let mut r = yaml_of(&f).ok()?;
                let dir = f.parent()?.file_name()?.to_string_lossy().into_owned();
                if let Some(m) = r.as_object_mut() {
                    m.entry("id").or_insert(json!(dir));
                }
                Some(r)
            })
            .collect()
    }

    /// The main canvas's children that show the tree (the `agents` bundle's agents).
    #[must_use]
    pub fn tree_cells(&self) -> Vec<String> {
        self.children(CANVAS)
            .into_iter()
            .filter(|r| r["handler_module"] == TREE_MODULE)
            .filter_map(|r| r["id"].as_str().map(str::to_string))
            .collect()
    }

    /// Close the tree cell: each tree child of the main canvas deleted (host running).
    ///
    /// # Errors
    /// A delete was refused.
    pub async fn close_tree(&mut self) -> crate::Result<()> {
        for id in self.tree_cells() {
            self.remove_cell(&id).await?;
        }
        Ok(())
    }

    /// Hide the blueprint's garage (a nested canvas, a cell of the main canvas): the
    /// canvas's own `hide`, as the frame's control makes it, so a test's cells are the
    /// only frames it counts. Its state is the canvas's, kept across boots.
    ///
    /// # Errors
    /// The hide was refused.
    pub async fn hide_garage(&self) -> crate::Result<()> {
        if !self.children(CANVAS).iter().any(|c| c["id"] == GARAGE) {
            return Ok(());
        }
        let r = self
            .page_call(CANVAS, CANVAS, json!({"type": "hide", "id": GARAGE}))
            .await?;
        if r.get("error").is_some() {
            return Err(format!("{CANVAS} hide {GARAGE}: {r}").into());
        }
        Ok(())
    }

    /// Write a HOST agent record under `parent_path` (e.g. [`FOLDER`], the main canvas's
    /// folder), and the agents made with it (its `agents`: a panel's two bridges) as its
    /// children — loaded at the next boot.
    ///
    /// # Errors
    /// A file cannot be written.
    pub fn seed_host_agent(&self, parent_path: &str, rec: &Value) -> crate::Result<()> {
        let id = rec["id"].as_str().ok_or("a seeded agent has an id")?;
        let d = self.state().join(parent_path).join("agents").join(id);
        std::fs::create_dir_all(&d)?;
        let mut rec = rec.clone();
        let with_it = rec
            .as_object_mut()
            .and_then(|r| r.shift_remove("agents"))
            .unwrap_or_default();
        std::fs::write(d.join("agent.yaml"), serde_yaml::to_string(&rec)?)?;
        for child in with_it.as_array().into_iter().flatten() {
            self.seed_host_agent(&format!("{parent_path}/agents/{id}"), child)?;
        }
        Ok(())
    }

    fn host_files(&self, agent_id: &str) -> Vec<PathBuf> {
        oslayer::walk(&self.state())
            .into_iter()
            .filter(|f| {
                f.file_name().is_some_and(|n| n == "agent.yaml")
                    && f.parent()
                        .and_then(|p| p.file_name())
                        .is_some_and(|n| n == agent_id)
            })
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
        let mut rec = yaml_or_empty(&f);
        for (k, v) in fields.as_object().into_iter().flatten() {
            rec[k] = v.clone();
        }
        std::fs::write(&f, serde_yaml::to_string(&rec)?)?;
        Ok(())
    }

    /// The main canvas's cells: its children on disk (the tree cell's left out), each with
    /// its `place` from the canvas's state when the host answers.
    pub async fn cells(&self) -> Vec<Value> {
        let places = self.rects(CANVAS).await.unwrap_or_default();
        self.children(CANVAS)
            .into_iter()
            .filter(|r| r["handler_module"] != TREE_MODULE)
            .map(|mut r| {
                if let Some(p) = r["id"].as_str().and_then(|i| places.get(i)).cloned() {
                    r["place"] = p;
                }
                r
            })
            .collect()
    }

    /// A HOST agent's record on disk, when there is one.
    #[must_use]
    pub fn host_record(&self, agent_id: &str) -> Option<Value> {
        self.host_files(agent_id)
            .into_iter()
            .find_map(|f| yaml_of(&f).ok())
    }

    /// Where the host's log stands: its newest `[n]` line.
    #[must_use]
    pub fn log_at(&self) -> String {
        log_at(&self.log)
    }

    // ── the evidence: the host's own stream ─────────────────────────────────
    /// Every call canvas `canvas` received (`[n] <canvas> call <verb>` rows): its
    /// calls from the page, its kernel events, the operator's calls to it.
    #[must_use]
    pub fn canvas_calls(&self, canvas: &str) -> Vec<String> {
        calls_to(&read_lossy(&self.log), canvas)
    }

    // ── the browser ───────────────────────────────────────────────────────
    fn launch_chrome(&self, width: u32, height: u32, extra: &[String]) -> crate::Result<Chrome> {
        // CANVAS_HEADFUL=1: a visible Chrome on the real GPU (a load test's frame rate is
        // the GPU's, not the software rasterizer's); headless: software WebGL (SwiftShader)
        // — the terminals draw with WebGL
        let headful = std::env::var("CANVAS_HEADFUL").as_deref() == Ok("1");
        let exe = chrome_path()?;
        let mut ex = vec!["--autoplay-policy=no-user-gesture-required".to_string()];
        ex.extend(extra.iter().cloned());
        let user_data = self.art.join("chrome");
        let argv = launch_argv(&exe, headful, width, height, &user_data, &ex);
        // one log per launch: a page with its own flags relaunches into the same art dir
        let n = std::fs::read_dir(&self.art).map_or(0, |d| {
            d.flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with("chrome-"))
                .count()
        });
        Chrome::launch(argv, &self.art.join(format!("chrome-{n}.log")), &user_data)
    }

    /// Open a page of `width` x `height` on the canvas, drawn. The Chrome `init()` left up
    /// serves the FIRST page opened without extra flags, its window put at this page's size
    /// (what `--window-size` does at launch); a page with extra flags, or a phone-wide one (a
    /// headless window has a width floor, so that window must be launched at its size), closes
    /// it first (one Chrome per user-data-dir) and launches its own.
    ///
    /// # Errors
    /// Chrome or the page failed.
    pub async fn page(
        &mut self,
        width: u32,
        height: u32,
        extra: &[String],
    ) -> crate::Result<RigPage> {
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

    /// Open the page at the viewport the registry's `runs:` config gives `run` (#926): `wide`
    /// 1400 x 900, `narrow` 390 x 844 (col forced by the width). A run driven by WebKitGTK is
    /// not a Chrome page: it fails, naming that.
    ///
    /// # Errors
    /// `run` is not a Chrome run, or as [`Rig::page`].
    pub async fn run_page(
        &mut self,
        cfg: &crate::ui_registry::Config,
        run: crate::ui_registry::Run,
        extra: &[String],
    ) -> crate::Result<RigPage> {
        let (w, h) = run_viewport(cfg, run)?;
        self.page(w, h, extra).await
    }

    /// Close a page: its final DOM, its errors and (when kept) its ws log are written; its Chrome stopped.
    ///
    /// # Errors
    /// A file cannot be written.
    pub async fn close_page(&mut self, mut rp: RigPage) -> crate::Result<()> {
        let html = rp.pg.js("document.documentElement.outerHTML").await?;
        std::fs::write(self.art.join("page.html"), html.as_str().unwrap_or(""))?;
        std::fs::write(
            self.art.join("page_errors.json"),
            serde_json::to_string_pretty(&rp.pg.logs())?,
        )?;
        if let Some(l) = rp.pg.ws_log() {
            std::fs::write(self.art.join("ws_frames.log"), l.join("\n"))?;
        }
        self.misses = rp.pg.misses();
        rp.pg.close().await;
        rp.chrome.stop().await;
        Ok(())
    }

    /// One CDP session on `chrome`'s tab: the canvas open and drawn.
    async fn session(
        &self,
        chrome: &mut Chrome,
        width: u32,
        height: u32,
        resize: bool,
    ) -> crate::Result<Page> {
        let pg = attach(chrome, Duration::from_secs(30)).await?;
        let log = self.log.clone();
        pg.set_mark(move || log_at(&log));
        pg.cdp("Runtime.enable", json!({})).await?;
        pg.cdp("Page.enable", json!({})).await?;
        if resize {
            let win = pg.cdp("Browser.getWindowForTarget", json!({})).await?;
            pg.cdp(
                "Browser.setWindowBounds",
                json!({"windowId": win["windowId"], "bounds": {"width": width, "height": height}}),
            )
            .await?;
            // the window has settled at its size when the page has drawn two frames at it:
            // the page's own frame events, no beat
            pg.js("new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(() => r(true))))").await?;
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
        if let Some(view) = &self.view {
            // the browser's own memory of the choice, set before the page's first script
            // (and only when none is kept: a reload keeps what the switch chose)
            let key = format!("fantastic:canvas:{CANVAS}:view");
            let src = format!("try{{ if (localStorage.getItem({key:?}) === null) localStorage.setItem({key:?}, {view:?}) }}catch(e){{}}");
            pg.cdp(
                "Page.addScriptToEvaluateOnNewDocument",
                json!({"source": src}),
            )
            .await?;
        }
        pg.open(&self.url).await?;
        pg.until("!!document.getElementById('canvas')", 30.0)
            .await?;
        // The first state frame is laid out when every cell the canvas holds as shown has its
        // frame on the page (no new mark on the page: the host's own list of cells says which).
        let shown: Vec<String> = self
            .rects(CANVAS)
            .await?
            .into_iter()
            .filter(|(_, p)| p.get("w").is_some() && p["hidden"] != json!(true))
            .map(|(k, _)| k)
            .collect();
        // (a canvas of many cells draws the ones in view: its first frame is the mark)
        if self.view.is_none() && self.lists && !shown.is_empty() {
            // the page's own default with lists (fit): the first agent alone is drawn
            pg.until(
                &format!("{COLUMN_VIEW_UP} || !!document.querySelector('.agent-frame')"),
                15.0,
            )
            .await?;
        } else if shown.len() > 40 {
            pg.until(
                &format!("{COLUMN_VIEW_UP} || !!document.querySelector('.agent-frame')"),
                15.0,
            )
            .await?;
        } else if !shown.is_empty() {
            pg.until(&format!("{COLUMN_VIEW_UP} || {}.every((id) => !!document.querySelector('.agent-frame[data-id=' + JSON.stringify(id) + ']'))", json!(shown)), 15.0).await?;
        }
        Ok(pg)
    }

    /// Record the summary; the probe returns the outcome this makes.
    pub fn finish(&mut self, ok: bool, note: &str) -> Outcome {
        if let Some(mut w) = self.warm.take() {
            w.terminate();
        }
        self.summary.insert("ok".into(), json!(ok));
        self.summary.insert("note".into(), json!(note));
        self.summary
            .insert("canvas_calls".into(), json!(self.canvas_calls(CANVAS)));
        let _ = std::fs::write(
            self.art.join("summary.json"),
            serde_json::to_string_pretty(&self.summary).unwrap_or_default(),
        );
        if !ok && !self.misses.is_empty() {
            // every page wait that ran out, when, and where the host's log stood
            let from = self.misses.len().saturating_sub(20);
            println!(
                "waits that ran out:\n  {}",
                self.misses[from..].join("\n  ")
            );
        }
        if !ok && self.log.exists() {
            // the run's own log: a CI run keeps only what is printed
            let text = read_lossy(&self.log);
            let lines: Vec<&str> = text.lines().collect();
            println!(
                "host.log (tail):\n{}",
                lines[lines.len().saturating_sub(40)..].join("\n")
            );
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
    pg.until("!!document.querySelector('.action-popup input')", 10.0)
        .await?;
    pg.cdp("Input.insertText", json!({"text": text})).await?;
    // the popup's input holds the text: Enter goes in after it, not after a beat
    pg.until(
        &format!(
            "document.querySelector('.action-popup input')?.value === {}",
            serde_json::to_string(text)?
        ),
        5.0,
    )
    .await?;
    pg.cdp(
        "Input.dispatchKeyEvent",
        json!({"type": "keyDown", "key": "Enter", "code": "Enter", "windowsVirtualKeyCode": 13}),
    )
    .await?;
    Ok(())
}

/// Place a FILE TREE cell (a folder view's renderer, `.files-view` in its shadow root) at
/// empty canvas (x, y) — nothing floats: it is a cell from the double-click. Returns the
/// cell's id once the project's folder is listed (`.fantastic` shows), else `None`.
///
/// # Errors
/// As [`Page::cdp`].
pub async fn open_tree(pg: &Page, x: f64, y: f64) -> crate::Result<Option<String>> {
    let frames = "[...document.querySelectorAll('.agent-frame')].filter(f=>f.querySelector('.frame-body')?.shadowRoot?.querySelector('.files-view'))";
    let before = pg
        .js(&format!("{frames}.length"))
        .await?
        .as_i64()
        .unwrap_or(0);
    spot(pg, x, y, "file tree").await?;
    if !pg
        .until(&format!("{frames}.length > {before}"), 10.0)
        .await?
    {
        return Ok(None);
    }
    // its root is listed from the host (async): ready once a row of the project shows (the files agent never lists `.fantastic`)
    if !pg.until(&format!("{frames}.some(f=>!!f.querySelector('.frame-body').shadowRoot.querySelector('.files-view .ft-row[data-path]'))"), 15.0).await? {
        return Ok(None);
    }
    Ok(pg
        .js(&format!("{frames}.pop().dataset.id"))
        .await?
        .as_str()
        .map(str::to_string))
}

/// JS: the element matching `sel` in cell `cell`'s frame — its page DOM, else its body's
/// shadow root — or `null`. The selectors go in JSON strings: their own quotes would end a JS string literal.
#[must_use]
pub fn in_cell(cell: &str, sel: &str) -> String {
    let q = |s: &str| serde_json::to_string(s).expect("json");
    format!(
        "((f)=>f ? (f.querySelector({s}) || f.querySelector('.frame-body')?.shadowRoot?.querySelector({s}) || null) : null)(document.querySelector({c}))",
        s = q(sel),
        c = q(&format!(".agent-frame[data-id=\"{cell}\"]"))
    )
}

/// Wait for agent `agent`'s row in the tree cell `cell`: the tree's agent rows are what its
/// canvas reflects of itself (`$parent`), listed under the `agents` group with no folder to open.
/// The outcome goes to `log`; at most `secs`.
///
/// # Errors
/// As [`Page::js`].
pub async fn reveal(
    pg: &Page,
    log: &mut Vec<Value>,
    cell: &str,
    agent: &str,
    secs: f64,
) -> crate::Result<bool> {
    let row = in_cell(
        cell,
        &format!(".files-view .ft-row.agent[data-agent=\"{agent}\"]"),
    );
    let shown = pg.until(&format!("!!{row}"), secs).await?;
    log.push(json!({"agent": agent, "revealed": shown}));
    Ok(shown)
}

/// `(status, body)` of a loopback GET; `(0, "")` on any failure.
pub async fn http_get(url: &str, timeout: f64) -> (u16, String) {
    let Some(rest) = url.strip_prefix("http://") else {
        return (0, String::new());
    };
    let (hostport, path) = rest
        .split_once('/')
        .map_or((rest, "/".to_string()), |(h, p)| (h, format!("/{p}")));
    let (host, port) = hostport
        .rsplit_once(':')
        .map_or((hostport, "80"), |(h, p)| (h, p));
    if host != "127.0.0.1" && host != "localhost" {
        return (0, String::new());
    }
    let Ok(port) = port.parse::<u16>() else {
        return (0, String::new());
    };
    match crate::http::request(
        port,
        "GET",
        &path,
        &[],
        b"",
        Duration::from_secs_f64(timeout),
    )
    .await
    {
        Ok(r) => (
            r.status,
            if r.status >= 400 {
                String::new()
            } else {
                String::from_utf8_lossy(&r.body).into_owned()
            },
        ),
        Err(_) => (0, String::new()),
    }
}

/// Wait for the seeded AI's chat ([`Rig::init_with_chat`]) to draw on `pg`.
///
/// # Errors
/// The chat never drew.
pub async fn show_chat(pg: &Page) -> crate::Result<()> {
    if !crate::ui::Ui::new(pg).chat(0).wait_drawn(30.0).await? {
        return Err("show_chat: the seeded chat view never drew".into());
    }
    Ok(())
}

/// Send the seeded AI `text` ([`show_chat`] first). Returns `(done, its last words)`.
///
/// # Errors
/// As [`show_chat`].
pub async fn ask_seeded(
    pg: &Page,
    text: &str,
    total: f64,
    quiet: f64,
) -> crate::Result<(bool, String)> {
    show_chat(pg).await?;
    let chat = crate::ui::Ui::new(pg).chat(0);
    chat.say(text).await?;
    let done = chat.wait_quiet(total, quiet).await?;
    Ok((done, chat.answer().await?))
}

/// The line an AI holds on an exec agent it runs commands through.
#[must_use]
pub fn exec_line() -> Value {
    json!({"call": ["start", "run", "status", "stop", "output", "tail", "grep"]})
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_probe_that_reads_the_page_hook_gets_a_debug_build_even_over_a_prebuilt_binary() {
        use super::{bin_source, BinSource};
        use std::path::PathBuf;
        let pre = PathBuf::from("/x/release/fantastic");
        assert_eq!(
            bin_source(false, Some(pre.clone()), None),
            BinSource::Prebuilt(pre.clone())
        );
        assert_eq!(
            bin_source(true, Some(pre), None),
            BinSource::DebugBuild,
            "the prebuilt one may be a release build: no hook"
        );
        assert_eq!(bin_source(false, None, None), BinSource::DebugBuild);
        assert_eq!(bin_source(true, None, None), BinSource::DebugBuild);
    }

    #[test]
    fn only_a_probe_that_reads_the_page_hook_takes_the_prebuilt_debug_cli() {
        use super::{bin_source, BinSource};
        use std::path::PathBuf;
        let pre = PathBuf::from("/x/fantastic");
        let debug = PathBuf::from("/x/fantastic-debug");
        assert_eq!(
            bin_source(true, Some(pre.clone()), Some(debug.clone())),
            BinSource::Prebuilt(debug.clone())
        );
        assert_eq!(
            bin_source(false, Some(pre.clone()), Some(debug.clone())),
            BinSource::Prebuilt(pre)
        );
        assert_eq!(
            bin_source(false, None, Some(debug)),
            BinSource::DebugBuild,
            "a run that names no CLI builds its own"
        );
    }

    #[test]
    fn a_rig_made_for_a_part_keeps_its_artifacts_apart() {
        let dir = std::env::temp_dir().join(format!("rig_new_as_{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a temp test dir");
        std::fs::write(dir.join("test.yaml"), "id: rig_new_as_unit\n").expect("write test.yaml");
        let a = super::Rig::new_as(&dir, false, "S01").expect("a rig for S01");
        let b = super::Rig::new_as(&dir, false, "S02").expect("a rig for S02");
        assert!(
            a.art.ends_with("rig_new_as_unit_S01") && b.art.ends_with("rig_new_as_unit_S02"),
            "{:?} {:?}",
            a.art,
            b.art
        );
        assert!(
            a.art.exists() && b.art.exists(),
            "the second rig leaves the first one's artifacts"
        );
        let _ = std::fs::remove_dir_all(&a.art);
        let _ = std::fs::remove_dir_all(&b.art);
        let _ = std::fs::remove_dir_all(&dir);
    }

    use super::*;

    fn plug() -> Map<String, Value> {
        json!({"handler_module": "vllm_backend.tools", "model": "m", "endpoint": "http://h:1/v1", "kv_slots": 4, "context_window": 32768, "max_tokens": 900, "effort": "low"})
            .as_object()
            .cloned()
            .unwrap()
    }

    /// The seeded AI (E41-E59): a chat and its provider as records, the lines in the chat
    /// itself, the knobs and the provider's fields on the provider.
    #[test]
    fn a_seeded_ai_holds_its_lines_in_its_records() {
        let mut lines = canvas_hand();
        lines.insert("svc".into(), exec_line());
        let (chat, prov) = chat_pair(&plug(), "ai_x", &lines, Some("vllm/h:1"));
        assert_eq!(chat["handler_module"], "ai_chat.tools");
        assert_eq!(chat["provider_id"], "ai_x_provider");
        assert_eq!(
            (chat["model"].as_str(), chat["context_window"].as_i64()),
            (Some("m"), Some(32768))
        );
        assert!(
            chat.get("endpoint").is_none()
                && chat.get("kv_slots").is_none()
                && chat.get("max_tokens").is_none()
                && chat.get("effort").is_none(),
            "the provider's fields and knobs stay on the provider"
        );
        assert_eq!(
            chat["can"]["ai_x_provider"],
            json!({"call": ["complete", "watch", "capabilities"]})
        );
        assert_eq!(
            chat["can"]["svc"],
            exec_line(),
            "the line on the exec the probe hands the AI"
        );
        assert_eq!(chat["can"]["canvas_root"]["call"], json!(CANVAS_VERBS));
        // what the AI may make, and the environment of what it makes (#1286)
        assert_eq!(
            chat["can"]["canvas_root"]["create"]["what"],
            json!({
                "file_bridge.tools": {"*": "*"},
                "py_agent.tools": {"*": "*", "inherit_env": ["PATH", "HOME"]},
                "exec_bridge.tools": {"*": "*", "inherit_env": ["PATH", "HOME"]},
            })
        );
        assert!(
            chat["can"].get("exec").is_none(),
            "no line on an agent the probe did not hand it"
        );
        assert_eq!(
            chat["can"]["files"],
            json!({"call": ["list", "read", "watch_path", "unwatch_path", "watch", "read_stream"]}),
            "the main canvas's own line on the files, no more"
        );
        assert_eq!(prov["id"], "ai_x_provider");
        assert_eq!(
            (
                prov["handler_module"].as_str(),
                prov["endpoint"].as_str(),
                prov["kv_slots"].as_i64()
            ),
            (Some("vllm_backend.tools"), Some("http://h:1/v1"), Some(4))
        );
        assert_eq!(
            (prov["max_tokens"].as_i64(), prov["effort"].as_str()),
            (Some(900), Some("low")),
            "the knobs are the provider's"
        );
        assert_eq!(
            prov["credentials"],
            json!({"store": "page_credentials", "ref": "vllm/h:1"})
        );
        assert_eq!(prov["can"]["page_credentials"], json!({"call": ["get"]}));
        assert_eq!(
            prov["can"]["memory"],
            json!({"call": ["append", "read", "copy", "search"]})
        );
    }

    /// What only a chat reads is on the chat, whatever the plug's record held it with: on the
    /// provider it is read by nobody, and the chat runs at its default (#1149).
    #[test]
    fn a_seeded_chat_holds_every_field_only_a_chat_reads() {
        let mut plug = plug();
        for k in crate::ai::connect::CHAT_ONLY_EXTRA {
            plug.entry(k).or_insert(json!("set"));
        }
        let (chat, prov) = chat_pair(&plug, "a", &Map::new(), None);
        for k in crate::ai::connect::CHAT_ONLY_EXTRA {
            assert!(chat.get(k).is_some() && prov.get(k).is_none(), "{k}");
        }
    }

    #[test]
    fn a_seeded_ai_without_a_key_names_none_and_the_probes_lines_win() {
        let mut lines = Map::new();
        lines.insert("memory".into(), json!({"call": ["read"]}));
        let (chat, prov) = chat_pair(&plug(), "a", &lines, None);
        assert!(prov.get("credentials").is_none() && prov["can"].get("page_credentials").is_none());
        assert_eq!(chat["can"]["memory"], json!({"call": ["read"]}));
    }

    #[test]
    fn chat_cells_place_each_chat_and_put_its_provider_under_it() {
        let (cells, agents) = chat_cells(&idle_plug(), &[("a", [1, 2, 3, 4]), ("b", [5, 6, 7, 8])]);
        let ids: Vec<&str> = cells.iter().filter_map(|c| c["id"].as_str()).collect();
        assert_eq!(ids, ["a", "b"]);
        let (fields, meta) = split_place(&cells[1]);
        assert_eq!(meta, Some(json!({"x": 5, "y": 6, "w": 7, "h": 8})));
        assert_eq!(fields["handler_module"], "ai_chat.tools");
        assert_eq!(agents[1].0, format!("{FOLDER}/agents/b"));
        assert_eq!(agents[1].1["id"], "b_provider");
        assert!(agents[1].1.get("credentials").is_none(), "no key");
    }

    #[test]
    fn a_keyed_provider_sits_in_the_garage_and_a_keyless_one_under_its_chat() {
        let keyed = json!({"id": "p", "credentials": {"store": KEY_STORE, "ref": "openai/h:1"}});
        assert_eq!(provider_home(&keyed), format!("{FOLDER}/agents/{GARAGE}"));
        assert_eq!(
            provider_home(&json!({"id": "p"})),
            format!("{FOLDER}/agents/{AI}")
        );
    }

    #[test]
    fn a_seeded_ai_is_placed_by_its_cell_and_its_provider_sits_under_it() {
        let d = scratch("seeded_ai");
        let mut rig = Rig::new(&d, false).unwrap();
        rig.plug = Some(Backend::new("vllm", "vllm_backend.tools", "m"));
        let (chat, prov) = rig.seeded_chat((250, 300), &json!({}));
        let (fields, meta) = split_place(&chat);
        assert_eq!(
            meta.unwrap(),
            json!({"x": 250, "y": 300, "w": 440, "h": 520})
        );
        assert_eq!(fields["id"], AI);
        assert_eq!(prov["id"], format!("{AI}_provider"));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A UI run's page size (#926): wide and narrow take the registry's, and the webkit run
    /// refuses a Chrome page instead of passing in the wrong webview.
    #[test]
    fn a_ui_run_sets_the_page_size_and_the_webkit_run_refuses_a_chrome_page() {
        use crate::ui_registry::Run;
        let (cfg, _) = crate::ui_registry::load(&crate::Harness::base().repo).unwrap();
        assert_eq!(run_viewport(&cfg, Run::Wide).unwrap(), (1400, 900));
        assert_eq!(run_viewport(&cfg, Run::Narrow).unwrap(), (390, 844));
        assert!(run_viewport(&cfg, Run::Webkit)
            .unwrap_err()
            .to_string()
            .contains("WebKitGTK"));
    }

    fn scratch(id: &str) -> PathBuf {
        let d = oslayer::mkdtemp("e2e-unit-rig-").unwrap();
        std::fs::write(
            d.join("test.yaml"),
            format!("id: unit_rig_{id}\ngroup: canvas\nlimits: {{seconds: 30}}\n"),
        )
        .unwrap();
        d
    }

    #[test]
    fn a_host_is_lowercase_host_and_port() {
        assert_eq!(
            host_of("https://User:pw@Example.COM:8443/v1/x?y#z"),
            "example.com:8443"
        );
        assert_eq!(host_of("http://h/v1"), "h");
    }

    #[test]
    fn geometry_leaves_the_record_as_meta() {
        let (rec, meta) = split_place(
            &json!({"id": "a", "handler_module": "m", "x": 900, "y": 100, "w": 340, "h": 240}),
        );
        assert!(GEOMETRY.iter().all(|g| !rec.contains_key(*g)), "{rec:?}");
        assert_eq!(rec["id"], "a");
        assert_eq!(meta, Some(json!({"x": 900, "y": 100, "w": 340, "h": 240})));
        let (_, none) = split_place(&json!({"id": "b"}));
        assert_eq!(none, None);
        let (_, part) = split_place(&json!({"id": "c", "x": 5}));
        assert_eq!(part, Some(json!({"x": 5})));
    }

    #[test]
    fn the_canvas_children_are_read_from_its_folder() {
        let d = scratch("children");
        let mut rig = Rig::new(&d, false).unwrap();
        rig.proj = d.join("proj");
        let kids = rig.state().join(FOLDER).join("agents");
        for (dir, rec) in [
            ("t1", "id: t1\nhandler_module: exec_bridge.tools\n"),
            ("tree", "handler_module: agents.tools\n"),
        ] {
            std::fs::create_dir_all(kids.join(dir)).unwrap();
            std::fs::write(kids.join(dir).join("agent.yaml"), rec).unwrap();
        }
        let ch = rig.children(CANVAS);
        assert_eq!(ch.len(), 2);
        assert_eq!(ch[1]["id"], "tree", "the folder names an id-less record");
        assert_eq!(rig.tree_cells(), vec!["tree".to_string()]);
        // a nested canvas: its children sit in its own folder
        std::fs::create_dir_all(kids.join("t1").join("agents").join("k")).unwrap();
        std::fs::write(kids.join("t1/agents/k/agent.yaml"), "id: k\n").unwrap();
        assert_eq!(rig.children("t1").len(), 1);
        assert!(rig.children("nope").is_empty());
        rig.patch_host_agent("nope", &json!({})).unwrap_err();
        rig.patch_host_agent("t1", &json!({"display_name": "T"}))
            .unwrap();
        assert_eq!(rig.host_record("t1").unwrap()["display_name"], "T");
        let _ = std::fs::remove_dir_all(rig.art.clone());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_page_of_a_canvas_is_its_query() {
        let d = scratch("url");
        let mut rig = Rig::new(&d, false).unwrap();
        rig.port = 4321;
        assert_eq!(
            rig.url_of(CANVAS),
            "http://127.0.0.1:4321/canvas_page/file/index.html?canvas=canvas_root"
        );
        assert!(rig
            .url_of("canvas_second")
            .ends_with("?canvas=canvas_second"));
        let _ = std::fs::remove_dir_all(rig.art.clone());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_panel_is_a_py_agent_with_its_renderer() {
        let y = panel_settings(
            "kick",
            Path::new("/x/kick"),
            "hit: {doc: 'Hit.', schema: {type: object}}\n",
        )
        .unwrap();
        assert_eq!(y["renderer"], "renderer.js");
        assert_eq!(y["args"][0], "agent.py");
        assert_eq!(y["folder"], "/x/kick");
        assert!(y["verbs"]["hit"].is_object());
        let none = panel_settings("p", Path::new("/x/p"), "").unwrap();
        assert_eq!(none["verbs"], json!({}));
        assert!(panel_settings("p", Path::new("/x/p"), "- a\n").is_err());
    }

    #[test]
    fn calls_to_reads_the_receivers_rows() {
        let log = "[1] canvas_root call move · x\n[2] canvas_rootx call state\n[3] kernel call create_agent\nnoise\n";
        assert_eq!(
            calls_to(log, "canvas_root"),
            vec!["canvas_root call move · x".to_string()]
        );
    }

    #[test]
    fn a_home_is_private_and_a_key_the_run_holds_is_read_from_its_variable() {
        let d = scratch("home");
        let rig = Rig::new(&d, false).unwrap();
        rig.make_home().unwrap();
        assert!(rig.home.is_dir());
        let keyless = json!({"handler_module": "stdio_backend.tools", "command": "x"});
        assert!(key_store(keyless.as_object().unwrap()).is_none());
        let _ = std::fs::remove_dir_all(rig.art.clone());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_log_stands_at_its_newest_row() {
        let d = oslayer::mkdtemp("e2e-unit-rig-").unwrap();
        std::fs::write(
            d.join("l"),
            "=== start\n[1] a call x\nnoise\n[2] b call y\nmore\n",
        )
        .unwrap();
        assert_eq!(log_at(&d.join("l")), "[2] b call y");
        assert_eq!(log_at(&d.join("none")), "");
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
        assert_eq!(
            http_get("http://example.com/x", 1.0).await,
            (0, String::new())
        );
        assert_eq!(http_get("https://127.0.0.1/x", 1.0).await.0, 0);
    }
}
