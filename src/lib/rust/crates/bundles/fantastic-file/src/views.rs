//! The VIEW AGENTS over the file bridge.
//!
//! A view is a record of this bundle carrying `view: file|folder`, a child of its
//! bridge. This bundle's handler answers it before the bridge's own verbs: its gate
//! is its line on the bridge (`$parent: {call: GRANTS}`) and its own `path` field. Every disk operation is a send to the bridge AS THE VIEW, for
//! the view's own path; a verb naming another path is refused here, before the bridge
//! is asked. The bridge pushes a view its watch changes (`watch::relay_to_views`), so
//! the view is never a kernel watcher of its bridge.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use fantastic_bundle::quote_str;
use fantastic_kernel::declared::kernel::CreateAgent;
use fantastic_kernel::inbox::{InboxItem, InboxReceiver};
use fantastic_kernel::refusal as rf;
use fantastic_kernel::{Agent, AgentId, DynVerb, Item, Kernel, Verb};
use serde_json::{json, Map, Value};

use super::{gate_path, norm, verbs};

pub(crate) const FILE: &str = "file";
pub(crate) const FOLDER: &str = "folder";

/// The verbs a view may send its bridge, nothing else.
const FILE_GRANTS: [&str; 4] = ["read", "write", "watch_path", "unwatch_path"];
const FOLDER_GRANTS: [&str; 3] = ["list", "watch_path", "unwatch_path"];

/// The renderer a view is drawn with (an ES module, `export function mount(ctx)`): one
/// module for a file and a folder, its pure header logic (`file_head.mjs`) spliced in with
/// the `export` keywords dropped.
const RENDERER_JS: &str = include_str!("file_renderer.js");
/// The renderer of a bridge itself, a record with no `view` (#1460).
const BRIDGE_JS: &str = include_str!("bridge_renderer.js");
/// The pure header logic of a file view (an ES module): spliced into [`RENDERER_JS`] here, and
/// served by the canvas page as a module of its own, so the two drawings of a file share it.
pub const HEAD_JS: &str = include_str!("file_head.mjs");

/// A string as a JS literal: JSON, with `<` escaped so no value can end a script.
pub(crate) fn js_string(s: &str) -> String {
    json!(s).to_string().replace('<', "\\u003c")
}

/// THE RENDERER of a record of this bundle: for a view (`view: file|folder`) the module for its
/// kind and path, for a bridge (no `view`) its own; `None` for a `view` of another kind.
pub(crate) fn renderer(meta: &Map<String, Value>) -> Option<String> {
    let Some(kind) = meta.get("view").filter(|v| !v.is_null()) else {
        return Some(BRIDGE_JS.to_string());
    };
    let kind = kind.as_str().filter(|k| *k == FILE || *k == FOLDER)?;
    let path = meta.get("path").and_then(Value::as_str).unwrap_or("");
    Some(
        RENDERER_JS
            .replace("/*{{head}}*/", &HEAD_JS.replace("export ", ""))
            .replace("{{kind}}", &js_string(kind))
            .replace("{{path}}", &js_string(path)),
    )
}

/// The ratatui views of this bundle's records: a file view reads and shows its file; a folder
/// view and the bridge list a directory. A file or folder view subscribes to its own change
/// relay (`watch`), whose hold on the bridge its delete lets go of; the bridge has no such verb.
const FILE_RATATUI: &str = include_str!("file_ratatui.json");
const FOLDER_RATATUI: &str = include_str!("folder_ratatui.json");
const BRIDGE_RATATUI: &str = include_str!("bridge_ratatui.json");

/// THE RATATUI VIEW of a record of this bundle, by its `view` kind (a bridge has none).
pub(crate) fn ratatui(meta: &Map<String, Value>) -> String {
    match meta.get("view").and_then(Value::as_str) {
        Some(FILE) => FILE_RATATUI,
        Some(FOLDER) => FOLDER_RATATUI,
        _ => BRIDGE_RATATUI,
    }
    .to_string()
}

fn plain(x: &str) -> String {
    let x = x.trim_start_matches("./").trim_matches('/');
    if x == "." {
        String::new()
    } else {
        x.to_string()
    }
}

/// Is bridge path `p` inside folder `own` (both the bridge's own, `.` its root)?
fn within_folder(own: &str, p: &str) -> bool {
    let (own, p) = (plain(own), plain(p));
    !p.split('/').any(|s| s == "..")
        && (own.is_empty() || p == own || p.starts_with(&format!("{own}/")))
}

/// Is bridge path `p` file `own` itself?
fn same(own: &str, p: &str) -> bool {
    plain(own) == plain(p)
}

/// One call sent on to the bridge AS THE VIEW, async (#795): the view's call defers, and
/// the bridge's outcome — its result and its raw body — settles it as it came.
async fn forward_bridge(kernel: &Arc<Kernel>, bridge: &str, payload: Value) -> Value {
    let d = match kernel.defer() {
        Ok(d) => d,
        Err(refused) => return refused,
    };
    let k = Arc::clone(kernel);
    crate::call_or_now(
        kernel,
        Item::new(AgentId::from(bridge), payload),
        move |o| async move {
            let status = if fantastic_kernel::is_refused(&o.result) {
                fantastic_kernel::Status::Errored
            } else {
                fantastic_kernel::Status::Completed
            };
            k.settle_deferred(
                d.pid(),
                fantastic_kernel::Outcome::new(Some(d.pid()), status, o.result).with_body(o.body),
            );
        },
    )
    .await;
    Value::Null
}

/// The verbs only a view answers, declared like any other (`watch`, `reveal`,
/// `kernel_reflect`): a record's [`dynamic_verbs`] picks from these.
pub static VIEW_VERBS: [Verb; 3] = [
    Verb::of::<verbs::Watch>("watch", &crate::SCHEMA_TEXTS),
    Verb::of::<verbs::Reveal>("reveal", &crate::SCHEMA_TEXTS),
    Verb::of::<verbs::KernelReflect>("kernel_reflect", &crate::SCHEMA_TEXTS),
];
static WATCH: &Verb = &VIEW_VERBS[0];
static REVEAL: &Verb = &VIEW_VERBS[1];
static KERNEL_REFLECT: &Verb = &VIEW_VERBS[2];

fn dynamic(v: &Verb) -> DynVerb {
    DynVerb::new(
        v.name,
        &v.doc(),
        v.schema().as_object().expect("a verb schema is an object"),
    )
}

/// The verbs a view record answers beside the bridge's (`read`, `write` of a file,
/// `list` of a folder are the bridge's own, declared once): `watch`, for a folder
/// `reveal`, and `kernel_reflect`. None for any other record.
pub(crate) fn dynamic_verbs(meta: &Map<String, Value>) -> Vec<DynVerb> {
    match meta.get("view").and_then(Value::as_str) {
        Some(FILE) => vec![dynamic(WATCH), dynamic(KERNEL_REFLECT)],
        Some(FOLDER) => vec![dynamic(WATCH), dynamic(REVEAL), dynamic(KERNEL_REFLECT)],
        _ => Vec::new(),
    }
}

/// The bridge's disk kind → a folder's event type. Any
/// other kind is None: the relay drops it, it is never relabelled as a change.
fn folder_event(raw: &str) -> Option<&'static str> {
    match raw {
        "added" => Some("added"),
        "modified" => Some("changed"),
        "deleted" => Some("removed"),
        _ => None,
    }
}

/// A view's grant on its bridge: its GRANTS.
fn grants(kind: &str) -> Vec<&'static str> {
    if kind == FILE {
        FILE_GRANTS.to_vec()
    } else {
        FOLDER_GRANTS.to_vec()
    }
}

/// Is the bridge path `target` inside the view's own path `own`?
/// A file is its own path only; a folder is itself and everything under it. An empty
/// `own` is no path at all, so it admits nothing.
pub(crate) fn inside(kind: &str, own: &str, target: &str) -> bool {
    if own.is_empty() {
        return false;
    }
    if kind == FILE {
        return target == own;
    }
    own == "." || target == own || target.starts_with(&format!("{own}/"))
}

/// The `(kind, path)` a caller is scoped to on this bridge,
/// read from the caller's OWN record: a view carries its `view` kind and `path`. None
/// for a caller that is not a view (an operator, or a plain agent holding a line on
/// the bridge).
///
/// Fail closed: a view of ANOTHER bridge, or one with no `path`, is returned with an
/// empty path, which matches nothing.
pub(crate) fn caller_scope(
    kernel: &Arc<Kernel>,
    bridge: &str,
    caller: Option<&AgentId>,
) -> Option<(String, String)> {
    let caller = caller?;
    let meta = kernel.resolve_target(caller.as_str())?.record().meta;
    let kind = meta
        .get("view")
        .and_then(Value::as_str)
        .filter(|k| *k == FILE || *k == FOLDER)?;
    let path = meta.get("path").and_then(Value::as_str).unwrap_or("");
    if meta.get("bridge").and_then(Value::as_str) != Some(bridge) {
        return Some((kind.to_string(), String::new()));
    }
    Some((kind.to_string(), path.to_string()))
}

/// The bridge path a view's relative `rel` names. A file
/// takes no operand but its own path; a folder's operand is inside the folder.
fn bridge_path(kind: &str, own: &str, rel: &str) -> Option<String> {
    if kind == FILE {
        let sub = if rel.is_empty() {
            Some(own.to_string())
        } else {
            norm(rel)
        };
        return (sub.as_deref() == Some(own)).then(|| own.to_string());
    }
    let sub = norm(rel)?;
    if own == "." {
        return Some(sub);
    }
    Some(if sub == "." {
        own.to_string()
    } else {
        format!("{own}/{sub}")
    })
}

/// The bridge path a verb's `path` names, or the refusal.
fn scope(verb: &str, kind: &str, own: &str, rel: Option<&str>) -> Result<String, Value> {
    let rel = rel.unwrap_or("");
    bridge_path(kind, own, rel).ok_or_else(|| {
        let mut v = rf::refusal(
            rf::UNAUTHORIZED,
            crate::REFUSALS.render(
                "agent_outside",
                &[
                    ("verb", verb),
                    ("path", &quote_str(rel)),
                    ("own", &quote_str(own)),
                ],
            ),
        );
        rf::with(
            &mut v,
            "hint",
            Value::String(crate::REFUSALS.text("view_reach_hint").to_string()),
        );
        rf::with(&mut v, "path", Value::String(rel.to_string()));
        v
    })
}

/// One send to the bridge, as the calling view. A send that
/// never settled with a reply is a refusal of its own, never a silent empty answer.
fn bridge_reply(out: fantastic_kernel::Outcome, bridge: &str, verb: &str) -> Value {
    if out.result.is_object() {
        return out.result;
    }
    let mut v = rf::refusal(
        rf::TRANSPORT_ERROR,
        crate::REFUSALS.render("no_reply", &[("bridge", bridge), ("verb", verb)]),
    );
    rf::with(&mut v, "bridge", Value::String(bridge.to_string()));
    v
}

/// THE VIEW'S CALL TO ITS BRIDGE, async (#795): the view's own call DEFERS its
/// settle, the send to the bridge goes out through [`Kernel::call`], and its settle —
/// a message to the view — is mapped by `then` into the view's answer, which settles
/// the view's call. Nothing waits. The view's handler answers `Value::Null` (its
/// settle comes later), or the refusal of a dispatch that cannot defer.
pub(crate) async fn send_bridge<F, Fut>(
    kernel: &Arc<Kernel>,
    bridge: &str,
    verb: &str,
    payload: Value,
    then: F,
) -> Value
where
    F: FnOnce(Value) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Value> + Send + 'static,
{
    let d = match kernel.defer() {
        Ok(d) => d,
        Err(refused) => return refused,
    };
    let (k, b, v) = (Arc::clone(kernel), bridge.to_string(), verb.to_string());
    crate::call_or_now(
        kernel,
        Item::new(AgentId::from(bridge), payload),
        move |o| async move {
            let answer = then(bridge_reply(o, &b, &v)).await;
            let status = if fantastic_kernel::is_refused(&answer) {
                fantastic_kernel::Status::Errored
            } else {
                fantastic_kernel::Status::Completed
            };
            k.settle_deferred(
                d.pid(),
                fantastic_kernel::Outcome::new(Some(d.pid()), status, answer),
            );
        },
    )
    .await;
    Value::Null
}

/// A FOLDER view's `read_stream`: one raw chunk of a file under its path, read from its
/// bridge as the view (its line on the bridge), and handed back with its body at
/// `bytes`: this is how `GET /<view>/file/<path>` serves a folder. Nothing waits: the
/// view's call defers, and the bridge's settle settles it.
pub(crate) async fn read_stream(
    kernel: &Arc<Kernel>,
    id: &AgentId,
    a: &verbs::ReadStream,
) -> Value {
    let meta = kernel
        .resolve_target(id.as_str())
        .map(|e| e.record().meta)
        .unwrap_or_default();
    let own = meta
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let bridge = meta
        .get("bridge")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    // the bridge's path, inside the folder
    if !within_folder(&own, &a.path) {
        return outside("read_stream", a.path.clone(), &own);
    }
    let target = a.path.clone();
    let d = match kernel.defer() {
        Ok(d) => d,
        Err(refused) => return refused,
    };
    let payload =
        json!({"type": "read_stream", "path": target, "offset": a.offset, "length": a.length});
    let (k, b) = (Arc::clone(kernel), bridge.clone());
    crate::call_or_now(
        kernel,
        Item::new(AgentId::from(bridge.as_str()), payload),
        move |o| async move {
            let body = o.body.clone();
            let answer = bridge_reply(o, &b, "read_stream");
            let status = if fantastic_kernel::is_refused(&answer) {
                fantastic_kernel::Status::Errored
            } else {
                fantastic_kernel::Status::Completed
            };
            k.settle_deferred(
                d.pid(),
                fantastic_kernel::Outcome::new(Some(d.pid()), status, answer).with_body(body),
            );
        },
    )
    .await;
    Value::Null
}

/// The bridge's own view of `path` of this kind: one of its children (a view is made
/// under the bridge), found by its record, never by scanning the kernel.
fn find_view(kernel: &Arc<Kernel>, bridge: &Agent, kind: &str, path: &str) -> Option<String> {
    let bid = bridge.id.as_str();
    bridge.child_ids().into_iter().find_map(|id| {
        let meta = kernel.resolve_target(id.as_str())?.record().meta;
        is_view_of(&meta, bid, kind, path).then_some(id.0)
    })
}

/// Reuse the view of `path` on this bridge, or make it — as the
/// asker ([`Kernel::call_for`]), under the bridge; a create defers the call, and its
/// settle settles it (#795). The new view's `can` is its one edge,
/// `$parent: {call: GRANTS}`: the asker hands it out, so it must hold those verbs on
/// the bridge by a line of its own.
///
/// `chosen` is a caller-picked id for the new view. It is taken only when it is free: a
/// `chosen` that is another agent, or a view of another path, is refused; so is a path
/// that already has a view under another id. Nothing is replaced or ignored.
pub(crate) async fn open_view(
    kernel: &Arc<Kernel>,
    bridge: &Arc<Agent>,
    kind: &str,
    path: &str,
    chosen: Option<&str>,
) -> Value {
    let bid = bridge.id.0.clone();
    let existing = find_view(kernel, bridge, kind, path);
    if let Some(chosen) = chosen {
        if let Some(held) = kernel.resolve_target(chosen).map(|a| a.record().meta) {
            if !is_view_of(&held, &bid, kind, path) {
                let mut r = rf::refusal(
                    rf::EXISTS,
                    crate::REFUSALS.render(
                        "already_agent",
                        &[
                            ("chosen", &format!("{chosen:?}")),
                            ("kind", kind),
                            ("path", &format!("{path:?}")),
                        ],
                    ),
                );
                rf::with(&mut r, "id", json!(chosen));
                return r;
            }
            return json!({"id": chosen, "kind": kind, "path": path, "created": false});
        }
        if let Some(existing) = &existing {
            let mut r = rf::refusal(
                rf::EXISTS,
                crate::REFUSALS.render(
                    "already_view",
                    &[
                        ("path", &format!("{path:?}")),
                        ("kind", kind),
                        ("existing", &format!("{existing:?}")),
                    ],
                ),
            );
            rf::with(&mut r, "hint", json!(crate::REFUSALS.text("open_by_id")));
            rf::with(&mut r, "id", json!(existing));
            return r;
        }
    }
    if let Some(existing) = existing {
        return json!({"id": existing, "kind": kind, "path": path, "created": false});
    }
    let own_grants = grants(kind);
    let base = bridge_name(path);
    let mut payload = json!({
        "handler_module": super::HANDLER_MODULE,
        "parent_id": bid,
        "view": kind,
        "bridge": bid,
        "path": path,
        "display_name": base,
        "can": {"$parent": {"call": own_grants}},
    });
    if let Some(chosen) = chosen {
        payload["id"] = json!(chosen);
    }
    // The arguments are judged here first, so a bad chosen id is open_view's own
    // refusal; the create itself is sent for the asker ([`Kernel::call_for`])
    // and checked as it — refused for work that carries no origin at all.
    if let Err(e) = serde_json::from_value::<CreateAgent>(payload.clone()) {
        return rf::bad("open_view", "id", &e.to_string());
    }
    payload["type"] = json!("create_agent");
    // THE CREATE IS A CALL FOR THE ASKER (#795): `open_view` defers, and the create's
    // settle — a message to the bridge — settles it
    let Some(asker) = fantastic_kernel::Asker::current() else {
        return fantastic_kernel::refusal::unknown_agent("kernel");
    };
    let d = match kernel.defer() {
        Ok(d) => d,
        Err(refused) => return refused,
    };
    let (k, kind, path) = (Arc::clone(kernel), kind.to_string(), path.to_string());
    let item = Item::new(AgentId::from("kernel"), payload);
    let slot = Arc::new(std::sync::Mutex::new(Some((k, kind, path))));
    let held = Arc::clone(&slot);
    let settle = move |k: Arc<Kernel>, kind: String, path: String, made: Value| {
        let answer = if made.get("error").is_some() {
            made
        } else {
            let vid = made
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            json!({"id": vid, "kind": kind, "path": path, "created": true})
        };
        let status = if fantastic_kernel::is_refused(&answer) {
            fantastic_kernel::Status::Errored
        } else {
            fantastic_kernel::Status::Completed
        };
        k.settle_deferred(
            d.pid(),
            fantastic_kernel::Outcome::new(Some(d.pid()), status, answer),
        );
    };
    let ack = kernel
        .call_for(&asker, item, move |out| async move {
            if let Some((k, kind, path)) = held.lock().expect("open_view poisoned").take() {
                settle(k, kind, path, out.result);
            }
        })
        .await;
    if ack.status != fantastic_kernel::Status::Accepted {
        if let Some((k, kind, path)) = slot.lock().expect("open_view poisoned").take() {
            settle(k, kind, path, ack.result);
        }
    }
    Value::Null
}

/// Is this record the view of `path` of this kind on this bridge?
fn is_view_of(meta: &Map<String, Value>, bridge: &str, kind: &str, path: &str) -> bool {
    meta.get("view").and_then(Value::as_str) == Some(kind)
        && meta.get("bridge").and_then(Value::as_str) == Some(bridge)
        && meta.get("path").and_then(Value::as_str) == Some(path)
}

/// The last component of `path`, or `"."` when it has none.
fn bridge_name(path: &str) -> String {
    let base = path.rsplit('/').next().unwrap_or(path);
    if base.is_empty() {
        ".".to_string()
    } else {
        base.to_string()
    }
}

/// The views this bundle is running: each view's relay, by view id.
#[derive(Default, Clone)]
pub(crate) struct Relays {
    held: Arc<Mutex<Table>>,
}

/// The relays, and the views stopped while a `watch` of theirs may still be on its way
/// (its relay is not started once the view is stopped).
#[derive(Default)]
struct Table {
    relays: HashMap<String, Relay>,
    gone: crate::watch::Gone,
}

struct Relay {
    inbox: AgentId,
    bridge: String,
    path: String,
}

/// The inbox a view's relay reads.
pub(crate) fn relay_inbox(view: &str) -> AgentId {
    AgentId::from(format!("{view}#relay"))
}

/// Put one change on a view's relay inbox (the queue is
/// unbounded: it never waits). False, and logged, when the view has no relay inbox.
pub(crate) fn deliver(kernel: &Arc<Kernel>, view: &str, payload: Value) -> bool {
    let inbox = relay_inbox(view);
    let tx = kernel.inboxes.get(&inbox).map(|e| e.clone());
    match tx {
        Some(tx) => {
            tx.send(InboxItem::text(payload));
            true
        }
        None => {
            fantastic_kernel::elog!(
                "  [file_bridge] view relay: {view:?} has no relay inbox; change dropped"
            );
            false
        }
    }
}

/// One bridge `changed` → the view's event, or nothing.
pub(crate) fn relay_event(kind: &str, own: &str, ev: &Value) -> Option<Value> {
    let p = ev.get("path").and_then(Value::as_str)?;
    let raw = ev.get("kind").and_then(Value::as_str);
    let Some(raw) = raw.filter(|k| matches!(*k, "added" | "modified" | "deleted")) else {
        // The bridge reports added / modified / deleted, always. Anything else is a bug
        // upstream: dropped and logged, never relabelled as a change.
        fantastic_kernel::elog!(
            "  [file_bridge] view relay: dropped event with kind {raw:?} for {p:?}"
        );
        return None;
    };
    if kind == FILE {
        if p != own {
            return None;
        }
        return Some(json!({"type": "changed", "path": own, "kind": raw}));
    }
    // its entries, and deeper: a change reaches the relay only for a path the view
    // watches (its own folder, or one its page's file tree opened through it)
    if same(own, p) || !within_folder(own, p) {
        return None; // the folder itself, or outside it
    }
    let name = p.rsplit('/').next().unwrap_or(p);
    Some(json!({"type": folder_event(raw)?, "path": p, "name": name}))
}

/// The view's inbox, drained — each bridge change it is handed
/// becomes the view's own event. The loop ends when the inbox is removed.
async fn relay(
    kernel: Arc<Kernel>,
    view: AgentId,
    mut rx: InboxReceiver,
    kind: String,
    own: String,
) {
    while let Some(item) = rx.recv().await {
        if item.payload.get("type").and_then(Value::as_str) != Some("changed") {
            continue;
        }
        if let Some(out) = relay_event(&kind, &own, &item.payload) {
            kernel.emit(&view, out).await;
        }
    }
}

/// Arm the bridge's disk watch for this view's path once, and
/// relay its changes onto the view. The relay inbox is registered first, so the bridge's
/// first push has a reader.
async fn watch(
    kernel: &Arc<Kernel>,
    relays: &Relays,
    view: &AgentId,
    kind: &str,
    own: &str,
    bridge: &str,
) -> Value {
    if relays
        .held
        .lock()
        .expect("relays")
        .relays
        .contains_key(&view.0)
    {
        return json!({"watching": own, "agent": view.0, "relayed": true});
    }
    let inbox = relay_inbox(&view.0);
    let rx = kernel.ensure_inbox(&inbox);
    let unsent = inbox.clone();
    // the relay starts once the bridge armed its watch: in the settle, as the view
    let (k, relays, view, kind, own_s, bridge_s) = (
        Arc::clone(kernel),
        relays.clone(),
        view.clone(),
        kind.to_string(),
        own.to_string(),
        bridge.to_string(),
    );
    let sent = send_bridge(
        kernel,
        bridge,
        "watch_path",
        fantastic_kernel::verbs::call("watch_path", json!({"path": own})),
        move |r| async move {
            if r.get("error").is_some() {
                k.remove_inbox(&inbox);
                return r;
            }
            let mut table = relays.held.lock().expect("relays");
            // the view was deleted while the bridge armed: its delete let go of the hold
            if table.gone.has(&k, &view.0) {
                drop(table);
                k.remove_inbox(&inbox);
                return rf::unknown_agent(&view.0);
            }
            k.spawn_task(
                &view,
                "watch",
                relay(Arc::clone(&k), view.clone(), rx, kind, own_s.clone()),
            );
            table.relays.insert(
                view.0.clone(),
                Relay {
                    inbox,
                    bridge: bridge_s,
                    path: own_s.clone(),
                },
            );
            json!({"watching": own_s, "agent": view.0, "relayed": false})
        },
    )
    .await;
    if !sent.is_null() {
        // refused before it was sent: the settle above never runs
        kernel.remove_inbox(&unsent);
    }
    sent
}

/// The view is going away — its relay ends, and the bridge stops
/// pushing it changes (its path is let go).
pub(crate) async fn stop(kernel: &Arc<Kernel>, relays: &Relays, view: &Arc<Agent>) {
    let st = {
        let mut table = relays.held.lock().expect("relays");
        table.gone.mark(view);
        table.relays.remove(&view.id.0)
    };
    let Some(st) = st else { return };
    kernel.remove_inbox(&st.inbox);
    // A LIFECYCLE HOOK (Q2: a direct kernel run) whose onward call is a call like
    // any (#795): the bridge lets the path go when its `unwatch_path` runs, and its
    // settle is the row alone. The relay's inbox is already gone, so a change pushed
    // before then reaches nobody.
    let _ack = kernel
        .send(vec![Item::new(
            AgentId::from(st.bridge.as_str()),
            fantastic_kernel::verbs::call("unwatch_path", json!({"path": st.path})),
        )
        .with_reply_to(fantastic_kernel::outcome::ReplyTo::Row)])
        .await;
}

/// The view's verb table: `file` answers read, write, watch, reflect; `folder` answers
/// list, reveal, watch, reflect; both answer `kernel_reflect`, and the other bridge verbs
/// their renderers call are sent on ([`pass_on`]). Anything else is unhandled by the view.
pub(crate) async fn dispatch(
    kernel: &Arc<Kernel>,
    relays: &Relays,
    id: &AgentId,
    kind: &str,
    call: verbs::Call,
) -> Value {
    use verbs::Call;
    let meta = kernel
        .resolve_target(id.as_str())
        .map(|a| a.record().meta)
        .unwrap_or_default();
    let own = meta
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let bridge = meta
        .get("bridge")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    match (kind, call) {
        (_, Call::Reflect(_)) => {
            let watching = relays
                .held
                .lock()
                .expect("relays")
                .relays
                .contains_key(&id.0);
            reflect(kind, id, &meta, watching)
        }
        (FILE, Call::Read(a)) => match scope("read", FILE, &own, a.path.as_deref()) {
            Err(e) => e,
            Ok(target) => {
                let mut body = Map::new();
                body.insert("path".into(), json!(target));
                body.insert("offset".into(), json!(a.offset));
                body.insert("limit".into(), json!(a.limit));
                send_bridge(
                    kernel,
                    &bridge,
                    "read",
                    fantastic_kernel::verbs::call("read", Value::Object(body)),
                    |r| async { r },
                )
                .await
            }
        },
        (FILE, Call::Write(a)) => match scope("write", FILE, &own, a.path.as_deref()) {
            Err(e) => e,
            Ok(target) => {
                let mut body = Map::new();
                body.insert("path".into(), json!(target));
                if let Some(b) = &a.bytes {
                    body.insert("bytes".into(), json!(b));
                }
                if let Some(m) = &a.if_match {
                    body.insert("if_match".into(), json!(m));
                }
                send_bridge(
                    kernel,
                    &bridge,
                    "write",
                    fantastic_kernel::verbs::call("write", Value::Object(body)),
                    |r| async { r },
                )
                .await
            }
        },
        (FILE | FOLDER, Call::Dynamic(c)) if c.name == "watch" => {
            watch(kernel, relays, id, kind, &own, &bridge).await
        }
        // a folder view's `list` names the bridge's path, inside its folder; absent, the folder
        (FOLDER, Call::List(a)) => {
            let path = a.path.unwrap_or_else(|| own.clone());
            pass_on(kernel, kind, &own, &bridge, "list", json!({"path": path})).await
        }
        (FOLDER, Call::Dynamic(c)) if c.name == "reveal" => {
            match serde_json::from_value::<verbs::Reveal>(c.args) {
                Ok(a) => reveal(kernel, &own, &bridge, &a).await,
                Err(e) => rf::bad("reveal", "path", &e.to_string()),
            }
        }
        // the kernel's reflect, SENT ON AS THE VIEW (#795): the reflect's settle answers this call
        (FILE | FOLDER, Call::Dynamic(c)) if c.name == "kernel_reflect" => {
            if let Some(k) = c.args.as_object().and_then(|a| a.keys().next()) {
                return rf::bad(
                    "kernel_reflect",
                    k,
                    crate::REFUSALS.text("reflect_no_field"),
                );
            }
            send_bridge(
                kernel,
                "kernel",
                "reflect",
                json!({"type": "reflect", "detail": "full"}),
                |r| async { r },
            )
            .await
        }
        (FILE, Call::List(a)) => {
            pass_on(kernel, kind, &own, &bridge, "list", json!({"path": a.path})).await
        }
        (FILE, Call::ReadStream(a)) => {
            pass_on(
                kernel,
                kind,
                &own,
                &bridge,
                "read_stream",
                json!({"path": a.path, "offset": a.offset, "length": a.length}),
            )
            .await
        }
        (FOLDER, Call::Read(a)) => {
            pass_on(
                kernel,
                kind,
                &own,
                &bridge,
                "read",
                json!({"path": a.path, "offset": a.offset, "limit": a.limit}),
            )
            .await
        }
        (FOLDER, Call::Write(a)) => {
            pass_on(
                kernel,
                kind,
                &own,
                &bridge,
                "write",
                json!({"path": a.path, "bytes": a.bytes, "if_match": a.if_match}),
            )
            .await
        }
        (FILE | FOLDER, Call::Undo(a)) => {
            pass_on(kernel, kind, &own, &bridge, "undo", json!({"path": a.path})).await
        }
        (FILE | FOLDER, Call::WatchPath(a)) => {
            pass_on(
                kernel,
                kind,
                &own,
                &bridge,
                "watch_path",
                json!({"path": a.path}),
            )
            .await
        }
        (FILE | FOLDER, Call::UnwatchPath(a)) => {
            pass_on(
                kernel,
                kind,
                &own,
                &bridge,
                "unwatch_path",
                json!({"path": a.path}),
            )
            .await
        }
        (_, other) => {
            let verb = super::verb_name(&other);
            let mut v = rf::refusal(
                rf::UNHANDLED,
                crate::REFUSALS.render(
                    "unknown_type",
                    &[("kind", kind), ("type", &quote_str(verb))],
                ),
            );
            rf::with(&mut v, "verb", json!(verb));
            v
        }
    }
}

/// The refusal of a path outside a view's reach.
fn outside(ty: &str, path: String, own: &str) -> Value {
    let mut v = rf::refusal(
        rf::UNAUTHORIZED,
        crate::REFUSALS.render(
            "view_outside",
            &[
                ("ty", ty),
                ("path", &quote_str(&path)),
                ("own", &quote_str(own)),
            ],
        ),
    );
    rf::with(&mut v, "path", Value::String(path));
    v
}

/// THE BRIDGE'S VERBS a view's renderer calls on the view (the page's file tree and
/// previewer, `ctx.page.files` / `ctx.page.preview`) beside the view's own: one is SENT
/// ON AS THE VIEW to its bridge, under the view's own line there, when its `path` (the
/// bridge's own) is in the view's reach: inside a folder view's
/// folder; a file view's own file, or any path for its `list` (names only). `unwatch_path`
/// drops only the caller's own hold: any path, so a retargeted view lets go of its old one.
/// `args` are the verb's own (a `null` field is left out); the bridge's answer, its raw
/// chunk included, is the view's.
async fn pass_on(
    kernel: &Arc<Kernel>,
    kind: &str,
    own: &str,
    bridge: &str,
    ty: &str,
    args: Value,
) -> Value {
    let path = args
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let reaches = ty == "unwatch_path"
        || if kind == FOLDER {
            within_folder(own, &path)
        } else {
            ty == "list" || same(own, &path)
        };
    if !reaches {
        return outside(ty, path, own);
    }
    if bridge.is_empty() {
        return rf::bad(ty, "bridge", crate::REFUSALS.text("no_bridge"));
    }
    let mut payload = Map::new();
    payload.insert("type".to_string(), Value::String(ty.to_string()));
    for (k, v) in args.as_object().into_iter().flatten() {
        if !v.is_null() {
            payload.insert(k.clone(), v.clone());
        }
    }
    forward_bridge(kernel, bridge, Value::Object(payload)).await
}

/// Reflect of a view: what it IS — its kind, path, bridge, and whether its
/// change relay is on (`watching`: the relay is held).
fn reflect(kind: &str, id: &AgentId, meta: &Map<String, Value>, watching: bool) -> Value {
    let sentence = if kind == FILE {
        crate::REFUSALS.text("file_sentence")
    } else {
        crate::REFUSALS.text("folder_sentence")
    };
    json!({
        "id": id.0,
        "sentence": sentence,
        "kind": kind,
        "path": meta.get("path").cloned().unwrap_or(Value::Null),
        "bridge": meta.get("bridge").cloned().unwrap_or(Value::Null),
        "watching": watching,
    })
}

/// Where a path inside the folder sits — the folders to open on the
/// way down. `not_found` when nothing is there.
async fn reveal(kernel: &Arc<Kernel>, own: &str, bridge: &str, a: &verbs::Reveal) -> Value {
    let rel = a.path.as_str();
    let target = match scope("reveal", FOLDER, own, Some(rel)) {
        Ok(t) => t,
        Err(e) => return e,
    };
    let parent = match target.rsplit_once('/') {
        Some((d, _)) => d.to_string(),
        None => ".".to_string(),
    };
    let (rel, own) = (rel.to_string(), own.to_string());
    send_bridge(
        kernel,
        bridge,
        "list",
        fantastic_kernel::verbs::call("list", json!({"path": parent})),
        move |listed| async move {
            let rel = rel.as_str();
            let own = own.as_str();
            if listed.get("error").is_some() {
                return listed;
            }
            let name = target.rsplit('/').next().unwrap_or(&target);
            let present = listed
                .get("files")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .any(|f| f.get("name").and_then(Value::as_str) == Some(name));
            if !present {
                let mut v = rf::refusal(
                    rf::NOT_FOUND,
                    crate::REFUSALS.render("reveal_missing", &[("path", &quote_str(rel))]),
                );
                rf::with(&mut v, "path", json!(rel));
                return v;
            }
            // The path inside the folder: `target` relative to `own`.
            let inside = if own == "." {
                target.clone()
            } else {
                target
                    .strip_prefix(own)
                    .map(|s| s.trim_start_matches('/'))
                    .filter(|s| !s.is_empty())
                    .unwrap_or(".")
                    .to_string()
            };
            let dirs: Vec<String> = match inside.rsplit_once('/') {
                Some((d, _)) => {
                    let parts: Vec<&str> = d.split('/').collect();
                    (0..parts.len()).map(|i| parts[..=i].join("/")).collect()
                }
                None => Vec::new(),
            };
            json!({"revealed": inside, "folder_path": own, "dirs": dirs})
        },
    )
    .await
}

/// The `open_view` verb on a bridge: the arguments checked,
/// then the view reused or made. The path must be exposed (`allow`), as any
/// path verb's is.
pub(crate) async fn open_view_verb(at: super::At, a: verbs::OpenView) -> Value {
    let kind = match a.kind {
        verbs::ViewKind::File => FILE,
        verbs::ViewKind::Folder => FOLDER,
    };
    let (at, path) = fantastic_fs::off(move || {
        let path = open_path(&at, kind, &a.path);
        (at, path.map(|p| (p, a.id)))
    })
    .await;
    match path {
        Ok((path, chosen)) => {
            open_view(&at.kernel, &at.agent, kind, &path, chosen.as_deref()).await
        }
        Err(refused) => refused,
    }
}

/// The path a view of `kind` may open on the bridge `at`, normalised, or the refusal.
fn open_path(at: &super::At, kind: &str, path: &str) -> Result<String, Value> {
    let root = at.root();
    let Some(norm_path) = norm(path) else {
        // absolute, or climbing out: the text names the root (#1293)
        return Err(match super::clamped(&root) {
            Ok(r) => super::path_refusal("open_view", "path", r, path),
            Err(_) => rf::bad("open_view", "path", crate::REFUSALS.text("root_relative")),
        });
    };
    if kind == FILE && norm_path == "." {
        return Err(rf::bad(
            "open_view",
            "path",
            crate::REFUSALS.text("file_path"),
        ));
    }
    match gate_path(
        "open_view",
        "path",
        &root,
        &super::allow_list(&at.meta),
        &norm_path,
    ) {
        Some(refused) => Err(refused),
        None => Ok(norm_path),
    }
}

/// The `validate_meta` judgement on the view field: a view is `file` or `folder`.
pub(crate) fn view_refusal(meta: &Map<String, Value>) -> Option<String> {
    match meta.get("view") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s == FILE || s == FOLDER => None,
        Some(_) => Some(crate::REFUSALS.text("view_kind").to_string()),
    }
}
