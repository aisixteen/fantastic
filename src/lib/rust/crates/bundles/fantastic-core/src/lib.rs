//! `kernel_state.tools` — the durable-state ROOT agent (a weak-bound STREAM
//! CONSUMER).
//!
//! `kernel_state` IS the tree root (`id="kernel_state"`). It owns the
//! record⇄bytes serialization, the tree→path mapping and the auto-persist
//! lifecycle. The auto-flush persists ONLY through a stream PROVIDER it
//! DISCOVERS (`persistence::find_store`: a `file_bridge` in the loader's subtree
//! whose root resolves to `.fantastic`). NO PROVIDER ⇒ NO AUTO-PERSIST — state
//! lives in RAM until one is wired. There is no direct-write fallback.
//!
//! Contract (duck-typed; any agent answering these is a loader):
//! ```text
//!   load_tree                 -> {records}   read the subtree (direct)
//!   persist_record {record}   -> {ok}                 write one agent.yaml
//!   forget_record {id}        -> {ok}                 remove one agent's dir
//!   persist_blob / load_blob                          the sidecar byte channel
//! ```
//!
//! The ROOT loader also mints the kernel's instance `guid` at `boot` and installs
//! the record `persist_writer`. There is no message tape: the kernel keeps no
//! conversation, and flushes its own execution rows into the root's memory store.

#![deny(missing_docs)]

use async_trait::async_trait;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use fantastic_kernel::agent::Agent;
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::{persistence, AgentId, Kernel};

pub mod folders;
pub mod record;
pub mod verbs;

/// The `handler_module` this bundle answers to — the package path.
pub const HANDLER_MODULE: &str = "kernel_state.tools";

/// What the bundle is for — its one short man text; how to call it is rendered from
/// its declared verbs (`docs`, `reflect`).
const MAN: &str = include_str!("res/man.txt");

/// THE RENDERER (#1464): the ES module the page mounts in this agent's frame.
const RENDERER: &str = include_str!("kernel_state_renderer.js");

/// This bundle's refusal and error texts (`res/refusals.txt`, #760).
static TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/refusals.txt"));

/// This bundle's text `key` with its parameters filled.
pub(crate) fn text(key: &str, params: &[(&str, &str)]) -> String {
    TEXTS.render(key, params)
}

/// `<Class>: <message>`, the text of a raised error.
fn raised(class: &str, message: &str) -> BundleError {
    text("raised", &[("class", class), ("message", message)]).into()
}

/// Per-loader process state — what `boot` installed, so a second `boot` is a
/// no-op and `on_shutdown` can tear it down.
/// The bundle's per-loader handles. The `boot` SEQUENCE lives in the kernel
/// (`persistence::boot_root_loader`); what the bundle owns is the verb surface
/// and remembering what to tear down.
#[derive(Default)]
struct LoaderState {
    installed: Option<persistence::RootLoaderState>,
    booted: bool,
}

/// The `kernel_state.tools` bundle.
#[derive(Default)]
pub struct KernelStateBundle {
    state: Mutex<HashMap<String, LoaderState>>,
    /// Per loader: its record writes go one after another, for each may read and rewrite
    /// the order file of a folder.
    writes: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

/// The loader's own disk dir: a `root` meta overrides the agent's address, so a
/// SESSION loader can serve a sub-namespace. Its `root` meta
/// follows the one record-path rule (`@state`, `@self`, else the work folder).
/// Unchecked here — every disk touch goes through [`clamp`] first.
fn loader_root(kernel: &Kernel, agent: &Arc<Agent>) -> Result<PathBuf, BundleError> {
    persistence::loader_dir(kernel, agent).map_err(|e| raised("RuntimeError", &e.to_string()))
}

/// The loader's `root` meta when it is a non-empty
/// string.
fn root_meta(agent: &Agent) -> Option<String> {
    Some(agent.record().meta).and_then(|m| {
        m.get("root")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    })
}

/// `str(_root(agent))` as the loader's reflect reports it. A `root` meta is
/// reported AS GIVEN (`Path(r)`: an absolute meta stays absolute, a relative one
/// stays relative). With no meta the agent's
/// address relative to the store is reported; the address is absolute, so it is shown
/// relative to [`Kernel::state_dir`] (the root loader reports `.`, a child
/// `agents/<id>`) — and a kernel with no state folder RAISES, as `clamp` does.
fn reported_root(agent: &Arc<Agent>, kernel: &Kernel) -> Result<String, BundleError> {
    let shown = match root_meta(agent) {
        Some(r) => PathBuf::from(r),
        None => {
            let base = kernel
                .state_dir()
                .map_err(|e| raised("RuntimeError", &e.to_string()))?;
            agent
                .root_path
                .strip_prefix(&base)
                .map_err(|_| {
                    raised(
                        "RuntimeError",
                        &text(
                            "loader.outside_state",
                            &[
                                ("address", &agent.root_path.display().to_string()),
                                ("state", &base.display().to_string()),
                            ],
                        ),
                    )
                })?
                .to_path_buf()
        }
    };
    Ok(py_path_str(&shown))
}

/// `Path(p).as_posix()`: no `.` segments, no trailing or doubled separator, `/`
/// between the parts on every OS; empty ⇒ `.`.
fn py_path_str(p: &Path) -> String {
    let parts: PathBuf = p
        .components()
        .filter(|c| !matches!(c, std::path::Component::CurDir))
        .collect();
    let text = fantastic_bundle::as_posix(&parts);
    if text.is_empty() {
        ".".to_string()
    } else {
        text
    }
}

/// An exception out of a loader verb — `"<Class>: <message>"`, settled
/// `failed`. The `fs` surface hands back the raw text: an `OSError` leads
/// with `[Errno N]` (its class follows from the errno), a clamp refusal is the
/// `ValueError` `fs: root … escapes the running dir`.
fn raise_fs(msg: String) -> BundleError {
    let class = msg
        .strip_prefix("[Errno ")
        .and_then(|r| r.split(']').next())
        .and_then(|n| n.parse::<i32>().ok())
        .map_or("ValueError", fantastic_bundle::os_error_class);
    raised(class, &msg)
}

/// The fs root, resolved: `dir` clamped to the state folder (only inside it;
/// `..`/symlink escapes refused with the `fs` text, raised). A loader folder is
/// never checked against the work folder.
///
/// `dir` is an agent's address or a loader folder, which already holds the
/// state folder, so a relative `dir` is made absolute against the process cwd
/// (as a relative state folder is), not joined onto the state folder again.
fn clamp(kernel: &Kernel, dir: &Path) -> Result<PathBuf, BundleError> {
    let base = kernel
        .state_dir()
        .map_err(|e| raised("RuntimeError", &e.to_string()))?;
    let dir = if dir.is_relative() && !dir.as_os_str().is_empty() {
        std::path::absolute(dir).map_err(|e| raise_fs(fantastic_bundle::io_error_str(&e, dir)))?
    } else {
        dir.to_path_buf()
    };
    fantastic_fs::resolve_root(&dir.to_string_lossy(), &base).map_err(raise_fs)
}

/// One `agent.yaml` → its mapping, or `None` when absent,
/// unreadable or not a mapping. The existence probe is OUTSIDE the guarded read,
/// so a path the clamp refuses raises.
fn read_record(root: &Path, rel: &str) -> Result<Option<Map<String, Value>>, BundleError> {
    if !fantastic_fs::exists(root, rel).map_err(raise_fs)? {
        return Ok(None);
    }
    Ok(fantastic_fs::read_text(root, rel)
        .ok()
        .and_then(|raw| persistence::parse_record(&raw)))
}

/// A `.fantastic` tree → a FLAT list of records (root +
/// descendants), `parent_id` from DISK POSITION. A MISSING OR CORRUPT ROOT RECORD
/// DOES NOT HIDE THE TREE: the children are walked under the default layout and
/// parented to [`ROOT_ID`](fantastic_kernel::bootstrap::DEFAULT_ROOT_ID).
///
/// `live` is the root's LIVE record when the caller has one (a session loader
/// serving its namespace): the namespace keeps no copy of it on disk.
fn read_tree(root: &Path, live: Option<Map<String, Value>>) -> Result<Vec<Value>, BundleError> {
    let root_rec = match live {
        Some(rec) => Some(rec),
        None => read_record(root, persistence::RECORD_FILE)?,
    };
    let Some(root_rec) = root_rec else {
        let mut records = Vec::new();
        walk(
            root,
            "agents",
            &Value::from(fantastic_kernel::bootstrap::DEFAULT_ROOT_ID),
            &mut records,
            "agents",
        )?;
        return Ok(records);
    };
    // The root record DECLARES the children-dir name (default "agents").
    let cd = root_rec
        .get("children_dir")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("agents")
        .to_string();
    let id = root_rec.get("id").cloned().unwrap_or(Value::Null);
    let mut records = vec![Value::Object(root_rec)];
    walk(root, &cd, &id, &mut records, &cd)?;
    Ok(records)
}

/// Absent or corrupt siblings are skipped; disk position is
/// authoritative for `parent_id`. A dir's children come in the order they were
/// created ([`persistence::ORDER_FILE`]); the ones it does not name follow, in
/// name order.
fn walk(
    root: &Path,
    rel_dir: &str,
    parent_id: &Value,
    out: &mut Vec<Value>,
    children_dir: &str,
) -> Result<(), BundleError> {
    if !(fantastic_fs::exists(root, rel_dir).map_err(raise_fs)?
        && fantastic_fs::is_dir(root, rel_dir).map_err(raise_fs)?)
    {
        return Ok(());
    }
    let Ok(entries) = fantastic_fs::list_dir(root, rel_dir) else {
        return Ok(());
    };
    let names: Vec<String> = entries.iter().map(|e| fantastic_fs::file_name(e)).collect();
    let order = match persistence::order_rel(rel_dir, children_dir) {
        Some(rel) => read_order(root, &rel)?,
        None => Vec::new(),
    };
    for name in persistence::in_order(names, &order) {
        let rel = format!("{rel_dir}/{name}")
            .trim_start_matches('/')
            .to_string();
        let Some(mut rec) = read_record(root, &format!("{rel}/{}", persistence::RECORD_FILE))?
        else {
            continue;
        };
        rec.insert("parent_id".to_string(), parent_id.clone());
        let id = rec.get("id").cloned().unwrap_or(Value::Null);
        out.push(Value::Object(rec));
        walk(
            root,
            &format!("{rel}/{children_dir}"),
            &id,
            out,
            children_dir,
        )?;
    }
    Ok(())
}

/// The ids an order file names ([`persistence::ORDER_FILE`]), oldest first; none
/// when it is absent or unreadable. The existence probe raises on a clamp escape.
fn read_order(root: &Path, rel: &str) -> Result<Vec<String>, BundleError> {
    if !fantastic_fs::exists(root, rel).map_err(raise_fs)? {
        return Ok(Vec::new());
    }
    Ok(fantastic_fs::read_text(root, rel)
        .map(|raw| persistence::parse_order(&raw))
        .unwrap_or_default())
}

/// The order file in `owner` (an agent's clamped dir, its children in `cdir`) with `id`
/// put last — a new record's place; in a dir with no order file yet, behind the children
/// already there, in the walk's order. A failed write RAISES.
fn place_last(owner: &Path, cdir: &str, id: &str) -> Result<(), BundleError> {
    let body = match fantastic_fs::read_text(owner, persistence::ORDER_FILE) {
        Ok(raw) => persistence::order_with(&raw, id),
        Err(_) => {
            let present: Vec<String> = fantastic_fs::list_dir(owner, cdir)
                .unwrap_or_default()
                .iter()
                .map(|e| fantastic_fs::file_name(e))
                .collect();
            persistence::order_first(&present, id)
        }
    };
    fantastic_fs::write_bytes(owner, persistence::ORDER_FILE, body.as_bytes(), true, None)
        .map_err(raise_fs)
}

impl KernelStateBundle {
    async fn boot(&self, agent: &Arc<Agent>, kernel: &Arc<Kernel>) -> Result<Value, BundleError> {
        // A SESSION loader (a `root` meta pointing at a sub-namespace) writes no
        // record of its own there: its one record lives in its parent's tree and
        // `load_tree` walks the namespace from it (a copy at `<root>/agent.yaml`
        // would freeze and diverge).
        // IDEMPOTENT: a second boot installs nothing.
        {
            let mut st = self.state.lock().expect("kernel_state poisoned");
            let entry = st.entry(agent.id.0.clone()).or_default();
            if entry.booted {
                return Ok(Value::Null);
            }
            entry.booted = true;
        }
        let installed = persistence::boot_root_loader(kernel, agent).await;
        self.state
            .lock()
            .expect("kernel_state poisoned")
            .entry(agent.id.0.clone())
            .or_default()
            .installed = Some(installed);
        Ok(Value::Null)
    }

    /// Read the tree under the loader's root.
    fn load_tree(agent: &Arc<Agent>, kernel: &Arc<Kernel>) -> Result<Value, BundleError> {
        let root_dir = loader_root(kernel, agent)?;
        let root = clamp(kernel, &root_dir)?;
        // The loader reads its disk record when its folder is its own address;
        // both sides are compared resolved (a `..` state folder folds alike).
        let live = if clamp(kernel, &agent.root_path).is_ok_and(|own| own == root) {
            None
        } else {
            match persistence::record_map(&agent.record()) {
                Value::Object(rec) => Some(rec),
                _ => None,
            }
        };
        Ok(json!({
            "records": read_tree(&root, live)?,
        }))
    }

    /// `work` on the loader's folder, after the writes before it.
    async fn writing(
        &self,
        agent: Arc<Agent>,
        kernel: &Arc<Kernel>,
        work: impl FnOnce(&Arc<Agent>, &Arc<Kernel>) -> Result<Value, BundleError> + Send + 'static,
    ) -> Result<Value, BundleError> {
        let writes = {
            let mut all = self.writes.lock().expect("writes poisoned");
            Arc::clone(all.entry(agent.id.0.clone()).or_default())
        };
        let turn = writes.lock_owned().await;
        let k = Arc::clone(kernel);
        fantastic_fs::off(move || {
            let _turn = turn;
            work(&agent, &k)
        })
        .await
    }

    fn persist_record(
        agent: &Arc<Agent>,
        args: &verbs::PersistRecord,
        kernel: &Arc<Kernel>,
    ) -> Result<Value, BundleError> {
        let record = &args.record;
        // the declaration made `id` an agent-id-shaped text and `parent_id` that or null
        let id = record.get("id").and_then(Value::as_str).unwrap_or("");
        let parent = record.get("parent_id").and_then(Value::as_str);
        let mut at = Places::new(agent, kernel);
        let path = match kernel.resolve_target(id) {
            Some(a) => a.root_path.clone(),
            None => at.resolve(id, parent)?,
        };
        let here = clamp(kernel, &path)?;
        let new = !fantastic_fs::exists(&here, persistence::RECORD_FILE).map_err(raise_fs)?;
        write_record(&here, record)?;
        // a NEW record goes last in its parent's order
        let cdir = children_name(agent);
        if let Some(owner) = persistence::owner_dir(&path, &cdir).filter(|_| new) {
            place_last(&clamp(kernel, owner)?, &cdir, id)?;
        }
        Ok(json!({ "ok": true }))
    }

    fn forget_record(
        agent: &Arc<Agent>,
        args: &verbs::ForgetRecord,
        kernel: &Arc<Kernel>,
    ) -> Result<Value, BundleError> {
        let target = args.id.as_str();
        let parent = args.parent_id.as_deref();
        let mut at = Places::new(agent, kernel);
        let path = match kernel.resolve_target(target) {
            Some(a) => a.root_path.clone(),
            None => at.resolve(target, parent)?,
        };
        // The existence probe raises on a clamp escape; a
        // failed removal is swallowed.
        let rp = clamp(kernel, &path)?;
        if fantastic_fs::exists(&rp, "").map_err(raise_fs)? {
            let _ = fantastic_fs::remove(&rp, "", true);
        }
        // out of its parent's order (a failed write is swallowed, as the removal's)
        if let Some(Ok(owner)) =
            persistence::owner_dir(&path, &children_name(agent)).map(|o| clamp(kernel, o))
        {
            let raw = fantastic_fs::read_text(&owner, persistence::ORDER_FILE).unwrap_or_default();
            if let Some(body) = persistence::order_without(&raw, target) {
                let _ = fantastic_fs::write_bytes(
                    &owner,
                    persistence::ORDER_FILE,
                    body.as_bytes(),
                    true,
                    None,
                );
            }
        }
        Ok(json!({ "ok": true }))
    }
}

/// Merge-write one record's `agent.yaml` in `root` (the agent's own dir, already
/// clamped) — read any existing file, overlay the
/// record's keys (unknown fields + sidecars survive), write atomically through
/// `fs` — a failed write RAISES.
fn write_record(root: &Path, record: &Map<String, Value>) -> Result<(), BundleError> {
    let mut on_disk = read_record(root, persistence::RECORD_FILE)?.unwrap_or_default();
    for (k, v) in record {
        on_disk.insert(k.clone(), v.clone());
    }
    let body = fantastic_kernel::yaml_io::dump(&Value::Object(on_disk));
    fantastic_fs::write_bytes(root, persistence::RECORD_FILE, body.as_bytes(), true, None)
        .map_err(raise_fs)?;
    Ok(())
}

/// The children-container dir name for this loader's namespace (declared config;
/// default "agents").
fn children_name(agent: &Arc<Agent>) -> String {
    persistence::loader_children(agent)
}

/// Where records REALLY are for this loader: the live tree
/// first, then its own persisted records under its root (disk position), read
/// once and only when a node is not live. That read goes through the clamp, so
/// a root outside the running dir — or a children dir or entry that resolves
/// outside the root — raises exactly there.
struct Places<'a> {
    agent: &'a Arc<Agent>,
    kernel: &'a Arc<Kernel>,
    disk: Option<std::collections::HashMap<String, Option<String>>>,
}

impl<'a> Places<'a> {
    fn new(agent: &'a Arc<Agent>, kernel: &'a Arc<Kernel>) -> Self {
        Self {
            agent,
            kernel,
            disk: None,
        }
    }

    /// `(known, parent)` for one id.
    fn locate(&mut self, node: &str) -> Result<(bool, Option<String>), BundleError> {
        if let Some(live) = self.kernel.resolve_target(node) {
            return Ok((true, live.parent_id.as_ref().map(|p| p.0.clone())));
        }
        if self.disk.is_none() {
            let root = clamp(self.kernel, &loader_root(self.kernel, self.agent)?)?;
            self.disk = Some(
                persistence::disk_parents(&root, &children_name(self.agent), &self.agent.id.0)
                    .map_err(raise_fs)?,
            );
        }
        let disk = self.disk.as_ref().expect("filled above");
        Ok(match disk.get(node) {
            Some(parent) => (true, parent.clone()),
            None => (false, None),
        })
    }

    /// A record's dir under THIS loader's root. The
    /// chain is walked where it really is and STOPS AT THE LOADER, so a session
    /// loader's records nest under its own `root` — 2+ levels under a federated
    /// record included. A record that already exists keeps its own position; the
    /// payload's `parent_id` places only a new one.
    fn resolve(&mut self, id: &str, payload_parent: Option<&str>) -> Result<PathBuf, BundleError> {
        let mut parts: Vec<String> = vec![id.to_string()];
        let (known, mut pid) = self.locate(id)?;
        if !known {
            pid = payload_parent.map(str::to_string);
        }
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        while let Some(p) = pid {
            if p.is_empty() || p == self.agent.id.0 || !seen.insert(p.clone()) {
                break;
            }
            parts.push(p.clone());
            pid = self.locate(&p)?.1;
        }
        let children_dir = children_name(self.agent);
        let mut path = loader_root(self.kernel, self.agent)?;
        for part in parts.iter().rev() {
            path = path.join(&children_dir).join(part);
        }
        Ok(path)
    }
}

/// The ROOT loader's tree is the one this kernel HYDRATES at boot, so only the
/// operator (its own flush, the CLI, boot) writes it. An agent's record changes
/// through `update_agent`, gated like any verb — a record written here
/// by an agent would be hydrated with whatever grants it named. A session
/// loader (a remote's sub-namespace, never hydrated
/// here) keeps serving its remote.
fn guard_own_tree(verb: &str, agent: &Arc<Agent>) -> Option<Value> {
    if agent.parent_id.is_some() || fantastic_kernel::current_origin().is_none() {
        return None;
    }
    let mut r = fantastic_kernel::refusal::refusal_hint(
        fantastic_kernel::refusal::UNAUTHORIZED,
        text("own_tree", &[("verb", verb)]),
        text("own_tree.hint", &[]),
    );
    fantastic_kernel::refusal::with(&mut r, "side", json!("store"));
    Some(r)
}

#[async_trait]
impl Handler for KernelStateBundle {
    type Call = verbs::Call;

    // The catalog NAME is the entry-point name, not the module path: the
    // prompt and the `bundles_next` cursor both carry it.
    fn name(&self) -> &str {
        "kernel_state"
    }

    fn man(&self) -> &'static str {
        MAN
    }

    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        verbs::VERBS
    }

    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        &record::RECORD
    }

    /// The kernel's name, its folders and store, and its agents by kind (`kernel_state_renderer.js`).
    fn renderer(&self, _record: &Map<String, Value>) -> Option<String> {
        Some(RENDERER.to_string())
    }

    /// META BUNDLES before the tree loads, read through the clamp from the
    /// root's own `.fantastic` — at boot only.
    fn cold_boot(&self, kernel: &Kernel, fantastic_dir: &Path) {
        let Some(base) = fantastic_dir.parent() else {
            return;
        };
        if let Ok(root) = fantastic_fs::resolve_root(&fantastic_dir.to_string_lossy(), base) {
            folders::load_bundles(kernel, &root);
        }
    }

    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        let Some(agent) = kernel.resolve_target(agent_id.as_str()) else {
            return Ok(Some(fantastic_kernel::unknown_agent(agent_id.as_str())));
        };
        let reply = match call {
            verbs::Call::Reflect(_) => json!({
                "id": agent.id.0,
                "sentence": MAN,
                "root": reported_root(&agent, kernel)?,
            }),
            verbs::Call::Boot(_) => self.boot(&agent, kernel).await?,
            verbs::Call::Shutdown(_) => Value::Null,
            verbs::Call::LoadTree(_) => {
                let k = Arc::clone(kernel);
                fantastic_fs::off(move || Self::load_tree(&agent, &k)).await?
            }
            verbs::Call::PersistRecord(args) => match guard_own_tree("persist_record", &agent) {
                Some(denied) => denied,
                None => {
                    let work = move |a: &_, k: &_| Self::persist_record(a, &args, k);
                    self.writing(agent, kernel, work).await?
                }
            },
            verbs::Call::ForgetRecord(args) => match guard_own_tree("forget_record", &agent) {
                Some(denied) => denied,
                None => {
                    let work = move |a: &_, k: &_| Self::forget_record(a, &args, k);
                    self.writing(agent, kernel, work).await?
                }
            },
            verbs::Call::PersistBlob(args) => {
                persistence::persist_blob(kernel, &agent, &args.agent_id, &args.name, &args.content)
                    .await?
            }
            verbs::Call::LoadBlob(args) => {
                persistence::load_blob(kernel, &agent, &args.agent_id, &args.name).await?
            }
        };
        if reply.is_null() {
            return Ok(None);
        }
        Ok(Some(reply))
    }

    fn reflect_root_extra(
        &self,
        agent: &Arc<Agent>,
        _full: bool,
        kernel: &Arc<Kernel>,
    ) -> Result<Option<Map<String, Value>>, Value> {
        let mut out = Map::new();
        // `provider` only while writes land; a failing store shows as `error`.
        let persistence = match persistence::persist_error(kernel) {
            Some(err) => json!({ "provider": null, "error": err }),
            None => json!({ "provider": persistence::find_store(kernel).map(|id| id.0) }),
        };
        out.insert("persistence".to_string(), persistence);
        out.insert(
            "guid".to_string(),
            Some(agent.record().meta)
                .and_then(|m| m.get("guid").cloned())
                .unwrap_or(Value::Null),
        );
        Ok(Some(out))
    }

    /// LAND EVERYTHING while the provider child is still alive. The kernel awaits
    /// this BEFORE the teardown walk.
    ///
    /// THE RECORD FLUSH LIVES HERE, not in `on_shutdown`. The record loop
    /// debounces 150 ms; a `create_agent` + `update_agent` followed straight away
    /// by a shutdown would otherwise reach its final flush mid-teardown-walk, with
    /// the store already gone, and the update would never land. The kernel already wraps
    /// this hook in `shutdown_context` — a draining store would otherwise refuse
    /// the write.
    async fn flush_pending(
        &self,
        agent_id: &AgentId,
        kernel: &Arc<Kernel>,
    ) -> Result<(), BundleError> {
        let writer = {
            let st = self.state.lock().expect("kernel_state poisoned");
            st.get(&agent_id.0)
                .and_then(|s| s.installed.as_ref())
                .and_then(|i| i.writer.clone())
        };
        if let Some(w) = writer {
            // a write that did not land is the hook's error: the caller (the id bound,
            // the stop) never takes it as written
            w.flush(kernel).await?;
        }
        Ok(())
    }

    /// Unsubscribe + stop the record loop. `flush_pending` normally ran already
    /// (the kernel calls it before the walk, while the provider is alive) and is
    /// what WRITES.
    async fn on_shutdown(
        &self,
        agent_id: &AgentId,
        kernel: &Arc<Kernel>,
    ) -> Result<(), BundleError> {
        let installed = {
            let mut st = self.state.lock().expect("kernel_state poisoned");
            st.remove(&agent_id.0).and_then(|s| s.installed)
        };
        if let Some(i) = installed {
            persistence::shutdown_root_loader(i, kernel).await;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;

/// The descriptions of this crate's verb and record schemas, by key (#760).
pub(crate) static SCHEMA_TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/schema.txt"));
