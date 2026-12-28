//! Disk layout for the agent tree.
//!
//! ```text
//! .fantastic/
//! ├── lock.yaml                 pid: <u32>
//! ├── agent.yaml                root record
//! ├── children.yaml             the root's children, in the order they were created
//! └── agents/
//!     └── <child_id>/
//!         ├── agent.yaml
//!         ├── children.yaml     its own children's order
//!         └── agents/<grandchild>/...
//! ```
//!
//! **Child order**: a walk reads each children dir in the order its
//! `children.yaml` names ([`ORDER_FILE`]), so a restart keeps the order the
//! children were created in; a child the file does not name follows, in name order.
//!
//! **Weak loading**: if a persisted child's `handler_module` isn't in
//! the active runtime's [`crate::bundle::BundleRegistry`], the kernel skips the agent + its
//! subtree and logs one line to stderr for each of them. The records stay on
//! disk untouched. Boot a build whose `register_default_bundles()`
//! covers that handler_module and the agent rehydrates on next boot.
//!
//! The log line shape is part of the wire contract (tests +
//! Rust selftest grep for it verbatim) so the word "installed" is
//! kept here — it means
//! "linked into the binary at compile time", not any runtime install
//! mechanism:
//!
//! ```text
//! [kernel] skipping agent <id>: bundle <module> not installed in this runtime
//! ```

use crate::agent::{Agent, AgentId, AgentRecord};
use crate::errors::{KernelError, KernelResult};
use crate::kernel::Kernel;
use crate::outcome::Item;
use serde_json::{Map, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The record file of every agent dir — one block-style YAML mapping, keys in
/// record order ([`crate::yaml_io::dump`]).
pub const RECORD_FILE: &str = "agent.yaml";

/// The file in an agent's dir that keeps the ORDER ITS CHILDREN WERE CREATED IN: a
/// block YAML list of their ids, oldest first ([`crate::yaml_io::dump`]). The root's
/// sits in the loader's folder, beside its `agent.yaml`. A blueprint writes it in
/// the blueprint's order, a create puts the new id last (in a dir that has none yet,
/// behind the children already there), a delete takes it out.
pub const ORDER_FILE: &str = "children.yaml";

/// An order file's text → the ids it names, oldest first. A text that is not a list
/// (absent, corrupt) names none; an entry that is not text is skipped.
#[must_use]
pub fn parse_order(raw: &str) -> Vec<String> {
    match crate::yaml_io::load(raw) {
        Ok(Value::Array(ids)) => ids
            .into_iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect(),
        _ => Vec::new(),
    }
}

/// The order file's text once `id` is created: out of any place it held, put last.
#[must_use]
pub fn order_with(raw: &str, id: &str) -> String {
    let mut ids = parse_order(raw);
    ids.retain(|i| i != id);
    ids.push(id.to_string());
    dump_order(&ids)
}

/// The order file's text once `id` is gone; `None` when the file does not name it.
#[must_use]
pub fn order_without(raw: &str, id: &str) -> Option<String> {
    let mut ids = parse_order(raw);
    let named = ids.len();
    ids.retain(|i| i != id);
    (ids.len() != named).then(|| dump_order(&ids))
}

/// The order file's text once `id` is created in a dir that has NO order file yet (a tree
/// written before the loader kept the order): the children already there (`present`, in
/// the order a walk reads them) keep their places, ahead of `id`, which goes last.
#[must_use]
pub fn order_first(present: &[String], id: &str) -> String {
    order_with(&dump_order(present), id)
}

fn dump_order(ids: &[String]) -> String {
    crate::yaml_io::dump(&Value::Array(
        ids.iter().map(|i| Value::from(i.as_str())).collect(),
    ))
}

/// A children dir's entry names in CREATION ORDER: the ones `order` names, in its
/// order, then the rest in the order they came.
#[must_use]
pub fn in_order(names: Vec<String>, order: &[String]) -> Vec<String> {
    let present: std::collections::HashSet<&str> = names.iter().map(String::as_str).collect();
    let mut taken: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut out: Vec<String> = Vec::with_capacity(names.len());
    for id in order {
        if present.contains(id.as_str()) && taken.insert(id.clone()) {
            out.push(id.clone());
        }
    }
    for name in names {
        if !taken.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// The order file of the children dir `rel_dir` (a `…/<cdir>` path): in the dir
/// that holds it, beside that agent's `agent.yaml`. `None` when `rel_dir` is no
/// children dir.
#[must_use]
pub fn order_rel(rel_dir: &str, cdir: &str) -> Option<String> {
    let owner = rel_dir.strip_suffix(cdir)?;
    if !(owner.is_empty() || owner.ends_with('/')) {
        return None;
    }
    let owner = owner.trim_end_matches('/');
    Some(if owner.is_empty() {
        ORDER_FILE.to_string()
    } else {
        format!("{owner}/{ORDER_FILE}")
    })
}

/// The dir of the agent whose children dir holds `agent_root` (`<it>/<cdir>/<id>`);
/// `None` when `agent_root` sits in no children dir (a root).
#[must_use]
pub fn owner_dir<'a>(agent_root: &'a Path, cdir: &str) -> Option<&'a Path> {
    let kids = agent_root.parent()?;
    if !kids.ends_with(cdir) {
        return None;
    }
    kids.ancestors().nth(Path::new(cdir).components().count())
}

/// A record file's text → its mapping, or `None` when it is not one (corrupt,
/// empty, a scalar). Callers skip or reseed; nothing is repaired.
pub fn parse_record(raw: &str) -> Option<Map<String, Value>> {
    match crate::yaml_io::load(raw) {
        Ok(Value::Object(m)) => Some(m),
        _ => None,
    }
}

/// BOOT SWEEP: removes the leftovers of writes a crash cut short — every regular
/// file under `dir` (symlinks never followed) named `agent.yaml.tmp.<hex>` or
/// `children.yaml.tmp.<hex>`, the staging file of a record or of an order file. Any
/// other name (user files, a staged `lock.yaml` that another booting process may be
/// mid-acquire) is left alone. Returns how many files went; an entry that cannot be
/// removed is skipped (it is only debris).
pub fn sweep_tmp(dir: &Path) -> usize {
    let Ok(rd) = fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0;
    for entry in rd.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if kind.is_dir() {
            removed += sweep_tmp(&entry.path());
        } else if kind.is_file()
            && [RECORD_FILE, ORDER_FILE].iter().any(|staged| {
                name.strip_prefix(&format!("{staged}.tmp."))
                    .is_some_and(|h| !h.is_empty() && h.bytes().all(|b| b.is_ascii_hexdigit()))
            })
            && fs::remove_file(entry.path()).is_ok()
        {
            removed += 1;
        }
    }
    removed
}

/// An agent record as the mapping its `agent.yaml` holds (id, handler_module,
/// meta…, parent_id — the persisted key order).
#[must_use]
pub fn record_map(rec: &AgentRecord) -> Value {
    crate::jsonsafe::record_value(rec)
}

/// ONE STORE IO, THROUGH THE BATCH.
///
/// Every persistence byte — the record merge read, the record write, the blob
/// verbs — crosses [`store_read`] or [`store_write`],
/// each ONE call of the provider's handler as KERNEL BOOKKEEPING
/// ([`Kernel::bookkeeping`]): no gate, no call row, the handler run as the
/// provider with no origin.
///
/// THE SHAPE IS FIXED. A read sends no bytes — its row is the plain payload
/// and a watcher gets a text frame; only its REPLY carries a raw chunk. A write
/// names the `bytes` slot where the payload holds it
/// (`{type, path, bytes, truncate}`), so the row reads `bytes: {len: N}` in that
/// position.
///
/// The substrate reading and writing its OWN store is persistence bookkeeping,
/// not an agent reaching out — it never runs against a grant.
///
/// `Box::pin` breaks the async TYPE-recursion cycle: a persist (reached from
/// `send`'s dispatch) sends to the provider, whose dispatch could re-enter
/// `send`. Boxing erases the future type at this hop.
pub(crate) async fn store_read(
    kernel: &Arc<Kernel>,
    store_id: &AgentId,
    payload: Value,
) -> (Value, Option<bytes::Bytes>) {
    store_send(kernel, Item::new(store_id.clone(), payload)).await
}

/// The write half of [`store_read`]: `payload` names the `bytes` slot (null) in
/// its position; `body` is what fills it.
pub(crate) async fn store_write(
    kernel: &Arc<Kernel>,
    store_id: &AgentId,
    payload: Value,
    body: Vec<u8>,
) -> Value {
    store_send(
        kernel,
        Item::new(store_id.clone(), payload).with_binary_key("bytes", body),
    )
    .await
    .0
}

/// ONE call to the persistence provider — KERNEL BOOKKEEPING: the provider's
/// handler runs directly ([`Kernel::bookkeeping`]), not through a gated send. A
/// provider no longer in the tree answers the unknown-agent refusal.
async fn store_send(kernel: &Arc<Kernel>, item: Item) -> (Value, Option<bytes::Bytes>) {
    let Some(store) = kernel.agents.get(&item.target).map(|e| Arc::clone(&e)) else {
        return (crate::refusal::unknown_agent(item.target.as_str()), None);
    };
    let out = Box::pin(kernel.bookkeeping(&store, item.payload, item.binary)).await;
    // a store's chunk is the reply's `bytes` — one anywhere else is not a chunk
    (out.result, out.body.and_then(|b| b.into_at("bytes")))
}

/// The ROOT loader's persistence provider — [`find_store_for`] the
/// tree's root.
pub fn find_store(kernel: &Kernel) -> Option<AgentId> {
    find_store_for(kernel, &*kernel.root()?)
}

/// The disk dir a loader owns: a `root` meta overrides
/// the loader's own address, so a SESSION loader serves a sub-namespace. The
/// meta follows [`Kernel::record_root`] (`@state`, `@self`, else the work
/// folder) and is folded lexically; no meta is the loader's own address.
///
/// # Errors
/// The `root` meta names a folder the kernel has none of.
pub fn loader_dir(kernel: &Kernel, loader: &Agent) -> Result<PathBuf, String> {
    let meta = loader.meta.read().ok().and_then(|m| {
        m.get("root")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    });
    match meta {
        Some(raw) => {
            let (base, rel) = kernel.record_root(&raw, &loader.root_path)?;
            Ok(normalize_lexical(&base, Path::new(&rel)))
        }
        // Folded like the candidates in `find_store_for`, so a relative or `..`
        // state folder still compares and strips consistently. `root_path`
        // already holds the state folder: joining it again doubled a relative one.
        None => Ok(match kernel.state_dir() {
            Ok(_) => normalize_lexical(Path::new(""), &loader.root_path),
            Err(_) => loader.root_path.clone(),
        }),
    }
}

/// The children-container name a loader's records nest under:
/// its own `children_dir` meta, else the declared default.
#[must_use]
pub fn loader_children(loader: &Agent) -> String {
    crate::declared::record::children_dir(&loader.meta.read().expect("meta poisoned"))
}

/// A loader's persistence provider: the agent its record's `store_id` names, when that
/// agent sits in THIS LOADER'S SUBTREE and its `root` resolves to the loader's own dir
/// ([`loader_dir`]). Returns its id, or `None` when the record names none (or names one
/// that does not hold the loader's folder) — in which case that loader's records stay in
/// RAM. **No fallback** (the substrate never writes around a missing/sealed provider),
/// and never another loader's store.
pub fn find_store_for(kernel: &Kernel, loader: &Agent) -> Option<AgentId> {
    // Resolve LEXICALLY (absolutize + fold `.`/`..`) — no filesystem touch, so the check
    // holds before the dir exists. A loader with no folder has no store.
    let want = loader_dir(kernel, loader).ok()?;
    let named = loader
        .meta
        .read()
        .ok()?
        .get("store_id")
        .and_then(Value::as_str)
        .map(AgentId::from)?;
    let store = kernel.agents.get(&named).map(|e| Arc::clone(&e))?;
    // in the loader's own tree: its parents lead up to the loader
    let mut up = store.parent_id.clone();
    loop {
        match up {
            Some(p) if p == loader.id => break,
            Some(p) => up = kernel.agents.get(&p).and_then(|a| a.parent_id.clone()),
            None => return None,
        }
    }
    let r = store
        .meta
        .read()
        .ok()
        .and_then(|m| m.get("root").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_default();
    let (base, rel) = kernel.record_root(&r, &store.root_path).ok()?;
    (normalize_lexical(&base, Path::new(&rel)) == want).then_some(named)
}

/// An agent's dir RELATIVE to a loader's store root.
/// Both sides are folded lexically, and the
/// state folder is not joined (an agent's address already holds it), so a
/// relative `root` meta and an absolute agent address compare.
pub(crate) fn loader_reldir(kernel: &Kernel, loader: &Agent, abs: &Path) -> String {
    match (loader_dir(kernel, loader), kernel.state_dir()) {
        (Ok(dir), Ok(_)) => store_reldir(&dir, &normalize_lexical(Path::new(""), abs)),
        _ => store_reldir(&loader.root_path, abs),
    }
}

// ─── loud persistence ────────────────────────────────────────────
// A store that cannot hold the records, and every refused persist write, show
// up on stderr AND as `persistence.error` on the root reflect — and
// `persistence.provider` is reported only while writes land, never a silent
// RAM-only kernel.

/// The last refused/failed persist write PER LOADER — absent while its writes
/// land. Kept ON the kernel ([`Kernel::extension`]), with what the log already says of
/// each (loader, path): a write tried again and refused the same way is not said again.
#[derive(Default)]
pub struct PersistHealth(
    std::sync::Mutex<std::collections::HashMap<AgentId, Value>>,
    std::sync::Mutex<std::collections::HashMap<(AgentId, String), Value>>,
);

fn health(kernel: &Kernel) -> Arc<PersistHealth> {
    kernel.extension::<PersistHealth>("persistence.health")
}

/// The failing write the ROOT loader's reflect names under
/// `persistence.error`, if any.
#[must_use]
pub fn persist_error(kernel: &Kernel) -> Option<Value> {
    let root = kernel.root()?;
    health(kernel)
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&root.id)
        .cloned()
}

/// A refused/failed persist write is LOUD: stderr, and `persistence.error` on
/// that loader (the root's reflect then reports no provider) until a write
/// lands again.
fn persist_failed(kernel: &Kernel, loader: &AgentId, store: &AgentId, path: &str, why: &Value) {
    let msg = match why {
        Value::Object(o) => o.get("error").cloned().unwrap_or_else(|| why.clone()),
        other => other.clone(),
    };
    let said = health(kernel)
        .1
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert((loader.clone(), path.to_string()), msg.clone());
    if said.as_ref() != Some(&msg) {
        crate::elog!(
            "  [{loader}] persist through {} failed: {path}: {msg}",
            fantastic_bundle::quote_str(&store.0)
        );
    }
    health(kernel)
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(
            loader.clone(),
            serde_json::json!({"store": store.0, "path": path, "error": msg}),
        );
}

fn persist_landed(kernel: &Kernel, loader: &AgentId, path: &str) {
    health(kernel)
        .1
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&(loader.clone(), path.to_string()));
    health(kernel)
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(loader);
}

/// A dir went: what was said of ITS removal is over, not what another write failed with.
fn removal_landed(kernel: &Kernel, loader: &AgentId, path: &str) {
    let h = health(kernel);
    h.1.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&(loader.clone(), path.to_string()));
    let mut last =
        h.0.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
    if last.get(loader).is_some_and(|e| e["path"] == path) {
        last.remove(loader);
    }
}

/// A reply that failed: not an object, or an object with a truthy `error`.
fn write_failed(r: &Value) -> bool {
    match r {
        Value::Object(_) => crate::refusal::is_refused(r),
        _ => true,
    }
}

/// Does a store's `allow` list expose `path` (a listed path, or under a listed
/// directory)? The file_bridge's own rule, read off its record.
fn covers(allow: Option<&Value>, path: &str) -> bool {
    allow.and_then(Value::as_array).is_some_and(|items| {
        items.iter().filter_map(Value::as_str).any(|s| {
            if fantastic_bundle::is_absolute(s) {
                return false;
            }
            let e = normalize_lexical(
                Path::new("/"),
                Path::new(if s.is_empty() { "." } else { s }),
            );
            let e = wire_path(e.strip_prefix("/").unwrap_or(&e));
            e.is_empty() || e == path || path.starts_with(&format!("{e}/"))
        })
    })
}

/// At a watching loader's boot: the named store whose `allow` does not
/// expose the records (`agent.yaml`, the children's order and the children dir)
/// would refuse every write — say so now. Runs for EVERY watching
/// loader against its own store.
pub fn check_store_allow(kernel: &Kernel, loader: &Agent) {
    let Some(store_id) = find_store_for(kernel, loader) else {
        return;
    };
    let allow = kernel
        .agents
        .get(&store_id)
        .and_then(|a| a.meta.read().ok().and_then(|m| m.get("allow").cloned()));
    // The loader's own
    // children-dir name, not a literal.
    let children = loader_children(loader);
    let missing: Vec<&str> = [RECORD_FILE, ORDER_FILE, children.as_str()]
        .into_iter()
        .filter(|p| !covers(allow.as_ref(), p))
        .collect();
    if !missing.is_empty() {
        persist_failed(
            kernel,
            &loader.id,
            &store_id,
            &missing.join(", "),
            &Value::String(crate::refusal::text(
                "persist.allow_hides_records",
                &[(
                    "allow",
                    &fantastic_bundle::py_repr_value(allow.as_ref().unwrap_or(&Value::Null)),
                )],
            )),
        );
    }
}

/// Absolutize `p` against `base` and fold `.`/`..` lexically (no filesystem
/// access). Both sides of the store match go through this so a relative
/// `.fantastic` and an absolute workdir compare equal deterministically.
fn normalize_lexical(base: &Path, p: &Path) -> PathBuf {
    use std::path::Component;
    let joined = if p.is_absolute() {
        p.to_path_buf()
    } else {
        base.join(p)
    };
    let mut out: Vec<Component> = Vec::new();
    for c in joined.components() {
        match c {
            Component::ParentDir => {
                if matches!(out.last(), Some(Component::Normal(_))) {
                    out.pop();
                } else {
                    out.push(c);
                }
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out.iter().collect()
}

/// An agent's dir RELATIVE to the loader's store root. The root
/// loader itself → `""` (its `agent.yaml` sits at the provider root); a child →
/// `agents/<id>` (recursively), `/`-separated on every OS — it is a wire path.
/// Both paths share the same base, so this is a plain prefix-strip (no
/// canonicalization).
pub fn store_reldir(store_root: &Path, agent_root: &Path) -> String {
    match agent_root.strip_prefix(store_root) {
        Ok(rel) => wire_path(rel),
        Err(_) => agent_root.to_string_lossy().into_owned(),
    }
}

/// A relative path as the wire spells it: its parts joined with `/` on every OS.
fn wire_path(rel: &Path) -> String {
    rel.components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// `read_stream` a store-relative path through the provider, PUMPED TO EOF,
/// returning the raw bytes (empty on any error / missing file).
///
/// To EOF, not one chunk. The provider's default stream length is 64 KiB, so a
/// single read silently TRUNCATED anything larger — and for a record that meant
/// `serde_json` failed on the fragment, the merge fell back to an empty map, and
/// every non-kernel key already on disk was quietly dropped on the next write.
/// A partial read that looks like a successful one is the worst shape available.
pub async fn read_via_store(kernel: &Arc<Kernel>, store_id: &AgentId, path: &str) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    let mut offset: u64 = 0;
    loop {
        let (meta, body) = store_read(
            kernel,
            store_id,
            serde_json::json!({"type": "read_stream", "path": path, "offset": offset}),
        )
        .await;
        if meta.get("error").is_some() {
            return Vec::new();
        }
        if let Some(b) = body {
            out.extend_from_slice(&b);
        }
        // `eof` is part of a `read_stream` reply: a reply without it is no read.
        let Some(eof) = meta.get("eof").and_then(Value::as_bool) else {
            return Vec::new();
        };
        let next = meta.get("next_offset").and_then(Value::as_u64);
        match next {
            Some(n) if !eof && n > offset => offset = n,
            _ => return out,
        }
    }
}

/// A fresh 8-hex-char tmp suffix beside the target, drawn from the
/// same OS CSPRNG `lifecycle::mint_id`/`mint_guid` use.
fn mint_tmp_suffix() -> String {
    crate::lifecycle::hex(&crate::lifecycle::os_random(4))
}

/// Persist an agent's record onto its per-agent `agent.yaml` ("dirty binding"):
/// the in-RAM agent and the on-disk file aren't strictly coupled; this brings the
/// file up to date for the kernel-managed fields, leaving every other field
/// alone. The write goes **THROUGH the discovered `file_bridge` provider's
/// `write_stream`** — the substrate owns no `fs` surface of its own here.
///
/// Behaviour:
/// - **InMemory mode** → no-op (no filesystem at all)
/// - **Ephemeral agent** → no-op (per-process composition; never persists)
/// - **No provider wired** → no-op (RAM; lost on restart until a store is wired)
/// - **Provider wired** → `read_stream` the existing YAML (to eof),
///   MERGE the agent's `record()` fields over it (overwriting only those keys,
///   leaving unknown keys + sidecars untouched), `write_stream` the merged
///   YAML to a TMP sibling and `rename` it over `agent.yaml`. If the
///   provider refuses (sealed, unexposed) the write doesn't land — NO fallback
///   — and the refusal is LOUD (`persist_failed`). `yaml_io.dump(record)`
///   bytes, exact.
///
/// `Ok(true)` only when the record LANDED (written and renamed).
/// Nothing that follows
/// a landed write runs for a failed one.
pub async fn persist(kernel: &Arc<Kernel>, loader: &Agent, agent: &Agent) -> KernelResult<bool> {
    let landed = persist_over(kernel, loader, agent, true, None).await;
    Ok(landed)
}

/// [`persist`], merged over the file that is there (`merge`), or in its place: the file of
/// a deleted agent whose id was made again before its folder went is not the new agent's.
/// `can` goes to the file in place of the record's own ([`lines_for_disk`]).
///
/// `true` when the record landed.
async fn persist_over(
    kernel: &Arc<Kernel>,
    loader: &Agent,
    agent: &Agent,
    merge: bool,
    can: Option<&Map<String, Value>>,
) -> bool {
    if kernel.storage.is_in_memory() || agent.ephemeral {
        return false;
    }
    let Some(store_id) = find_store_for(kernel, loader) else {
        return false; // RAM — nothing wired.
    };
    let reldir = loader_reldir(kernel, loader, &agent.root_path);
    let af = if reldir.is_empty() {
        RECORD_FILE.to_string()
    } else {
        format!("{reldir}/{RECORD_FILE}")
    };
    // Merge: the WHOLE document through the provider (paged to eof; one
    // chunk would lose every key of a record over 64 KiB), then overlay
    // the kernel-managed keys.
    let existing = if merge {
        read_via_store(kernel, &store_id, &af).await
    } else {
        Vec::new()
    };
    let mut on_disk: Map<String, Value> = std::str::from_utf8(&existing)
        .ok()
        .and_then(parse_record)
        .unwrap_or_default();
    let record_json = crate::jsonsafe::record_value(&agent.record());
    if let Value::Object(record_map) = record_json {
        for (k, v) in record_map {
            on_disk.insert(k, v);
        }
    }
    if let Some(can) = can {
        // none at all needs no empty `can`; one on the file is overwritten
        if !can.is_empty() || on_disk.contains_key("can") {
            on_disk.insert("can".to_string(), Value::Object(can.clone()));
        }
    }
    // Records persist AS-IS — a single write of the merged JSON. There is no
    // `code` field to lift out to a `main.py` sidecar any more: a durable program
    // is a FILE some process (or a `write_stream`) put on disk, not a record field.
    let body = crate::yaml_io::dump(&Value::Object(on_disk));
    if !replace_via_store(kernel, &loader.id, &store_id, &af, body.into_bytes()).await {
        return false;
    }
    persist_landed(kernel, &loader.id, &af);
    true
}

/// Write `body` over the store-relative `path` THROUGH the provider: a TMP sibling
/// first, then a `rename` onto `path`. `false` — and LOUD (`persist_failed`) — when
/// either step was refused; the previous file is then untouched.
async fn replace_via_store(
    kernel: &Arc<Kernel>,
    loader: &AgentId,
    store_id: &AgentId,
    path: &str,
    body: Vec<u8>,
) -> bool {
    let tmp = format!("{path}.tmp.{}", mint_tmp_suffix());
    let write_meta = store_write(
        kernel,
        store_id,
        serde_json::json!({"type": "write_stream", "path": tmp, "bytes": null, "truncate": true}),
        body,
    )
    .await;
    if write_failed(&write_meta) {
        // Leave the previous file untouched.
        persist_failed(kernel, loader, store_id, path, &write_meta);
        drop_tmp(kernel, store_id, tmp).await;
        return false;
    }
    // `rename` is a TEXT-channel verb (`fantastic-file`'s stream verbs live on
    // the text channel; no blob rides this call) — the leg's one atomic op.
    let moved = store_send(
        kernel,
        Item::new(
            store_id.clone(),
            serde_json::json!({"type": "rename", "old_path": tmp, "new_path": path}),
        ),
    )
    .await
    .0;
    if write_failed(&moved) {
        persist_failed(kernel, loader, store_id, path, &moved);
        drop_tmp(kernel, store_id, tmp).await;
        return false;
    }
    true
}

/// The staging file of a write that failed goes: the next try takes a new name, so on a
/// full disk they would pile up. The write's own refusal is already said; a store that
/// refuses this too (or never made the file) adds nothing to it.
async fn drop_tmp(kernel: &Arc<Kernel>, store_id: &AgentId, tmp: String) {
    let _ = store_send(
        kernel,
        Item::new(
            store_id.clone(),
            serde_json::json!({"type": "delete", "path": tmp}),
        ),
    )
    .await;
}

/// The store-relative order file of the agent at `reldir` ([`ORDER_FILE`]).
fn order_path(reldir: &str) -> String {
    if reldir.is_empty() {
        ORDER_FILE.to_string()
    } else {
        format!("{reldir}/{ORDER_FILE}")
    }
}

/// A CREATE TAKES ITS PLACE: `agent` put last in its parent's order file, through
/// the loader's store, once its record is there — a restart then walks the
/// children in the order they were made. `true` when the order landed, or there is
/// none to keep (in memory, ephemeral, no store, a parent no longer live).
async fn place_last(kernel: &Arc<Kernel>, loader: &Agent, agent: &Agent) -> bool {
    if kernel.storage.is_in_memory() || agent.ephemeral {
        return true;
    }
    let Some(store_id) = find_store_for(kernel, loader) else {
        return true;
    };
    let parent = agent
        .parent_id
        .as_ref()
        .and_then(|p| kernel.agents.get(p).map(|e| Arc::clone(&e)));
    let Some(parent) = parent.filter(|p| !p.ephemeral) else {
        return true;
    };
    let path = order_path(&loader_reldir(kernel, loader, &parent.root_path));
    let raw = read_via_store(kernel, &store_id, &path).await;
    let body = if raw.is_empty() {
        // NO ORDER FILE YET: the siblings made before it (the tree's order, as the boot
        // walked them) keep their places ahead of it
        let present: Vec<String> = parent
            .children_snapshot()
            .iter()
            .take_while(|c| c.id != agent.id)
            .filter(|c| !c.ephemeral)
            .map(|c| c.id.0.clone())
            .collect();
        order_first(&present, &agent.id.0)
    } else {
        order_with(&String::from_utf8_lossy(&raw), &agent.id.0)
    };
    if !replace_via_store(kernel, &loader.id, &store_id, &path, body.into_bytes()).await {
        return false;
    }
    persist_landed(kernel, &loader.id, &path);
    true
}

/// Remove an agent's dir THROUGH the named provider (the `delete` verb is
/// recursive). Never removes the root (`reldir == ""`). No-op without a provider
/// (the dir, if any, was never the substrate's to remove).
pub async fn forget(kernel: &Arc<Kernel>, loader: &Agent, agent: &Agent) -> KernelResult<()> {
    if kernel.storage.is_in_memory() || agent.ephemeral {
        return Ok(());
    }
    forget_path(kernel, loader, &agent.root_path).await;
    Ok(())
}

/// [`forget`] by PATH — what the record writer holds for an agent that has
/// already left the index. `false` when the store could not remove the dir: it may
/// still hold the record. A dir that was gone already is removed.
pub async fn forget_path(kernel: &Arc<Kernel>, loader: &Agent, agent_root: &Path) -> bool {
    if kernel.storage.is_in_memory() {
        return true;
    }
    let Some(store_id) = find_store_for(kernel, loader) else {
        return true;
    };
    let reldir = loader_reldir(kernel, loader, agent_root);
    if reldir.is_empty() {
        return true; // never remove the root
    }
    let out = store_send(
        kernel,
        Item::new(
            store_id.clone(),
            // `recursive` is REQUIRED: an agent's dir holds `agent.yaml` (and any
            // sidecars), and a bare `delete` on a populated dir refuses
            // (the call always passes it).
            serde_json::json!({"type": "delete", "path": reldir, "recursive": true}),
        ),
    )
    .await
    .0;
    if out.as_object().is_some() && crate::refusal::is_refused(&out) {
        persist_failed(kernel, &loader.id, &store_id, &reldir, &out);
        return out.get("reason").and_then(Value::as_str) == Some(crate::refusal::NOT_FOUND);
    }
    removal_landed(kernel, &loader.id, &reldir);
    // OUT OF ITS PARENT'S ORDER. A parent whose own dir went first has no order
    // file left to name it, and nothing is written there (a write would make the
    // dir again).
    let (Some(owner), Some(id)) = (
        owner_dir(agent_root, &loader_children(loader)),
        agent_root.file_name().and_then(|n| n.to_str()),
    ) else {
        return true;
    };
    let path = order_path(&loader_reldir(kernel, loader, owner));
    let raw = read_via_store(kernel, &store_id, &path).await;
    if let Some(body) = order_without(&String::from_utf8_lossy(&raw), id) {
        replace_via_store(kernel, &loader.id, &store_id, &path, body.into_bytes()).await;
    }
    true
}

/// The tree walks' path resolution: `rel` resolved under the
/// resolved `root` ([`fantastic_bundle::realpath`] — `..` and every symlink,
/// dangling or not, followed). The walk opens only through `file_bridge.fs`,
/// so a path that lands outside refuses — loud — with `fs`'s own text: an
/// escaping `children_dir`, or an entry (or its `agent.yaml`) linked outside.
///
/// # Errors
/// `fs: path '<rel>' escapes root` — a `ValueError` text; the cwd's
/// `OSError` text when a relative root cannot absolutize
/// ([`fantastic_bundle::realpath`]).
pub(crate) fn clamp(root: &Path, rel: &str) -> Result<PathBuf, String> {
    let escapes = || {
        crate::refusal::text(
            "persistence.escapes_root",
            &[("path", &fantastic_bundle::quote_str(rel))],
        )
    };
    let root_p = fantastic_bundle::realpath(root)?;
    if fantastic_bundle::is_absolute(rel) {
        return Err(escapes());
    }
    let target = if rel.is_empty() {
        root_p.clone()
    } else {
        fantastic_bundle::realpath(&root_p.join(rel))?
    };
    if !target.starts_with(&root_p) {
        // the two paths said, LOUD: the `fs` text names neither
        crate::elog!(
            "  [fs] {} resolved to {} — not under {}",
            fantastic_bundle::quote_str(rel),
            target.display(),
            root_p.display()
        );
        return Err(escapes());
    }
    Ok(target)
}

/// Read a record under the clamp: one `agent.yaml` (`rel` under `root`)
/// → its mapping, `None` when absent, unreadable or not a mapping. A file that is
/// THERE but gives no record is said in the log and added to `unread` (its path and
/// why). The clamp is OUTSIDE the error handling, so a path that escapes refuses.
///
/// # Errors
/// [`clamp`]'s text.
pub(crate) fn read_record_clamped(
    root: &Path,
    rel: &str,
    unread: &mut Vec<String>,
) -> Result<Option<Map<String, Value>>, String> {
    let path = clamp(root, rel)?;
    let why = match fs::read_to_string(&path) {
        Ok(raw) => match crate::yaml_io::load(&raw) {
            Ok(Value::Object(m)) => return Ok(Some(m)),
            Ok(_) => crate::refusal::text("persistence.not_a_mapping", &[]),
            Err(e) => e,
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        // a plain file beside the agents' folders holds no record
        Err(e) if e.kind() == std::io::ErrorKind::NotADirectory => return Ok(None),
        Err(e) => e.to_string(),
    };
    let said = format!("{}: {why}", path.display());
    crate::elog!("  [kernel] a record cannot be read: {said}");
    unread.push(said);
    Ok(None)
}

/// The records under `rel_dir`, depth-first in CREATION ORDER (the dir's
/// [`ORDER_FILE`]; the names it does not hold follow, in name order), each
/// `parent_id` set from its DISK POSITION; corrupt siblings skip, each added to
/// `unread` ([`read_record_clamped`]). Every path is
/// [`clamp`]ed under `root_dir` exactly where `fs` clamps it.
///
/// # Errors
/// [`clamp`]'s text, for the first path that escapes `root_dir`.
pub(crate) fn walk_tree(
    root_dir: &Path,
    rel_dir: &str,
    parent_id: &Value,
    out: &mut Vec<Value>,
    cdir: &str,
    unread: &mut Vec<String>,
) -> Result<(), String> {
    let abs = clamp(root_dir, rel_dir)?;
    if !abs.is_dir() {
        return Ok(());
    }
    let Ok(rd) = fs::read_dir(&abs) else {
        return Ok(());
    };
    let mut names: Vec<String> = rd
        .flatten()
        .filter_map(|e| e.file_name().to_str().map(str::to_string))
        .collect();
    names.sort();
    let order = match order_rel(rel_dir, cdir) {
        Some(rel) => fs::read_to_string(clamp(root_dir, &rel)?)
            .map(|raw| parse_order(&raw))
            .unwrap_or_default(),
        None => Vec::new(),
    };
    for name in in_order(names, &order) {
        let rel = format!("{rel_dir}/{name}");
        let Some(mut rec) = read_record_clamped(root_dir, &format!("{rel}/{RECORD_FILE}"), unread)?
        else {
            continue; // absent or corrupt sibling → skip
        };
        rec.insert("parent_id".to_string(), parent_id.clone());
        let id = rec.get("id").cloned().unwrap_or(Value::Null);
        out.push(Value::Object(rec));
        walk_tree(root_dir, &format!("{rel}/{cdir}"), &id, out, cdir, unread)?;
    }
    Ok(())
}

/// A loader's PERSISTED records → `{id: parent_id}`, the parent taken from DISK
/// POSITION under `root_dir` (authoritative, as the loader's `read_tree` does): a record
/// directly under `<root_dir>/<children_dir>` is parented to the loader itself.
/// A record the host never runs — a federated kernel's, sent through a bridge —
/// exists only here, so a walk that stops at the live tree loses every record
/// nested under it.
///
/// # Errors
/// [`clamp`]'s text — the walk refuses where the `fs` clamp does.
pub fn disk_parents(
    root_dir: &Path,
    children_dir: &str,
    loader_id: &str,
) -> Result<std::collections::HashMap<String, Option<String>>, String> {
    let mut out = Vec::new();
    walk_tree(
        root_dir,
        children_dir,
        &Value::from(loader_id),
        &mut out,
        children_dir,
        &mut Vec::new(),
    )?;
    Ok(out
        .into_iter()
        .filter_map(|r| {
            let id = r.get("id")?.as_str()?.to_string();
            let parent = r
                .get("parent_id")
                .and_then(Value::as_str)
                .map(str::to_string);
            Some((id, parent))
        })
        .collect())
}

/// WHERE A RECORD REALLY IS, for one loader: the LIVE tree first, then the
/// loader's persisted records (read from disk once, on first need).
pub struct RecordPlaces<'a> {
    kernel: &'a Kernel,
    root_dir: PathBuf,
    children_dir: String,
    loader_id: String,
    disk: Option<std::collections::HashMap<String, Option<String>>>,
}

impl<'a> RecordPlaces<'a> {
    /// The places a loader (`loader_id`, owning `root_dir`, children under
    /// `children_dir`) knows.
    #[must_use]
    pub fn new(
        kernel: &'a Kernel,
        root_dir: PathBuf,
        children_dir: String,
        loader_id: String,
    ) -> Self {
        Self {
            kernel,
            root_dir,
            children_dir,
            loader_id,
            disk: None,
        }
    }

    /// `(known, parent)` for one id: the live tree, then the loader's persisted
    /// records. Unknown in both ⇒ `(false, None)` — the caller decides; nothing is
    /// guessed.
    ///
    /// # Errors
    /// [`disk_parents`]' clamp text.
    pub fn locate(&mut self, node: &str) -> Result<(bool, Option<String>), String> {
        if let Some(live) = self.kernel.agents.get(&AgentId::from(node)) {
            return Ok((true, live.parent_id.as_ref().map(|p| p.0.clone())));
        }
        if self.disk.is_none() {
            self.disk = Some(disk_parents(
                &self.root_dir,
                &self.children_dir,
                &self.loader_id,
            )?);
        }
        let disk = self.disk.as_ref().expect("filled above");
        Ok(match disk.get(node) {
            Some(parent) => (true, parent.clone()),
            None => (false, None),
        })
    }

    /// A record's on-disk dir under the loader's root, by walking its parent
    /// chain where it really is (live, then disk) — so a record nested 2+ levels
    /// under a federated record lands where it belongs. A record that already
    /// exists keeps ITS position; `payload_parent` places only a NEW one.
    ///
    /// # Errors
    /// [`disk_parents`]' clamp text.
    pub fn resolve(&mut self, id: &str, payload_parent: Option<&str>) -> Result<PathBuf, String> {
        let mut parts: Vec<String> = vec![id.to_string()];
        let (known, mut pid) = self.locate(id)?;
        if !known {
            pid = payload_parent.map(str::to_string);
        }
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        while let Some(p) = pid {
            if p.is_empty() || p == self.loader_id || !seen.insert(p.clone()) {
                break;
            }
            parts.push(p.clone());
            pid = self.locate(&p)?.1;
        }
        let mut path = self.root_dir.clone();
        for part in parts.iter().rev() {
            path = path.join(&self.children_dir).join(part);
        }
        Ok(path)
    }
}

/// Convenience: write a record to a specific path. Used by tests that
/// stage `.fantastic/` layouts without going through `Agent::new`.
pub fn write_record_at(path: &Path, rec: &AgentRecord) -> KernelResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| KernelError::Persistence {
            path: parent.to_path_buf(),
            source: e,
        })?;
    }
    let body = crate::yaml_io::dump(&crate::jsonsafe::record_value(rec));
    fs::write(path, body).map_err(|e| KernelError::Persistence {
        path: path.to_path_buf(),
        source: e,
    })?;
    Ok(())
}

/// Read an `agent.yaml` from `path` if it exists.
pub fn read_record_at(path: &Path) -> KernelResult<Option<AgentRecord>> {
    if !path.exists() {
        return Ok(None);
    }
    let raw = fs::read_to_string(path).map_err(|e| KernelError::Persistence {
        path: path.to_path_buf(),
        source: e,
    })?;
    let map = parse_record(&raw).ok_or_else(|| KernelError::CorruptRecord {
        path: path.to_path_buf(),
        reason: crate::refusal::text("persistence.not_a_mapping", &[]),
    })?;
    let rec: AgentRecord =
        serde_json::from_value(Value::Object(map)).map_err(|e| KernelError::CorruptRecord {
            path: path.to_path_buf(),
            reason: e.to_string(),
        })?;
    Ok(Some(rec))
}

/// The daemon lock's file name inside a kernel's state dir.
pub const LOCK_FILE: &str = "lock.yaml";

/// Standard relative path of the daemon lock from a workdir.
pub const LOCK_PATH: &str = ".fantastic/lock.yaml";

/// Standard relative path of the root agent's record from a workdir.
pub const ROOT_RECORD_PATH: &str = ".fantastic/agent.yaml";

/// Standard relative directory containing child records from a workdir.
pub const CHILDREN_DIR: &str = ".fantastic/agents";

/// Make `_unused` lint quiet — referenced by integration tests.
fn _path_constants_used() {
    let _ = (LOCK_PATH, ROOT_RECORD_PATH, CHILDREN_DIR);
    let _ = Map::<String, serde_json::Value>::new();
}

// ─── the RECORD persist_writer ─────────────────

/// The dirty queues the state-stream subscriber fills and the writer drains.
#[derive(Default)]
struct Dirty {
    /// Ordered set of ids to write.
    persist: Vec<AgentId>,
    /// id → dir to remove.
    forget: Vec<(AgentId, PathBuf)>,
    /// id → dir cache, so a REMOVED agent's path is still known.
    paths: std::collections::HashMap<AgentId, PathBuf>,
    /// Ids `added` since the writer started whose record no drain has taken
    /// yet: nothing of theirs is on disk, so their `removed` has no dir to
    /// forget. An id leaves the set the moment a drain takes its write (before
    /// the write lands), so a `removed` racing that write still forgets the dir.
    unwritten: std::collections::HashSet<AgentId>,
    /// Ids `added` whose place, last in their parent's order ([`ORDER_FILE`]), has
    /// not landed yet: their next landed record write puts them there.
    created: std::collections::HashSet<AgentId>,
    /// Ids whose LAST write did not land (queued again): what the flush judges the root's
    /// bound by, apart from every other record.
    failed: std::collections::HashSet<AgentId>,
    /// The `next_id` each record's last LANDED write carried, at least (read before the
    /// write; it only grows): the id bound the disk holds, apart from the meta in RAM.
    landed_next_id: std::collections::HashMap<AgentId, i64>,
}

/// A record as the state folder holds it, one of a deleted agent whose folder is not removed
/// yet too.
struct OnDisk {
    path: PathBuf,
    parent: Option<AgentId>,
    /// The `can` the file holds.
    can: Map<String, Value>,
    /// The file's `can` is not the agent's: some line waits for another record
    /// ([`lines_for_disk`]).
    short: bool,
}

/// What the state folder holds, by id. The drain's own, held for a whole drain.
type Disk = std::collections::HashMap<AgentId, OnDisk>;

/// A running record writer: the state-stream subscription plus the keepalive
/// task that debounces and flushes it.
///
/// KEEPALIVE, because the persistence writer must outlive the quiet phase of
/// `shutdown_agents` — it is what flushes what shutdown produced.
#[derive(Clone)]
pub struct PersistWriter {
    loader: AgentId,
    dirty: Arc<std::sync::Mutex<Dirty>>,
    /// ONE DRAIN AT A TIME: the debounced loop and every [`Self::flush`] hold
    /// it for a whole drain, and a flush waits its turn (FIFO).
    drain: Arc<tokio::sync::Mutex<Disk>>,
    wake: Arc<tokio::sync::Notify>,
    token: crate::kernel::SubscriberToken,
    task: crate::tasks::TaskId,
}

impl PersistWriter {
    /// Drain the dirty queues once — the test seam AND the loop's body.
    ///
    /// When it returns, every write that was dirty when it was called has
    /// LANDED — also the ones the debounced loop took first, so the caller finds
    /// the record on disk.
    ///
    /// `Err` when a record's write did not land: it is queued again (also when the
    /// flush is dropped part way), so the caller never takes a failed write as done.
    pub async fn flush(&self, kernel: &Arc<Kernel>) -> Result<(), String> {
        flush_records(kernel, &self.loader, &self.dirty, &self.drain).await
    }

    /// Mark one record dirty with NO state event and wake the writer — the
    /// root's id-block reservation inside the silent ledger flush.
    pub(crate) fn mark_dirty(&self, kernel: &Kernel, id: &AgentId) {
        if mark_persist(kernel, &self.dirty, id, false) {
            self.wake.notify_one();
        }
    }

    /// Whether `id`'s last write did not land (it is queued again).
    pub(crate) fn failed(&self, id: &AgentId) -> bool {
        self.dirty
            .lock()
            .expect("dirty poisoned")
            .failed
            .contains(id)
    }

    /// Wake the writer when some record's last write did not land.
    pub(crate) fn retry_failed(&self) {
        if !self.dirty.lock().expect("dirty poisoned").failed.is_empty() {
            self.wake.notify_one();
        }
    }

    /// The `next_id` the last landed write of `id`'s record carried, at least.
    pub(crate) fn landed_next_id(&self, id: &AgentId) -> Option<i64> {
        self.dirty
            .lock()
            .expect("dirty poisoned")
            .landed_next_id
            .get(id)
            .copied()
    }

    /// The ids queued for the next write — a test seam.
    #[cfg(test)]
    pub(crate) fn pending(&self) -> Vec<AgentId> {
        self.dirty.lock().expect("dirty poisoned").persist.clone()
    }

    /// Unsubscribe and stop the task. NO FINAL FLUSH HERE: `stop` runs
    /// mid-teardown, when the store may already be down — a `create_agent` +
    /// `update_agent` followed straight away by a shutdown reached this flush with
    /// the provider gone and the update never landed. The last write happens in
    /// the root's `flush_pending`, before the walk. The task ends between two drains,
    /// so no record is half written.
    pub async fn stop(self, kernel: &Arc<Kernel>) {
        if kernel.root().is_some_and(|r| r.id == self.loader) {
            kernel.clear_record_writer();
        }
        kernel.remove_state_subscriber(self.token);
        let _drain = self.drain.lock().await;
        kernel.tasks.stop_service(&self.task);
    }
}

/// Queue one live, non-ephemeral record for the writer — what an `added` /
/// `updated` event does. `false` when there is nothing to write.
fn mark_persist(
    kernel: &Kernel,
    dirty: &std::sync::Mutex<Dirty>,
    aid: &AgentId,
    added: bool,
) -> bool {
    let Some(agent) = kernel.agents.get(aid).map(|e| Arc::clone(&e)) else {
        return false;
    };
    if agent.ephemeral {
        return false;
    }
    let mut d = dirty.lock().expect("dirty poisoned");
    d.paths.insert(aid.clone(), agent.root_path.clone());
    // An `added` has nothing of its own on disk. A re-created id's old dir may still be
    // queued for removal: it stays queued, and the drain takes it out of the way of the
    // new record (`flush_records`).
    if added {
        d.unwritten.insert(aid.clone());
    }
    // a create (a re-created id too) goes last in its parent's order
    if added && !kernel.storage.is_in_memory() {
        d.created.insert(aid.clone());
    }
    if !d.persist.contains(aid) {
        d.persist.push(aid.clone());
    }
    true
}

/// Subscribe the loader to the kernel state stream and start the debounced
/// record writer.
///
/// NO PROVIDER ⇒ THE DIRTY SET SURVIVES. It returns BEFORE clearing the
/// queues when no store is wired, so everything created before the store exists
/// lands the moment one is.
pub fn install_persist_writer(kernel: &Arc<Kernel>, loader_id: &AgentId) -> PersistWriter {
    let dirty = Arc::new(std::sync::Mutex::new(Dirty::default()));
    let mut disk = Disk::new();
    {
        let mut d = dirty.lock().expect("dirty poisoned");
        for e in kernel.agents.iter() {
            if !e.value().ephemeral {
                d.paths.insert(e.key().clone(), e.value().root_path.clone());
                let there = OnDisk {
                    path: e.value().root_path.clone(),
                    parent: e.value().parent_id.clone(),
                    can: can_of(e.value()),
                    short: false,
                };
                disk.insert(e.key().clone(), there);
            }
        }
    }
    let wake = Arc::new(tokio::sync::Notify::new());
    let drain = Arc::new(tokio::sync::Mutex::new(disk));
    let k_sub = Arc::clone(kernel);
    let d_sub = Arc::clone(&dirty);
    let w_sub = Arc::clone(&wake);
    // the tree's changes alone: traffic is never built for the writer
    let token = kernel.add_lifecycle_subscriber(Arc::new(move |evt: &Value, _body| {
        let Some(aid) = evt.get("agent_id").and_then(Value::as_str) else {
            return;
        };
        if aid.is_empty() {
            return;
        }
        let aid = AgentId::from(aid);
        match evt.get("kind").and_then(Value::as_str) {
            Some(kind @ ("added" | "updated")) => {
                if !mark_persist(&k_sub, &d_sub, &aid, kind == "added") {
                    return;
                }
            }
            Some("removed") => {
                let mut d = d_sub.lock().expect("dirty poisoned");
                // a deleted agent's write outcome is no longer asked for
                d.failed.remove(&aid);
                d.landed_next_id.remove(&aid);
                d.created.remove(&aid);
                let Some(path) = d.paths.remove(&aid) else {
                    return;
                };
                d.persist.retain(|i| i != &aid);
                // Added and removed between two drains: no record was ever
                // written, so there is no dir to remove.
                if d.unwritten.remove(&aid) {
                    return;
                }
                d.forget.push((aid, path));
            }
            _ => return,
        }
        w_sub.notify_one();
    }));
    let k_run = Arc::clone(kernel);
    let d_run = Arc::clone(&dirty);
    let w_run = Arc::clone(&wake);
    let dr_run = Arc::clone(&drain);
    let l_run = loader_id.clone();
    let task = kernel.spawn_keepalive_task(loader_id, "persist_writer", async move {
        loop {
            w_run.notified().await;
            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            // a write that did not land is queued again and said by `persist`; the
            // next wake (a change, or the flusher once the store took its rows:
            // `Kernel::retry_records`) or the next flush writes it
            let _ = flush_records(&k_run, &l_run, &d_run, &dr_run).await;
        }
    });
    let writer = PersistWriter {
        loader: loader_id.clone(),
        dirty,
        drain,
        wake,
        token,
        task,
    };
    // A ONE-SHOT DRAINS SYNCHRONOUSLY. A `call` mode boots the root and
    // then awaits the flush before the process exits — the
    // debounce never ticks in that window. The kernel keeps the ROOT loader's
    // handle so a caller with no reference to the loader bundle can do the same;
    // another watching loader's writer is its own.
    if kernel.root().is_some_and(|r| r.id == *loader_id) {
        kernel.set_record_writer(writer.clone());
    }
    writer
}

/// What a drain took and has not written yet. CANCEL-SAFE: dropped before every
/// write landed (a timed-out flush drops the drain mid-loop), it puts the records
/// it did not write, and the dirs it did not remove, back at the FRONT of the dirty
/// queues, so the next drain writes them; nothing taken is lost.
struct Taken<'a> {
    dirty: &'a std::sync::Mutex<Dirty>,
    persist: std::collections::VecDeque<AgentId>,
    forget: std::collections::VecDeque<(AgentId, PathBuf)>,
}

impl Taken<'_> {
    /// Put `aid` at the front, when it is queued here or was queued since.
    fn first(&mut self, aid: &AgentId) {
        let mut d = self.dirty.lock().expect("dirty poisoned");
        let queued = d.persist.len();
        d.persist.retain(|i| i != aid);
        let since = d.persist.len() < queued;
        drop(d);
        if since || self.persist.contains(aid) {
            self.persist.retain(|i| i != aid);
            self.persist.push_front(aid.clone());
        }
    }

    /// Queue `aid` again (its write did not land).
    fn requeue(&self, aid: AgentId) {
        let mut d = self
            .dirty
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !d.persist.contains(&aid) {
            d.persist.push(aid);
        }
    }
}

impl Drop for Taken<'_> {
    fn drop(&mut self) {
        if self.persist.is_empty() && self.forget.is_empty() {
            return;
        }
        let mut d = self
            .dirty
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // marked again since the drain took them: queued once, in the taken order
        d.persist.retain(|i| !self.persist.contains(i));
        let back: Vec<AgentId> = self.persist.drain(..).chain(d.persist.drain(..)).collect();
        d.persist = back;
        let newer = std::mem::take(&mut d.forget);
        d.forget = self.forget.drain(..).chain(newer).collect();
    }
}

/// One drain of the dirty queues. `Err` names the records whose write did not land
/// (a store that refused or failed): they are queued again, and the next drain
/// writes them. No store wired: the queues stay queued, and that is `Ok` (nothing
/// is written anywhere, so nothing is claimed).
///
/// THE DISK LOADS AFTER EVERY WRITE, for a kill at any point: a line that names no agent
/// there, or is over what its parent's record there holds, refuses the next start (#918).
/// So a record goes with the lines that fit the other records as they are on disk now
/// ([`lines_for_disk`]), and again once one it waited for landed; and a deleted agent's
/// folder goes only once no record on disk names it ([`remove_unnamed`]).
async fn flush_records(
    kernel: &Arc<Kernel>,
    loader_id: &AgentId,
    dirty: &Arc<std::sync::Mutex<Dirty>>,
    drain: &tokio::sync::Mutex<Disk>,
) -> Result<(), String> {
    // ONE DRAIN AT A TIME, held across the writes: a drain that took the queues
    // is finished before the next one looks at them.
    let mut disk = drain.lock().await;
    // THE LOADER'S OWN STORE. NO PROVIDER ⇒
    // the queues stay queued.
    let Some(loader) = kernel.agents.get(loader_id).map(|e| Arc::clone(&e)) else {
        return Ok(());
    };
    if find_store_for(kernel, &loader).is_none() {
        return Ok(());
    }
    let mut taken = {
        let mut d = dirty.lock().expect("dirty poisoned");
        Taken {
            dirty,
            persist: std::mem::take(&mut d.persist).into(),
            forget: std::mem::take(&mut d.forget).into(),
        }
    };
    let mut failed: Vec<AgentId> = Vec::new();
    // the deleted agents whose folder the store could not remove
    let mut kept: Vec<AgentId> = Vec::new();
    loop {
        loop {
            // THE LOADER'S OWN RECORD FIRST (#1420), also when it was queued since this drain
            // began: the root's holds the bound rows wait for. Not one that failed here.
            if !failed.contains(loader_id) {
                taken.first(loader_id);
            }
            let Some(aid) = taken.persist.front().cloned() else {
                break;
            };
            let Some(agent) = kernel.agents.get(&aid).map(|e| Arc::clone(&e)) else {
                taken.persist.pop_front();
                let mut d = dirty.lock().expect("dirty poisoned");
                d.failed.remove(&aid);
                d.landed_next_id.remove(&aid);
                continue;
            };
            if agent.ephemeral {
                taken.persist.pop_front();
                continue;
            }
            dirty.lock().expect("dirty poisoned").unwritten.remove(&aid);
            // THE ID MADE AGAIN before its old folder went: in the same place, the new
            // record is written in place of the old one, never merged over it; in another,
            // the old folder goes first, so the disk never holds the id twice
            let elsewhere = |t: &Taken| {
                let mut old = t.forget.iter();
                old.any(|(i, p)| *i == aid && *p != agent.root_path)
            };
            if elsewhere(&taken) {
                remove_unnamed(kernel, &loader, &mut disk, &mut taken, &mut kept).await;
            }
            let remade = taken.forget.iter().any(|(i, _)| *i == aid);
            // read BEFORE the write: the record it writes carries this bound or a later one
            let next_id = agent
                .meta
                .read()
                .expect("meta poisoned")
                .get("next_id")
                .and_then(Value::as_i64);
            let can = lines_for_disk(kernel, &disk, &agent);
            // still at the front while it is written: a drain cut here puts it back
            let mut landed = !elsewhere(&taken)
                && persist_over(kernel, &loader, &agent, !remade, Some(&can)).await;
            if landed {
                taken.forget.retain(|(i, _)| *i != aid);
                note_landed(kernel, loader_id, &mut disk, &agent, can);
            }
            // A CREATE'S PLACE, once its record is there: a place that did not land is
            // the write not landing (queued again, record and place)
            if landed && dirty.lock().expect("dirty poisoned").created.contains(&aid) {
                landed = place_last(kernel, &loader, &agent).await;
                if landed {
                    dirty.lock().expect("dirty poisoned").created.remove(&aid);
                }
            }
            taken.persist.pop_front();
            if !landed && !kernel.storage.is_in_memory() {
                dirty
                    .lock()
                    .expect("dirty poisoned")
                    .failed
                    .insert(aid.clone());
                taken.requeue(aid.clone());
                failed.push(aid);
            } else {
                let mut d = dirty.lock().expect("dirty poisoned");
                d.failed.remove(&aid);
                if let (true, Some(n)) = (landed, next_id) {
                    let at = d.landed_next_id.entry(aid.clone()).or_insert(n);
                    *at = (*at).max(n);
                }
            }
            queue_waiting(kernel, &disk, &mut taken, &failed);
        }
        // a folder gone may be what a record's line waited for
        remove_unnamed(kernel, &loader, &mut disk, &mut taken, &mut kept).await;
        queue_waiting(kernel, &disk, &mut taken, &failed);
        if taken.persist.is_empty() {
            break;
        }
    }
    // a folder still named, or not removed, stays queued (`Taken`'s drop)
    kept.retain(|id| !failed.contains(id));
    failed.append(&mut kept);
    if failed.is_empty() {
        return Ok(());
    }
    let ids: Vec<&str> = failed.iter().map(AgentId::as_str).collect();
    Err(crate::refusal::text(
        "persistence.records_not_written",
        &[("ids", &ids.join(", "))],
    ))
}

/// The record of `agent` landed with the lines `can`.
fn note_landed(
    kernel: &Kernel,
    loader: &AgentId,
    disk: &mut Disk,
    agent: &Agent,
    can: Map<String, Value>,
) {
    let all = can_of(agent);
    let short = can != all;
    let was_short = disk.get(&agent.id).is_some_and(|r| r.short);
    if short && !was_short {
        let absent: Vec<&str> = all
            .keys()
            .map(String::as_str)
            .filter(|t| *t != "$parent" && !can.contains_key(*t))
            .filter(|t| !kernel.agents.contains_key(&AgentId::from(*t)))
            .collect();
        if !absent.is_empty() {
            crate::elog!(
                "  [{loader}] the lines of {} on {} are not written: there is no such agent",
                agent.id,
                absent.join(", ")
            );
        }
    }
    let there = OnDisk {
        path: agent.root_path.clone(),
        parent: agent.parent_id.clone(),
        can,
        short,
    };
    disk.insert(agent.id.clone(), there);
}

/// Queue the records on disk without all their lines that can go with others now. Not one
/// whose write failed in this drain: it is queued for the next.
fn queue_waiting(kernel: &Kernel, disk: &Disk, taken: &mut Taken<'_>, failed: &[AgentId]) {
    for (id, r) in disk.iter().filter(|(_, r)| r.short) {
        if taken.persist.contains(id) || failed.contains(id) {
            continue;
        }
        let Some(agent) = kernel.agents.get(id).map(|e| Arc::clone(&e)) else {
            continue;
        };
        if agent.root_path == r.path && lines_for_disk(kernel, disk, &agent) != r.can {
            taken.persist.push_back(id.clone());
        }
    }
}

/// The agent's `can`, empty when it has none.
fn can_of(agent: &Agent) -> Map<String, Value> {
    let meta = agent.meta.read().expect("meta poisoned");
    let can = meta.get("can").and_then(Value::as_object);
    can.cloned().unwrap_or_default()
}

/// Where a line's target is: its folder on disk, else the one it will have. `None` for
/// `$parent` and for an agent this runtime skipped.
fn place_of(kernel: &Kernel, disk: &Disk, t: &str) -> Option<PathBuf> {
    let id = AgentId::from(t);
    let there = disk.get(&id).map(|r| r.path.clone());
    there.or_else(|| kernel.agents.get(&id).map(|a| a.root_path.clone()))
}

/// Does `can` hold every line of `all` on an agent that is there?
fn has_all(kernel: &Kernel, can: &Map<String, Value>, all: &Map<String, Value>) -> bool {
    all.iter().all(|(t, entry)| {
        can.get(t) == Some(entry)
            || (t != "$parent" && !kernel.agents.contains_key(&AgentId::from(t.as_str())))
    })
}

/// THE LINES `agent`'S RECORD CAN GO WITH, next to the records on disk now, so the next
/// start takes them all (`check_live`):
///
/// - a line on an agent whose own record is not there is left off; one the file holds
///   already on an agent not in the tree stays, its record may be one this runtime skipped;
/// - a line its parent's record there does not hold yet is left off, verb by verb;
/// - a line taken away stays while the record of an agent right under it still needs it.
///
/// What is left off or kept makes the record `short`: it is written again when the record it
/// waits for landed ([`queue_waiting`]).
fn lines_for_disk(kernel: &Kernel, disk: &Disk, agent: &Agent) -> Map<String, Value> {
    use crate::authz::glue::{covers, narrows, within_cap};
    use crate::authz::solver::lines_of;
    use crate::authz::{Level, Line, Target};
    let all = can_of(agent);
    let none = Map::new();
    let was = disk.get(&agent.id);
    let old = was.map_or(&none, |r| &r.can);
    if all.is_empty() && old.is_empty() {
        return none;
    }
    let one = |t: &str, level: &str, slot: &Value| {
        let mut line = Map::new();
        line.insert(level.to_string(), slot.clone());
        serde_json::json!({ t: line })
    };
    // is the line on the agent at `at` one that a single line of `can` holds?
    let held_in = |line: &Line, at: &Path, can: &Map<String, Value>| {
        lines_of(&Value::Object(can.clone())).iter().any(|h| {
            let Target::Id(t) = &h.target else {
                return false;
            };
            covers(&h.level, &line.level)
                && place_of(kernel, disk, t).is_some_and(|p| at.starts_with(p))
        })
    };
    let there = |t: &str| {
        let id = AgentId::from(t);
        if t == "$parent" || id == agent.id {
            return true;
        }
        let Some(a) = kernel.agents.get(&id).map(|e| Arc::clone(&e)) else {
            // a deleted one's folder is about to go
            return !disk.contains_key(&id);
        };
        std::iter::once(id)
            .chain(kernel.ancestor_chain(&a))
            .all(|i| {
                let live = kernel.agents.get(&i).map(|a| a.root_path.clone());
                disk.get(&i).is_some_and(|r| Some(&r.path) == live.as_ref())
            })
    };
    let parent = agent
        .parent_id
        .as_ref()
        .and_then(|p| kernel.agents.get(p).map(|e| Arc::clone(&e)));
    let above = parent.as_ref().and_then(|p| disk.get(&p.id));
    let above_has_all = match (&parent, above) {
        (Some(p), Some(r)) => has_all(kernel, &r.can, &can_of(p)),
        _ => false,
    };
    let old_lines = lines_of(&Value::Object(old.clone()));
    let fits = |line: &Value| {
        lines_of(line).iter().all(|line| {
            let Target::Id(t) = &line.target else {
                return true;
            };
            let (Some(p), Some(at)) = (&parent, place_of(kernel, disk, t)) else {
                return true;
            };
            at.starts_with(&p.root_path)
                || above_has_all
                || old_lines.iter().any(|o| narrows(line, o))
                || above.is_some_and(|r| held_in(line, &at, &r.can))
        })
    };
    let known = old.keys().cloned().collect();
    let live = within_cap(
        kernel,
        agent.id.as_str(),
        agent.parent_id.as_ref(),
        &Value::Object(all.clone()),
        Some(&known),
    );
    let mut out = Map::new();
    for (t, entry) in live.as_object().into_iter().flatten() {
        if !there(t) {
            continue;
        }
        let mut kept = Map::new();
        for (level, slot) in entry.as_object().into_iter().flatten() {
            if fits(&one(t, level, slot)) {
                kept.insert(level.clone(), slot.clone());
            } else if let Some(names) = slot.as_array() {
                let mut names = names.clone();
                names.retain(|n| fits(&one(t, level, &serde_json::json!([n]))));
                if !names.is_empty() {
                    kept.insert(level.clone(), Value::Array(names));
                }
            }
        }
        if !kept.is_empty() {
            out.insert(t.clone(), Value::Object(kept));
        }
    }
    // the lines taken away, against the records right under this one
    let now = lines_of(&Value::Object(out.clone()));
    let lost: Vec<(String, Option<PathBuf>)> = old
        .iter()
        .filter(|(t, entry)| {
            let lines = lines_of(&serde_json::json!({ t.as_str(): entry }));
            !lines.iter().all(|o| now.iter().any(|n| narrows(o, n)))
        })
        .map(|(t, _)| (t.clone(), place_of(kernel, disk, t)))
        .collect();
    let (Some(was), false) = (was, lost.is_empty()) else {
        return out;
    };
    let settled = has_all(kernel, &out, &all);
    let mut stay = Vec::new();
    for (id, r) in disk
        .iter()
        .filter(|(_, r)| r.parent.as_ref() == Some(&agent.id))
    {
        let can = Value::Object(r.can.clone());
        let live = within_cap(kernel, id.as_str(), Some(&agent.id), &can, None);
        for (t, level, slot) in r.can.iter().flat_map(|(t, entry)| {
            let levels = entry.as_object().into_iter().flatten();
            levels.map(move |(level, slot)| (t, level, slot))
        }) {
            let Some(at) = place_of(kernel, disk, t).filter(|at| !at.starts_with(&was.path)) else {
                continue;
            };
            let fine = settled
                && kernel.agents.contains_key(&AgentId::from(t.as_str()))
                && live.get(t).and_then(|e| e.get(level)).is_some();
            for line in lines_of(&one(t, level, slot)) {
                if fine || held_in(&line, &at, &out) {
                    continue;
                }
                // a `can` a create line forces may need any line
                let any = matches!(line.level, Level::Create { .. });
                let need = lost
                    .iter()
                    .filter(|(_, p)| any || p.as_ref().is_some_and(|p| at.starts_with(p)));
                stay.extend(need.map(|(t, _)| t.clone()));
            }
        }
    }
    for t in stay {
        out.insert(t.clone(), old[&t].clone());
    }
    out
}

/// Remove the folders of deleted agents that no record staying on disk names; the others
/// stay queued. Outermost first, and one that another such folder names after that one;
/// folders that name each other lose their lines first. One the store could not remove stays
/// queued too, with the folders its record names, and its id goes to `kept`: this drain does
/// not ask for it again.
async fn remove_unnamed(
    kernel: &Arc<Kernel>,
    loader: &Agent,
    disk: &mut Disk,
    taken: &mut Taken<'_>,
    kept: &mut Vec<AgentId>,
) {
    use std::collections::HashSet;
    loop {
        let going = removable(kernel, disk, &taken.forget, kept);
        if going.is_empty() {
            return;
        }
        // named by a record of another such folder
        let mut named: HashSet<&Path> = HashSet::new();
        for r in disk.values().filter(|r| is_in(&r.path, &going)) {
            for n in names(disk, r) {
                named.extend(n.ancestors().filter(|g| !r.path.starts_with(g)));
            }
        }
        let mut free: Vec<PathBuf> = going
            .iter()
            .filter(|g| !named.contains(g.as_path()))
            .cloned()
            .collect();
        free.sort_by_key(|g| g.components().count());
        for path in &free {
            // gone with the one it was in
            if !taken.forget.iter().any(|(_, p)| p == path) {
                continue;
            }
            let landed = forget_path(kernel, loader, path).await;
            let mut d = taken.dirty.lock().expect("dirty poisoned");
            if landed {
                disk.retain(|_, r| !r.path.starts_with(path));
                for (id, _) in taken.forget.iter().filter(|(_, p)| p.starts_with(path)) {
                    d.failed.remove(id);
                }
                drop(d);
                taken.forget.retain(|(_, p)| !p.starts_with(path));
                continue;
            }
            for (id, _) in taken.forget.iter().filter(|(_, p)| p == path) {
                d.failed.insert(id.clone());
                kept.push(id.clone());
            }
            // what its record names stays with it
            break;
        }
        if !free.is_empty() {
            continue;
        }
        // deepest first: a child never holds more than its parent
        let mut held: Vec<&mut OnDisk> = disk
            .values_mut()
            .filter(|r| !r.can.is_empty() && is_in(&r.path, &going))
            .collect();
        held.sort_by_key(|r| std::cmp::Reverse(r.path.components().count()));
        for r in held {
            if !write_no_lines(kernel, loader, &r.path).await {
                return;
            }
            r.can.clear();
        }
    }
}

/// Take the lines off the record in the folder `dir` of a deleted agent.
async fn write_no_lines(kernel: &Arc<Kernel>, loader: &Agent, dir: &Path) -> bool {
    let Some(store) = find_store_for(kernel, loader) else {
        return false;
    };
    let file = format!("{}/{RECORD_FILE}", loader_reldir(kernel, loader, dir));
    let raw = read_via_store(kernel, &store, &file).await;
    let Some(mut rec) = parse_record(&String::from_utf8_lossy(&raw)) else {
        return true; // no record a start reads
    };
    rec.remove("can");
    let body = crate::yaml_io::dump(&Value::Object(rec));
    replace_via_store(kernel, &loader.id, &store, &file, body.into_bytes()).await
}

/// The folders on disk that the record `r` names.
fn names<'a>(disk: &'a Disk, r: &OnDisk) -> Vec<&'a PathBuf> {
    let ids = r.can.keys().map(|t| AgentId::from(t.as_str()));
    ids.filter_map(|t| disk.get(&t).map(|n| &n.path)).collect()
}

/// Is `path` one of `folders`, or in one?
fn is_in(path: &Path, folders: &std::collections::HashSet<PathBuf>) -> bool {
    path.ancestors().any(|a| folders.contains(a))
}

/// The folders of `forget` that no record staying on disk names; one in `kept` stays.
fn removable(
    kernel: &Kernel,
    disk: &Disk,
    forget: &std::collections::VecDeque<(AgentId, PathBuf)>,
    kept: &[AgentId],
) -> std::collections::HashSet<PathBuf> {
    // the folder of an id made again in the same place is the new agent's
    let mut going: std::collections::HashSet<PathBuf> = forget
        .iter()
        .filter(|(i, p)| kernel.agents.get(i).is_none_or(|a| a.root_path != *p))
        .filter(|(i, _)| !kept.contains(i))
        .map(|(_, p)| p.clone())
        .collect();
    // a folder that stays keeps every folder its record names, and the ones those are in
    loop {
        let before = going.len();
        for r in disk.values() {
            if !r.can.is_empty() && !is_in(&r.path, &going) {
                for n in names(disk, r) {
                    for g in n.ancestors() {
                        going.remove(g);
                    }
                }
            }
        }
        if going.len() == before {
            return going;
        }
    }
}

/// What the ROOT LOADER's `boot` installed — the handles a shutdown needs back.
///
/// The MACHINERY lives here, in the kernel, because both the shipped
/// `kernel_state.tools` bundle and the kernel's own test double drive exactly
/// the same sequence; the bundle owns the VERB SURFACE, not a second copy of
/// this.
#[derive(Default)]
pub struct RootLoaderState {
    /// The debounced record writer, when this loader watches (`watch != false`).
    pub writer: Option<PersistWriter>,
}

/// The loader's `boot`:
///
/// 1. Unless `watch=false` (a loader serving a REMOTE kernel answers verbs
///    only) — subscribe the record writer to the kernel state stream.
/// 2. ROOT only — mint the instance `guid` ONCE, AFTER the writer subscribes,
///    so the `updated` event it publishes is what carries the new record to
///    disk. An explicit or already-persisted guid always wins.
///
/// There is no message pump and no hydration: the kernel keeps no conversation,
/// and its execution rows are flushed by the kernel itself into the root's memory
/// store (`kernel_start`).
pub async fn boot_root_loader(kernel: &Arc<Kernel>, agent: &Arc<Agent>) -> RootLoaderState {
    let mut state = RootLoaderState::default();
    let is_root = agent.parent_id.is_none();
    let watching = agent
        .meta
        .read()
        .ok()
        .and_then(|m| m.get("watch").map(|v| v != &Value::Bool(false)))
        .unwrap_or(true);
    if !watching {
        return state;
    }
    // The store `allow` check runs for EVERY watching loader.
    check_store_allow(kernel, agent);
    state.writer = Some(install_persist_writer(kernel, &agent.id));
    if is_root {
        let has_guid = agent.meta.read().ok().is_some_and(|m| {
            m.get("guid")
                .and_then(Value::as_str)
                .is_some_and(|g| !g.is_empty())
        });
        if !has_guid {
            let mut patch = Map::new();
            patch.insert(
                "guid".to_string(),
                Value::String(crate::lifecycle::mint_guid()),
            );
            kernel.update(&agent.id, patch);
        }
    }
    state
}

/// Unsubscribe and stop the record loop. The WRITING
/// happened in `flush_pending`, before the walk.
pub async fn shutdown_root_loader(state: RootLoaderState, kernel: &Arc<Kernel>) {
    if let Some(w) = state.writer {
        w.stop(kernel).await;
    }
}

pub mod blob;
pub use blob::{load_blob, persist_blob};
