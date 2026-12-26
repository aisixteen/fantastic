//! file_bridge — the fs-transport member of the io family.
//!
//! The disk is OUTSIDE the trust domain: crossing kernel↔disk is an IO edge. Who
//! may call the bridge is the kernel's `can` lines alone (and the ancestor cap).
//! The LAW is running-dir only: the `root` AND every path are clamped inside the kernel's
//! running dir (`@state` and `@self` roots are under the state folder and the bridge's own
//! folder; every other root is under the work folder; `../`, absolute escapes, outward symlinks all refuse).
//!
//! Each file_bridge owns a `root` directory and a `readonly` flag. The disk
//! clamp + raw IO live in [`fantastic_fs`] — the ONE disk surface; this bundle is the verb
//! shape over it (the `allow` list, `readonly`), and never touches the disk directly.
//!
//! ## Verbs
//!
//! Declared in [`verbs`] (`reflect`, `docs` render them): `list`, `read`, `write`,
//! `edit`, `append`, `undo`, `read_stream`, `write_stream`, `pump`, `delete`,
//! `rename`, `mkdir`, `watch_path`, `unwatch_path`, `open_view`.
//!
//! The `allow` list is a RECORD field: set at create, changed by `update_agent`.
//!
//! The text verbs are this bridge's own (see [`text`]): a caller edits with ITS
//! OWN grants. Raw bytes move over the stream verbs, never base64.
//! `readonly: true` on the record refuses every mutating verb with the one
//! refusal shape, `reason: "unauthorized"`.

#![deny(missing_docs)]

pub mod record;
mod text;
pub mod verbs;
mod views;
pub use views::{HEAD_JS, VIEW_VERBS};
mod watch;

use async_trait::async_trait;
use fantastic_bundle::{is_absolute, quote_str};
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::refusal as rf;
use fantastic_kernel::{body_at, current_origin, AgentId, Blob, Item, Kernel};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// `handler_module` key under which this bundle registers.
pub const HANDLER_MODULE: &str = "file_bridge.tools";

/// What the bundle is for — its one short man text.
const MAN: &str = include_str!("res/man.txt");

/// The filesystem bundle. Holds the text verbs' RAM state (undo slots, document
/// locks) for the kernel it is registered in.
#[derive(Default)]
pub struct FileBundle {
    text: text::TextState,
    watch: watch::Watches,
    views: views::Relays,
}

/// A readonly leg refuses every mutating verb — in THE ONE REFUSAL SHAPE.
///
/// No bare `{"error": "agent is readonly"}`: without a `reason` a caller could
/// only branch on the prose. `unauthorized` is the code the io SEAL answers with
/// too — both say "this edge is not open for that", and neither is about the
/// caller, which is why neither carries a `side`.
pub(crate) fn readonly_refusal() -> Value {
    rf::refusal_hint(
        rf::UNAUTHORIZED,
        REFUSALS.text("readonly"),
        REFUSALS.text("readonly_hint"),
    )
}

/// The name of the verb a call carries — what the gate and the clamp judge.
fn verb_name(call: &verbs::Call) -> &str {
    use verbs::Call;
    match call {
        Call::Reflect(_) => "reflect",
        Call::List(_) => "list",
        Call::Read(_) => "read",
        Call::Write(_) => "write",
        Call::Edit(_) => "edit",
        Call::Append(_) => "append",
        Call::Undo(_) => "undo",
        Call::ReadStream(_) => "read_stream",
        Call::WriteStream(_) => "write_stream",
        Call::Pump(_) => "pump",
        Call::Delete(_) => "delete",
        Call::Rename(_) => "rename",
        Call::Mkdir(_) => "mkdir",
        Call::WatchPath(_) => "watch_path",
        Call::UnwatchPath(_) => "unwatch_path",
        Call::OpenView(_) => "open_view",
        Call::Dynamic(c) => &c.name,
    }
}

/// The path a view-scoped verb names: `Some` for the verbs a view may send its
/// bridge, `None` for every other.
fn scoped_path(call: &verbs::Call) -> Option<&str> {
    use verbs::Call;
    match call {
        Call::Read(a) => a.path.as_deref(),
        Call::Write(a) => a.path.as_deref(),
        Call::List(a) => Some(a.path.as_deref().unwrap_or_default()),
        Call::ReadStream(a) => Some(&a.path),
        Call::WatchPath(a) => Some(&a.path),
        // `unwatch_path` drops only the caller's OWN hold, whatever the path: a view
        // retargeted by `update_agent` lets go of its old path (the gate would refuse it)
        _ => None,
    }
}

impl FileBundle {
    /// Let go of every watch `view` holds on its bridge.
    fn release_holds(&self, kernel: &Arc<Kernel>, view: &Arc<fantastic_kernel::Agent>) {
        let Some(bridge) = view
            .record()
            .meta
            .get("bridge")
            .and_then(Value::as_str)
            .map(str::to_string)
        else {
            return;
        };
        let Some(b) = kernel.resolve_target(&bridge) else {
            return;
        };
        let Ok(root) = clamp_root(&b.record().meta, kernel, &b.root_path) else {
            return;
        };
        self.watch
            .release_holder(&AgentId::from(bridge.as_str()), view, &root, kernel);
    }
}

#[async_trait]
impl Handler for FileBundle {
    type Call = verbs::Call;

    /// What the declared record cannot say: a view's path shape.
    fn validate_meta(
        &self,
        meta: &Map<String, Value>,
        _record: &Map<String, Value>,
    ) -> Option<String> {
        views::view_refusal(meta)
    }

    /// A `root` outside the folder its base names (the work folder, the state folder) is
    /// refused at the write, where the writer reads why; a root under the bridge's own
    /// folder (`@self`) is judged at use.
    fn validate_in(&self, kernel: &Kernel, meta: &Map<String, Value>) -> Option<String> {
        let raw = meta.get("root").and_then(Value::as_str)?;
        let (base, rel) = kernel.record_root(raw, Path::new("")).ok()?;
        fantastic_fs::resolve_root(&rel, &base).err()?;
        let shown = |p: Result<PathBuf, String>| {
            let p = p.unwrap_or_default();
            let real = fantastic_bundle::realpath(&p).unwrap_or(p);
            quote_str(&real.to_string_lossy())
        };
        Some(REFUSALS.render(
            "root_outside",
            &[
                ("root", &quote_str(raw)),
                ("base", &shown(Ok(base))),
                ("state", &shown(kernel.state_dir())),
            ],
        ))
    }

    fn name(&self) -> &str {
        "file_bridge"
    }

    fn man(&self) -> &'static str {
        MAN
    }

    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        verbs::VERBS
    }

    /// A VIEW answers verbs of its own beside the bridge's (`watch`, for a folder
    /// `reveal`, and `kernel_reflect`); every other record has none.
    fn dynamic_verbs(
        &self,
        agent: &fantastic_kernel::Agent,
        _kernel: &fantastic_kernel::Kernel,
    ) -> Vec<fantastic_kernel::DynVerb> {
        views::dynamic_verbs(&agent.record().meta)
    }

    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        &record::RECORD
    }

    /// A VIEW is drawn by its renderer (`file_renderer.js`, for its kind and path); a
    /// bridge has none (the canvas shows its name).
    fn renderer(&self, record: &Map<String, Value>) -> Option<String> {
        views::renderer(record)
    }

    /// A file view shows its file, a folder view and the bridge list a directory, in a
    /// terminal (`file_ratatui.json`, `folder_ratatui.json`, `bridge_ratatui.json`).
    fn ratatui(&self, record: &Map<String, Value>) -> Option<String> {
        Some(views::ratatui(record))
    }

    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        Ok(self.handle_binary(agent_id, call, None, kernel).await?.0)
    }

    /// The kernel's dispatch for every verb: `read_stream` (reply BODY = the raw
    /// chunk, whatever the call carried) and `write_stream` (the body at `bytes`
    /// = the raw chunk → status reply, no body). Never base64.
    /// A text verb takes its document from the
    /// body at `bytes`, or from `bytes` as text. A body placed under another key is
    /// not a chunk.
    async fn handle_binary(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        body: Option<Blob>,
        kernel: &Arc<Kernel>,
    ) -> Result<(Reply, Option<Blob>), BundleError> {
        use verbs::Call;
        let verb = verb_name(&call);
        let chunk = body_at(body.as_ref(), "bytes");
        // Snapshot meta so concurrent updates don't race.
        let agent = match kernel.resolve_target(agent_id.as_str()) {
            Some(e) => Arc::clone(&e),
            None => {
                return Ok((
                    Some(
                        json!({"error": REFUSALS.render("no_agent", &[("agent_id", &agent_id.to_string())])}),
                    ),
                    None,
                ))
            }
        };
        let meta = agent.record().meta.clone();
        // A VIEW is answered by its own verbs.
        if let Some(kind) = agent
            .record()
            .meta
            .get("view")
            .and_then(Value::as_str)
            .map(str::to_string)
        {
            // a folder serves its files raw (`GET /<view>/file/<path>`)
            if let (views::FOLDER, Call::ReadStream(a)) = (kind.as_str(), &call) {
                return Ok((Some(views::read_stream(kernel, agent_id, a).await), None));
            }
            let reply = views::dispatch(kernel, &self.views, agent_id, &kind, call).await;
            return Ok((Some(reply), None));
        }
        // A bridge reads and writes the file a call NAMES (only a view has a file of its own).
        if matches!(
            &call,
            Call::Read(verbs::Read { path: None, .. })
                | Call::Write(verbs::Write { path: None, .. })
        ) {
            return Ok((Some(rf::missing(verb, "path")), None));
        }
        // THE PATH GATE FOR A VIEW CALLER.
        if let Some(rel) = scoped_path(&call) {
            if let Some(refused) =
                view_scope(kernel, agent_id, current_origin().as_ref(), verb, rel)
            {
                return Ok((Some(refused), None));
            }
        }
        let root = clamp_root(&meta, kernel, &agent.root_path);
        let readonly = readonly_flag(&meta);
        let reply = match &call {
            Call::Reflect(_) => reflect_reply(agent_id, &meta, &root),
            Call::OpenView(a) => views::open_view_verb(kernel, &meta, agent_id, a).await,
            Call::Read(_) | Call::Write(_) | Call::Edit(_) | Call::Append(_) | Call::Undo(_) => {
                text::dispatch(
                    &self.text,
                    &agent_id.0,
                    &meta,
                    &root,
                    &call,
                    chunk,
                    readonly,
                )
                .await
            }
            // The PUMP coordinates a SOURCE→SINK copy by id; it never touches
            // bytes/root itself, so it rides without a clamp.
            Call::Pump(a) => pump_reply(agent_id, a, kernel).await,
            // THE RUNNING-DIR LAW. The clamp is resolved here but applied
            // AFTER each verb's argument checks — `fs` is reached only
            // once the arguments are good, so a bad argument on a bridge with
            // an escaping root answers `bad_arg`, not `transport_error`.
            // DENY-ALL AT THE PATH LEVEL — after each verb's own argument
            // checks, before any disk access.
            other => {
                if let Some(refused) = exposure(other, &root, &meta, readonly) {
                    return Ok((Some(refused), None));
                }
                match other {
                    Call::List(a) => {
                        let mut out = list_reply(agent_id, &root, a);
                        keep_exposed(&mut out, &allow_list(&meta), &root);
                        out
                    }
                    // THE JSON HALF of a read: the chunk is the reply body beside it.
                    Call::ReadStream(a) => {
                        let (reply, bytes) = read_stream_reply(agent_id, &root, a);
                        return Ok((Some(reply), bytes.map(|b| Blob::key("bytes", b))));
                    }
                    // THE REQUEST BODY AT `bytes` IS THE CHUNK. Nothing at `bytes`
                    // (no body, or a body under another key) is an empty chunk, which
                    // is a legal write. NO CHUNK COMES BACK from a write — `None`, not
                    // an empty body, so a leg can tell this reply from a 0-byte read.
                    Call::WriteStream(a) => {
                        write_stream_reply(&root, a, Some(chunk.unwrap_or_default()), readonly)
                    }
                    Call::Delete(a) => delete_reply(&root, a, readonly),
                    Call::Rename(a) => rename_reply(&root, a, readonly),
                    Call::Mkdir(a) => mkdir_reply(&root, a, readonly),
                    Call::WatchPath(a) => {
                        let p = a.path.as_str();
                        let r = match clamped(&root) {
                            Ok(r) => r.to_path_buf(),
                            Err(e) => return Ok((Some(e), None)),
                        };
                        self.watch.watch_path(agent_id, &r, p, kernel)
                    }
                    Call::UnwatchPath(a) => {
                        let p = a.path.as_str();
                        let r = match clamped(&root) {
                            Ok(r) => r.to_path_buf(),
                            Err(e) => return Ok((Some(e), None)),
                        };
                        // a path no hold can be on (absolute, or leading out) is the
                        // caller's argument: refused, never read as the root's hold
                        if norm(p).is_none() {
                            return Ok((Some(path_refusal("unwatch_path", "path", &r, p)), None));
                        }
                        self.watch.unwatch_path(agent_id, &r, p, kernel)
                    }
                    // `watch` and `reveal` are a VIEW's verbs (answered above, by the
                    // view); a bridge declares none, so its entry refused them already.
                    _ => unreachable!("every other verb is answered above"),
                }
            }
        };
        Ok((Some(reply), None))
    }

    /// The bridge is going away — its undo slots and its disk watch go with it. A
    /// VIEW going away ends its own relay and lets go of its bridge's watch.
    async fn on_delete(&self, agent_id: &AgentId, kernel: &Arc<Kernel>) -> Result<(), BundleError> {
        let view = kernel
            .resolve_target(agent_id.as_str())
            .filter(|a| a.record().meta.get("view").is_some());
        if let Some(view) = view {
            views::stop(kernel, &self.views, &view).await;
            // every hold the view took on its bridge (a retargeted view holds more than its relay's path)
            self.release_holds(kernel, &view);
            return Ok(());
        }
        self.text.drop_slots(&agent_id.0);
        self.watch.drop_bridge(agent_id);
        Ok(())
    }
}

/// A VIEW caller reaches only inside its own path, whatever
/// its grant names. None admits; a refusal is returned. An operator or a plain agent is
/// not path-scoped here.
fn view_scope(
    kernel: &Arc<Kernel>,
    agent_id: &AgentId,
    origin: Option<&AgentId>,
    verb: &str,
    rel: &str,
) -> Option<Value> {
    let (kind, own) = views::caller_scope(kernel, &agent_id.0, origin)?;
    let inside = norm(rel).is_some_and(|p| !own.is_empty() && views::inside(&kind, &own, &p));
    if inside {
        return None;
    }
    let mut r = rf::refusal(
        rf::UNAUTHORIZED,
        REFUSALS.render(
            "outside_view",
            &[
                ("verb", verb),
                ("path", &quote_str(rel)),
                ("kind", &kind.to_string()),
                ("own", &quote_str(&own)),
            ],
        ),
    );
    rf::with(&mut r, "hint", json!(REFUSALS.text("view_hint")));
    rf::with(&mut r, "path", json!(rel));
    Some(r)
}

/// The clamped root, or the transport refusal answered when the configured
/// root escapes the running dir. Every data verb reaches it only after its
/// argument checks.
pub(crate) fn clamped(root: &Result<PathBuf, String>) -> Result<&Path, Value> {
    match root {
        Ok(p) => Ok(p.as_path()),
        Err(e) => Err(rf::refusal(rf::TRANSPORT_ERROR, e.clone())),
    }
}

/// An `fs` refusal of the caller's path `arg`, answered by WHOSE fault it is
/// (#1287, #1293): a path the clamp refuses ITSELF — absolute, or landing outside the
/// root through `..` or a symlink — is the caller's argument, `bad_arg`, its text
/// saying paths are relative to the root and naming it; anything else (the OS
/// failed) is `transport_error`, a call that may be right.
pub(crate) fn fs_refusal(verb: &str, arg: &str, root: &Path, path: &str, e: String) -> Value {
    if fantastic_fs::escapes(root, path) {
        path_refusal(verb, arg, root, path)
    } else {
        rf::refusal(rf::TRANSPORT_ERROR, e)
    }
}

/// The caller's path `arg` refused as absolute or leading out of the clamped `root`:
/// `bad_arg`, its text saying paths are relative to the root and naming it; for a file that
/// is elsewhere, the hint says what reads one.
pub(crate) fn path_refusal(verb: &str, arg: &str, root: &Path, path: &str) -> Value {
    let key = if is_absolute(path) {
        "path_absolute"
    } else {
        "path_out_of_root"
    };
    let mut v = rf::bad(
        verb,
        arg,
        &REFUSALS.render(
            key,
            &[
                ("path", &quote_str(path)),
                ("hint", &fantastic_fs::not_found_hint(root, path)),
            ],
        ),
    );
    if !Path::new(path).starts_with(root) {
        rf::with(&mut v, "hint", json!(REFUSALS.text("elsewhere_hint")));
    }
    v
}

/// The record's `readonly` flag (declared a boolean with its default).
pub(crate) fn readonly_flag(meta: &Map<String, Value>) -> bool {
    record::RECORD
        .get(meta, "readonly")
        .and_then(|v| v.as_bool())
        .expect("readonly declares a default")
}

/// The configured root string (`rec.get("root", "") or ""`).
fn root_str(meta: &Map<String, Value>) -> String {
    meta.get("root")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The clamped root: the configured root under the base the kernel's one rule
/// names ([`Kernel::record_root`]: `@state` → the state folder, `@self` → the
/// bridge's own folder `own`, else the work folder; no folder ⇒ the refusal
/// text).
fn clamp_root(meta: &Map<String, Value>, kernel: &Kernel, own: &Path) -> Result<PathBuf, String> {
    let (base, rel) = kernel.record_root(&root_str(meta), own)?;
    fantastic_fs::resolve_root(&rel, &base)
}

/// The SOURCE half — read ONE raw chunk at `offset`; the chunk is the reply
/// BODY, at the reply's `bytes` key. Stateless cursor (no open handle): pull
/// the next chunk by calling again with `offset=next_offset`.
///
/// THE `bytes` KEY STILL EXISTS, holding `null`, IN A FIXED POSITION between
/// `offset` and `next_offset` — the reply always has it and the codec
/// nulls it in place when it lifts the value onto the wire, so a binary frame's
/// head keeps the reply's shape.
fn read_stream_reply(
    agent_id: &AgentId,
    root: &Result<PathBuf, String>,
    a: &verbs::ReadStream,
) -> (Value, Option<Vec<u8>>) {
    let path_str = a.path.as_str();
    let offset = a.offset;
    let length = a.length;
    let root = match clamped(root) {
        Ok(r) => r,
        Err(e) => return (e, None),
    };
    match fantastic_fs::is_file(root, path_str) {
        Ok(true) => {}
        Ok(false) => {
            let mut v = rf::refusal(
                rf::NOT_FOUND,
                REFUSALS.render(
                    "file_not_found",
                    &[
                        ("path", &quote_str(path_str)),
                        ("hint", &fantastic_fs::not_found_hint(root, path_str)),
                    ],
                ),
            );
            rf::with(&mut v, "path", json!(path_str));
            return (v, None);
        }
        Err(e) => return (fs_refusal("read_stream", "path", root, path_str, e), None),
    }
    let (chunk, size) = match fantastic_fs::read_chunk(root, path_str, offset, length) {
        Ok(c) => c,
        Err(e) => return (fs_refusal("read_stream", "path", root, path_str, e), None),
    };
    let next_offset = offset + chunk.len() as u64;
    let mut out = Map::new();
    out.insert("path".to_string(), json!(path_str));
    out.insert("offset".to_string(), json!(offset));
    // the slot the chunk is held in; the chunk is the reply body
    out.insert("bytes".to_string(), Value::Null);
    out.insert("next_offset".to_string(), json!(next_offset));
    out.insert("eof".to_string(), json!(next_offset >= size));
    out.insert("size".to_string(), json!(size));
    out.insert(
        "origin".to_string(),
        json!(format!(
            "{agent_id} {path_str} bytes {offset}-{next_offset} of {size} — read_stream \
             {{path: {path_str}, offset: {offset}, length: {}}}",
            chunk.len()
        )),
    );
    // A CHUNK CAME BACK — `Some`, even when it is empty (an empty file, or a
    // read past the end). Only that tells a leg it may answer octet.
    (Value::Object(out), Some(chunk))
}

/// A path a MUTATING verb names must be INSIDE the root: one that resolves to the
/// root itself (`.`) is `bad_arg`, so `delete {path:".", recursive:true}` can never
/// remove the whole served store — the root is the boundary, not an operand. A path
/// the clamp refuses (absolute, or leading out of the root) is `bad_arg` too
/// ([`fs_refusal`]); non-empty is the declaration's.
fn target_arg<'a>(
    verb: &str,
    root: &Result<PathBuf, String>,
    name: &str,
    p: &'a str,
) -> Result<&'a str, Value> {
    let root = clamped(root)?;
    match fantastic_fs::resolve(root, p) {
        Ok(target) if target == root => Err(rf::bad(verb, name, REFUSALS.text("not_the_root"))),
        Ok(_) => Ok(p),
        Err(e) => Err(fs_refusal(verb, name, root, p, e)),
    }
}

/// The SINK half — write ONE raw chunk at `offset` (default: append at end).
/// `truncate:true` on the first chunk starts fresh. Returns
/// `{path, written, offset, size}`.
fn write_stream_reply(
    root: &Result<PathBuf, String>,
    a: &verbs::WriteStream,
    blob: Option<&[u8]>,
    readonly: bool,
) -> Value {
    if readonly {
        return readonly_refusal();
    }
    let path_str = a.path.as_str();
    let Some(blob) = blob else {
        let mut r = rf::missing("write_stream", REFUSALS.text("one_raw_chunk"));
        rf::with(&mut r, "arg", json!("bytes"));
        return r;
    };
    // `offset` absent ⇒ append at the end.
    let off_in = a.offset;
    let root = match clamped(root) {
        Ok(r) => r,
        Err(e) => return e,
    };
    match fantastic_fs::write_chunk(root, path_str, blob, off_in, a.truncate) {
        Ok((offset, size)) => json!({
            "path": path_str,
            "written": blob.len(),
            "offset": offset,
            "size": size,
        }),
        Err(e) => fs_refusal("write_stream", "path", root, path_str, e),
    }
}

/// The PUMP — a server-side SOURCE→SINK copy, chunk by chunk, in ONE call.
/// Storage-agnostic: both ends are bound BY ID + the duck-typed stream verbs, so
/// a `network_bridge` SOURCE pumps to a `file_bridge` SINK the same as fs→fs.
/// BOTH ENDS RUN AS THIS BRIDGE: `read_stream` on the source and `write_stream`
/// on the sink are sent from this bridge's own dispatch, so they are its sends —
/// the bridge's own lines decide (its own tree it reaches by position, so a pump
/// within itself needs no line). Each end SELF-clamps — the pump only coordinates, never touching bytes, so
/// an end that refuses refuses the pump. A pump ONTO ITS OWN SOURCE (the sink is the source and
/// `sink_path` names the same file, or both ends land on one file of this disk) is refused.
async fn pump_reply(agent_id: &AgentId, a: &verbs::Pump, kernel: &Arc<Kernel>) -> Value {
    // an end the call leaves out is this bridge; the sink file is the source's by default
    let src = a.source.clone().unwrap_or_else(|| agent_id.0.to_string());
    let sink = a.sink.clone().unwrap_or_else(|| agent_id.0.to_string());
    let spath = a.source_path.clone();
    let dpath = a.sink_path.clone().unwrap_or_else(|| spath.clone());
    let chunk = a.chunk;
    if src == sink && one_file(&spath, &dpath) {
        // The first write's `truncate` empties the file the next read comes from:
        // everything past the first chunk would be lost under a success reply —
        // the bare `{source_path}` form, sink and sink_path defaulted.
        return rf::bad("pump", "sink_path", REFUSALS.text("pump_sink_is_source"));
    }
    let d = match kernel.defer() {
        Ok(d) => d,
        Err(refused) => return refused,
    };
    // THE PUMP IS A CHAIN OF CALLS (#795): this call defers its settle, each read's
    // settle sends the write, each write's settle sends the next read, and the last
    // settles the pump. Nothing waits.
    pump_step(Pumping {
        kernel: Arc::clone(kernel),
        me: agent_id.clone(),
        src_id: AgentId::from(src.as_str()),
        sink_id: AgentId::from(sink.as_str()),
        src,
        sink,
        spath,
        dpath,
        chunk,
        offset: 0,
        first: true,
        chunks: 0,
        d,
    })
    .await;
    Value::Null
}

/// One step of a pump: the future its continuation runs.
type PumpStep = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>;

/// A pump in flight: its two ends, where it stands, and the call it settles.
struct Pumping {
    kernel: Arc<Kernel>,
    src: String,
    sink: String,
    /// The bridge that pumps: both ends are its sends.
    me: AgentId,
    src_id: AgentId,
    sink_id: AgentId,
    spath: String,
    dpath: String,
    chunk: u64,
    offset: u64,
    first: bool,
    chunks: u64,
    d: fantastic_kernel::Deferred,
}

impl Pumping {
    /// The pump's answer settles its call.
    fn done(&self, v: Value) {
        let status = if fantastic_kernel::is_refused(&v) {
            fantastic_kernel::Status::Errored
        } else {
            fantastic_kernel::Status::Completed
        };
        self.kernel.settle_deferred(
            self.d.pid(),
            fantastic_kernel::Outcome::new(Some(self.d.pid()), status, v),
        );
    }
}

/// `item` through [`Kernel::call`]: `then` runs with its settle — a message to this
/// agent — or now with the refusal of a launch that never ran.
pub(crate) async fn call_or_now<F, Fut>(kernel: &Arc<Kernel>, item: Item, then: F)
where
    F: FnOnce(fantastic_kernel::Outcome) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let slot = Arc::new(std::sync::Mutex::new(Some(then)));
    let s = Arc::clone(&slot);
    let ack = kernel
        .call(item, move |o| async move {
            let then = s.lock().expect("then poisoned").take();
            if let Some(then) = then {
                then(o).await;
            }
        })
        .await;
    if ack.status != fantastic_kernel::Status::Accepted {
        let then = slot.lock().expect("then poisoned").take();
        if let Some(then) = then {
            then(ack).await;
        }
    }
}

/// TWO ORDINARY SENDS per chunk: each end is a call (pid, rows, `ps`
/// row), the read taking its chunk back raw, the write carrying it at `bytes` in
/// a fixed key order. Both are THIS BRIDGE's sends, gated as the bridge.
fn pump_step(p: Pumping) -> PumpStep {
    Box::pin(async move {
        let kernel = Arc::clone(&p.kernel);
        let item = Item::new(
            p.src_id.clone(),
            fantastic_kernel::verbs::call(
                "read_stream",
                json!({"path": p.spath, "offset": p.offset, "length": p.chunk}),
            ),
        );
        call_or_now(&kernel, item, move |read| pump_read(p, read)).await;
    })
}

/// A read settled: its chunk goes to the sink.
fn pump_read(p: Pumping, read: fantastic_kernel::Outcome) -> PumpStep {
    Box::pin(async move {
        let (rmeta, body) = (read.result, read.body);
        // The reply is tested for a `bytes` chunk;
        // on this channel the chunk rides the body, so the carrier
        // answers the same question — `None`, or a chunk at another slot, is
        // "no chunk came back".
        let Some(body) = body
            .filter(|_| rmeta.is_object())
            .and_then(|b| b.into_at("bytes"))
        else {
            return p.done(pump_end_refusal(
                &rmeta,
                "source_path",
                REFUSALS.render(
                    "pump_read_failed",
                    &[("src", &quote_str(&p.src)), ("meta", &rmeta.to_string())],
                ),
            ));
        };
        if p.first && same_ends(&p) {
            return p.done(rf::bad(
                "pump",
                "sink_path",
                REFUSALS.text("pump_sink_is_source"),
            ));
        }
        let kernel = Arc::clone(&p.kernel);
        let item = Item::new(
            p.sink_id.clone(),
            fantastic_kernel::verbs::call(
                "write_stream",
                json!({"path": p.dpath, "offset": p.offset, "truncate": p.first}),
            ),
        )
        .with_binary_key("bytes", body);
        call_or_now(&kernel, item, move |w| pump_wrote(p, rmeta, w.result)).await;
    })
}

/// A pump END refused: an end that refused its `path` as the caller's argument
/// (`bad_arg`: absolute, or leading out of its root) refuses the pump's `arg` the
/// same way (#1287) — the pump's caller named that path; any other failure is the
/// transport between the ends.
fn pump_end_refusal(end: &Value, arg: &str, text: String) -> Value {
    if end.get("reason") == Some(&json!(rf::BAD_ARG)) && end.get("arg") == Some(&json!("path")) {
        let mut v = rf::refusal(rf::BAD_ARG, text);
        rf::with(&mut v, "arg", json!(arg));
        v
    } else {
        rf::refusal(rf::TRANSPORT_ERROR, text)
    }
}

/// A write settled: the pump goes on, or ends.
fn pump_wrote(mut p: Pumping, rmeta: Value, wmeta: Value) -> PumpStep {
    Box::pin(async move {
        if !wmeta.is_object() || wmeta.get("error").is_some_and(|e| !e.is_null()) {
            return p.done(pump_end_refusal(
                &wmeta,
                "sink_path",
                REFUSALS.render(
                    "pump_write_failed",
                    &[("sink", &quote_str(&p.sink)), ("meta", &wmeta.to_string())],
                ),
            ));
        }
        p.first = false;
        p.chunks += 1;
        let next = rmeta.get("next_offset").and_then(Value::as_u64);
        if rmeta.get("eof").and_then(Value::as_bool) == Some(true) {
            p.offset = next.unwrap_or(p.offset);
            let v =
                json!({"source": p.spath, "sink": p.dpath, "bytes": p.offset, "chunks": p.chunks});
            return p.done(v);
        }
        match next {
            Some(n) if n > p.offset => {
                p.offset = n;
                pump_step(p).await;
            }
            // No forward progress and no eof: a SOURCE that would loop forever.
            _ => {
                let v = rf::refusal(
                    rf::TRANSPORT_ERROR,
                    REFUSALS.render(
                        "pump_no_progress",
                        &[
                            ("src", &quote_str(&p.src)),
                            ("offset", &p.offset.to_string()),
                        ],
                    ),
                );
                p.done(v);
            }
        }
    })
}

/// Are the two ends of a pump one file under two names: two bridges over one folder, a
/// link, a hard link? Judged on disk when both are file bridges of this kernel, once the
/// source answered and before the first write empties it; an end this bridge may not
/// call is that end's to refuse.
fn same_ends(p: &Pumping) -> bool {
    let on_disk = |id: &AgentId, path: &str| {
        let a = p.kernel.resolve_target(id.as_str())?;
        let rec = a.record();
        if rec.handler_module.as_deref() != Some(HANDLER_MODULE) {
            return None;
        }
        let root = clamp_root(&rec.meta, &p.kernel, &a.root_path).ok()?;
        fantastic_fs::resolve(&root, path).ok()
    };
    if !p.kernel.may_call(&p.me, "write_stream", &p.sink_id) {
        return false;
    }
    match (on_disk(&p.src_id, &p.spath), on_disk(&p.sink_id, &p.dpath)) {
        (Some(from), Some(to)) => same_file(&from, &to),
        _ => false,
    }
}

/// Do two paths name one existing entry on disk, whatever names lead to it?
#[cfg(unix)]
fn same_file(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(a), Ok(b)) => (a.dev(), a.ino()) == (b.dev(), b.ino()),
        _ => false,
    }
}

/// Do two paths name one existing entry on disk, whatever names lead to it?
#[cfg(not(unix))]
fn same_file(a: &Path, b: &Path) -> bool {
    matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

/// Do two pump paths name ONE file — equal once normalised (`./x` is `x`)?
/// Only a root-relative path to something inside the root is
/// judged; anything else (absent, absolute, climbing out, the root itself) is its
/// end's to refuse.
fn one_file(a: &str, b: &str) -> bool {
    norm(a).is_some_and(|n| n != "." && Some(&n) == norm(b).as_ref())
}

// ─── the allow list (what this bridge exposes) ──────────────────
//
// DENY-ALL AT THE PATH LEVEL — the record's
// `allow` list names what the bridge EXPOSES, relative to `root`: a file, or
// everything under a directory (`.` = the whole root). No list exposes NOTHING.
// Every path verb sees only exposed paths; anything else is `not_found` whether
// or not it exists, and `list` also shows the directories on the way to one.

/// The normalised form of a ROOT-RELATIVE path (empty is `.`); `None` when
/// it is absolute ([`is_absolute`]) or climbs out.
pub(crate) fn norm(path: &str) -> Option<String> {
    if is_absolute(path) {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            s => parts.push(s),
        }
    }
    Some(if parts.is_empty() {
        ".".to_string()
    } else {
        parts.join("/")
    })
}

/// The `allow` list, normalised. Absent or empty ⇒ nothing is exposed.
pub(crate) fn allow_list(meta: &Map<String, Value>) -> Vec<String> {
    meta.get("allow")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|x| x.as_str().and_then(norm)).collect())
        .unwrap_or_default()
}

/// Is `path` exposed — a listed path, or under a listed directory?
pub(crate) fn exposed(allow: &[String], path: &str) -> bool {
    let Some(p) = norm(path) else { return false };
    if is_state_path(&p) {
        return false;
    }
    allow
        .iter()
        .any(|s| s == "." || *s == p || p.starts_with(&format!("{s}/")))
}

/// The kernel's own state folder (`.fantastic/`: records and their lines, the
/// local channels). No `allow` list exposes it, at any depth, nor under another letter
/// case: a disk that ignores case opens the same folder.
pub(crate) fn is_state_path(norm_path: &str) -> bool {
    norm_path
        .split('/')
        .any(|s| s.eq_ignore_ascii_case(".fantastic"))
}

/// Is `path` a directory on the way to an exposed path? (`list` shows it.)
fn leads_to(allow: &[String], path: &str) -> bool {
    let Some(p) = norm(path) else { return false };
    !is_state_path(&p)
        && !allow.is_empty()
        && (p == "." || allow.iter().any(|s| s.starts_with(&format!("{p}/"))))
}

/// Does the bridge show `path`: exposed, or on the way to an exposed one? What `list` shows,
/// a watch reports.
pub(crate) fn listed(allow: &[String], path: &str) -> bool {
    exposed(allow, path) || leads_to(allow, path)
}

/// Where `path` actually LANDS (symlinks followed) must be under the RESOLVED
/// form of an allow entry — entries resolved now, because the disk changes. With
/// [`exposed`] (the path as asked) this is the both-ends rule: a link inside an
/// exposed area that points outside it serves nothing.
fn lands_exposed(root: &Path, allow: &[String], path: &str) -> bool {
    let Ok(target) = fantastic_fs::resolve(root, path) else {
        return false;
    };
    // a link that lands in the state folder serves nothing, nor does any other name the
    // disk opens a state folder under
    let in_state = target
        .ancestors()
        .take_while(|a| *a != root)
        .any(|a| same_file(a, &a.with_file_name(".fantastic")));
    if in_state {
        return false;
    }
    if root
        .join(".fantastic")
        .canonicalize()
        .is_ok_and(|state| target.starts_with(&state))
    {
        return false;
    }
    allow.iter().any(|s| {
        // an entry that itself leads out of the root exposes nothing
        fantastic_fs::resolve(root, s).is_ok_and(|entry| target.starts_with(&entry))
    })
}

/// The ONE answer for a path outside the list — the same whether it exists or not.
fn unexposed(verb: &str, path: &str) -> Value {
    let mut v = rf::refusal_hint(
        rf::NOT_FOUND,
        REFUSALS.render("not_exposed", &[("verb", verb), ("path", &quote_str(path))]),
        REFUSALS.text("expose_hint"),
    );
    rf::with(&mut v, "path", json!(path));
    v
}

/// THE CLAMP FIRST, then the list, on BOTH ends. `arg` names the argument that
/// carried `path`, for the refusal of a path the clamp refuses ([`fs_refusal`]).
pub(crate) fn gate_path(
    verb: &str,
    arg: &str,
    root: &Result<PathBuf, String>,
    allow: &[String],
    path: &str,
) -> Option<Value> {
    let r = match clamped(root) {
        Ok(r) => r,
        Err(e) => return Some(e),
    };
    if let Err(e) = fantastic_fs::resolve(r, path) {
        return Some(fs_refusal(verb, arg, r, path, e));
    }
    // BOTH ends: the path as asked AND the file it lands on.
    (!(exposed(allow, path) && lands_exposed(r, allow, path))).then(|| unexposed(verb, path))
}

/// The exposure check for one path verb, placed after
/// that verb's own argument checks (an argument fault answers first — `None`
/// here lets the verb report it), before any disk access.
fn exposure(
    call: &verbs::Call,
    root: &Result<PathBuf, String>,
    meta: &Map<String, Value>,
    readonly: bool,
) -> Option<Value> {
    use verbs::Call;
    let allow = allow_list(meta);
    match call {
        Call::List(a) => {
            let p = a.path.as_deref().unwrap_or_default();
            if leads_to(&allow, p) {
                return None;
            }
            gate_path("list", "path", root, &allow, p)
        }
        Call::ReadStream(a) => {
            let p = a.path.as_str();
            gate_path("read_stream", "path", root, &allow, p)
        }
        // a folder on the way to an exposed path is watched as it is listed
        Call::WatchPath(a) => {
            let p = a.path.as_str();
            if leads_to(&allow, p) {
                return None;
            }
            gate_path("watch_path", "path", root, &allow, p)
        }
        Call::WriteStream(a) => {
            if readonly {
                return None;
            }
            let p = a.path.as_str();
            gate_path("write_stream", "path", root, &allow, p)
        }
        Call::Delete(a) => {
            if readonly {
                return None;
            }
            let p = target_arg("delete", root, "path", &a.path).ok()?;
            gate_path("delete", "path", root, &allow, p)
        }
        Call::Mkdir(a) => {
            if readonly {
                return None;
            }
            let p = target_arg("mkdir", root, "path", &a.path).ok()?;
            gate_path("mkdir", "path", root, &allow, p)
        }
        Call::Rename(a) => {
            if readonly {
                return None;
            }
            let old = target_arg("rename", root, "old_path", &a.old_path).ok()?;
            let new = target_arg("rename", root, "new_path", &a.new_path).ok()?;
            gate_path("rename", "old_path", root, &allow, old)
                .or_else(|| gate_path("rename", "new_path", root, &allow, new))
        }
        _ => None,
    }
}

/// `list` shows only exposed entries (both ends) and the directories on the way
/// to one.
fn keep_exposed(out: &mut Value, allow: &[String], root: &Result<PathBuf, String>) {
    let Ok(r) = clamped(root) else { return };
    if let Some(files) = out.get_mut("files").and_then(Value::as_array_mut) {
        files.retain(|f| {
            let p = f.get("path").and_then(Value::as_str).unwrap_or("");
            (exposed(allow, p) && lands_exposed(r, allow, p))
                || (f.get("type") == Some(&json!("dir")) && leads_to(allow, p))
        });
    }
}

/// How an edit is written.
fn edit_grammar() -> &'static str {
    REFUSALS.text("edit_grammar")
}

/// How a document rides a call: `compose`.
fn compose() -> &'static str {
    REFUSALS.text("compose")
}

/// The reflect: identity + the resolved root + the readonly flag + the
/// auth posture, in a fixed key order. It NEVER refuses — a root that escapes
/// the running dir is shown as configured, with the violation in `root_error`.
fn reflect_reply(
    agent_id: &AgentId,
    meta: &Map<String, Value>,
    clamped: &Result<PathBuf, String>,
) -> Value {
    let raw_root = root_str(meta);
    let (root_display, root_error) = match clamped.clone() {
        Ok(p) => (p.to_string_lossy().into_owned(), None),
        Err(e) => (raw_root, Some(e)),
    };
    let mut out = Map::new();
    out.insert("id".to_string(), json!(agent_id.as_str()));
    out.insert("sentence".to_string(), json!(MAN));
    out.insert("root".to_string(), json!(root_display));
    out.insert("readonly".to_string(), json!(readonly_flag(meta)));
    out.insert("allow_count".to_string(), json!(allow_list(meta).len()));
    out.insert("edit_grammar".to_string(), json!(edit_grammar()));
    out.insert("compose".to_string(), json!(compose()));
    if let Some(e) = root_error {
        out.insert("root_error".to_string(), json!(e));
    }
    Value::Object(out)
}

fn list_reply(agent_id: &AgentId, root: &Result<PathBuf, String>, a: &verbs::List) -> Value {
    let path_str = a.path.as_deref().unwrap_or_default();
    let root = match clamped(root) {
        Ok(r) => r,
        Err(e) => return e,
    };
    // The branches, in order: absent ⇒ not_found (+path); present
    // but not a dir ⇒ bad_arg; the OS refusing the walk ⇒ transport_error.
    let entries = match list_entries(root, path_str) {
        Ok(Listing::Entries(e)) => e,
        Ok(Listing::Absent) => {
            let mut v = rf::refusal(
                rf::NOT_FOUND,
                REFUSALS.render("path_missing", &[("path", &quote_str(path_str))]),
            );
            rf::with(&mut v, "path", json!(path_str));
            return v;
        }
        Ok(Listing::NotADir) => {
            return rf::bad(
                "list",
                "path",
                &REFUSALS.render("not_a_dir", &[("path", &quote_str(path_str))]),
            )
        }
        Err(e) => return fs_refusal("list", "path", root, path_str, e),
    };
    let mut files: Vec<Value> = Vec::new();
    for entry in entries {
        let name = fantastic_fs::file_name(&entry);
        // The entry's path AS A CALLER NAMES IT — under the listed dir, links not
        // followed (the normalised path joined with the entry name), so an
        // exposed symlinked dir lists what it serves.
        let rel = match norm(path_str).as_deref() {
            None | Some(".") => name.clone(),
            Some(base) => format!("{base}/{name}"),
        };
        let mut obj = Map::new();
        obj.insert("name".to_string(), json!(name));
        obj.insert("path".to_string(), json!(rel));
        if entry.is_dir() {
            obj.insert("type".to_string(), json!("dir"));
        } else {
            obj.insert("type".to_string(), json!("file"));
            // A stat that fails (a dangling symlink) reports -1.
            let size = std::fs::metadata(&entry).map_or(-1, |m| m.len() as i64);
            obj.insert("size".to_string(), json!(size));
        }
        files.push(Value::Object(obj));
    }
    json!({
        "path": path_str,
        "files": files,
        "origin": REFUSALS.render(
            "list_origin",
            &[("agent_id", &agent_id.to_string()), ("path", path_str)],
        ),
    })
}

/// What `list` found at the path — three branches, told apart before
/// any of them is rendered.
enum Listing {
    Absent,
    NotADir,
    Entries(Vec<PathBuf>),
}

fn list_entries(root: &Path, path: &str) -> Result<Listing, String> {
    if !fantastic_fs::exists(root, path)? {
        return Ok(Listing::Absent);
    }
    if !fantastic_fs::is_dir(root, path)? {
        return Ok(Listing::NotADir);
    }
    Ok(Listing::Entries(fantastic_fs::list_dir(root, path)?))
}

/// `delete path recursive?` — a file, an EMPTY dir, or (`recursive:true`) a
/// dir tree. A symlink is UNLINKED, never followed (so a dangling one is still
/// a deletable name). A bare delete on a populated dir refuses like
/// `rmdir`, naming `recursive`.
fn delete_reply(root: &Result<PathBuf, String>, a: &verbs::Delete, readonly: bool) -> Value {
    if readonly {
        return readonly_refusal();
    }
    let path_str = match target_arg("delete", root, "path", &a.path) {
        Ok(t) => t,
        Err(e) => return e,
    };
    let root = match clamped(root) {
        Ok(r) => r,
        Err(e) => return e,
    };
    // `exists` follows symlinks — a DANGLING link is still a deletable name.
    match (
        fantastic_fs::exists(root, path_str),
        fantastic_fs::is_symlink(root, path_str),
    ) {
        (Ok(false), Ok(false)) => {
            let mut v = rf::refusal(
                rf::NOT_FOUND,
                REFUSALS.render("path_missing", &[("path", &quote_str(path_str))]),
            );
            rf::with(&mut v, "path", json!(path_str));
            return v;
        }
        (Err(e), _) | (_, Err(e)) => return rf::refusal(rf::TRANSPORT_ERROR, e),
        _ => {}
    }
    match fantastic_fs::remove(root, path_str, a.recursive) {
        Ok(()) => json!({"path": path_str, "deleted": true}),
        // the argument left out, not the disk, is why: a resend would fail the same
        Err(e) if !a.recursive && is_populated_dir(root, path_str) => {
            let mut v = rf::refusal_hint(rf::BAD_ARG, e, REFUSALS.text("delete_populated_hint"));
            rf::with(&mut v, "arg", json!("recursive"));
            v
        }
        Err(e) => rf::refusal(rf::TRANSPORT_ERROR, e),
    }
}

/// A directory itself (not a link to one) with something in it.
fn is_populated_dir(root: &Path, path: &str) -> bool {
    matches!(fantastic_fs::is_symlink(root, path), Ok(false))
        && fantastic_fs::list_dir(root, path).is_ok_and(|e| !e.is_empty())
}

fn rename_reply(root: &Result<PathBuf, String>, a: &verbs::Rename, readonly: bool) -> Value {
    if readonly {
        return readonly_refusal();
    }
    let old = match target_arg("rename", root, "old_path", &a.old_path) {
        Ok(t) => t,
        Err(e) => return e,
    };
    let new = match target_arg("rename", root, "new_path", &a.new_path) {
        Ok(t) => t,
        Err(e) => return e,
    };
    let root = match clamped(root) {
        Ok(r) => r,
        Err(e) => return e,
    };
    match fantastic_fs::exists(root, old) {
        Ok(true) => {}
        Ok(false) => {
            let mut v = rf::refusal(
                rf::NOT_FOUND,
                REFUSALS.render("path_missing", &[("path", &quote_str(old))]),
            );
            rf::with(&mut v, "path", json!(old));
            return v;
        }
        Err(e) => return rf::refusal(rf::TRANSPORT_ERROR, e),
    }
    match fantastic_fs::rename(root, old, new) {
        Ok(()) => json!({"old_path": old, "new_path": new}),
        Err(e) => rf::refusal(rf::TRANSPORT_ERROR, e),
    }
}

fn mkdir_reply(root: &Result<PathBuf, String>, a: &verbs::Mkdir, readonly: bool) -> Value {
    if readonly {
        return readonly_refusal();
    }
    let path_str = match target_arg("mkdir", root, "path", &a.path) {
        Ok(t) => t,
        Err(e) => return e,
    };
    let root = match clamped(root) {
        Ok(r) => r,
        Err(e) => return e,
    };
    match fantastic_fs::mkdir(root, path_str) {
        Ok(()) => json!({"path": path_str, "created": true}),
        // a file has the name: a resend would fail the same
        Err(e) if matches!(fantastic_fs::is_file(root, path_str), Ok(true)) => {
            let mut v = rf::refusal(rf::EXISTS, e);
            rf::with(&mut v, "path", json!(path_str));
            v
        }
        Err(e) => rf::refusal(rf::TRANSPORT_ERROR, e),
    }
}

/// The typed arguments of a verb, from the JSON a test writes.
#[cfg(test)]
fn args<T: serde::de::DeserializeOwned>(v: Value) -> T {
    serde_json::from_value(v).expect("typed arguments")
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_clamp;
#[cfg(test)]
mod tests_errors;
#[cfg(test)]
mod tests_path_gate;
#[cfg(test)]
mod tests_paths;
#[cfg(test)]
mod tests_pump_identity;
#[cfg(test)]
mod tests_ratatui;
#[cfg(test)]
mod tests_text;
#[cfg(test)]
mod tests_views;
#[cfg(test)]
mod tests_watch;
#[cfg(test)]
mod tests_watch_missing;

/// The descriptions of this crate's verb and record schemas, by key (#760).
pub(crate) static SCHEMA_TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/schema.txt"));

/// This crate's refusal and error texts, by key (#760).
pub(crate) static REFUSALS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/refusals.txt"));
