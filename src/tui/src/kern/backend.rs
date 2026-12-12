//! THE CANVAS: `canvas_root` under `user` — THE USER SPACE — and every canvas nested
//! under it. Each of its direct children is a CELL on its page (the tree, owner
//! 2026-10-04; v9 2026-11-23; the thin client, canvas phase).
//!
//! ```text
//!   canvas_root                   canvas.tools
//!   ├── exec_bridge_* · setup_* · ai_<hex>   its cells
//!   └── canvas_garage             a nested canvas: a cell here, a page of its own
//! ```
//!
//! THE PAGE IS ITS WEB SIDE: the page calls nothing but this canvas's `web_call`
//! ([`page`]); the canvas does the kernel calls a frame control asks for, as itself,
//! under its own lines, and keeps what is its own (places, hide/min/max/pin, order,
//! background) in the memory store ([`state`]). It follows its children's create,
//! update and delete on its own inbox from its `boot` on ([`follow`]) and tells the
//! page `frame`, `redraw`, `drop` and `canvas` there. What an AI reads of all this is
//! its man text (`backend/docs.md`).
//!
//! `create {record}` makes one direct child; `delete {id}` removes an agent of its
//! subtree.
//!
//! AI CELLS. The canvas makes an AI cell wherever you type something that is not
//! a known kind (design: `tmp/canvas_ai.md`). The cell's AI agent is built from
//! one of the user's SAVED SET-UPS, and only the CLI may read those
//! (`kern/saved`), so the page asks `canvas_root`. The AI is its direct
//! child, on the PROJECT's memory store from its first pass (owner D4,
//! 2026-10-03: no per-cell RAM store; a closed, unkept cell's rows stay in
//! SQLite). Its record holds its own lines (`user`'s inquiries, the store, the system
//! block, its provider), handed out by the canvas node from its own lines; the person
//! reaches it by position (it is in the user space).
//!
//! Its verbs are declared in [`verbs`]; `reflect` and `docs` render them.
//!
//! The host knows NOTHING of the page's composition. `stamp` is the CALLER's:
//! record fields it wants on the cell's backend (the canvas stamps its cell's
//! id, to reconcile its own pairs), copied without being read. `peer_grants` is
//! more lines for the AI, merged into its `can`.
//!
//! KEPT DIALOGS. `keep {id, name?}` records the dialog: a `dialog` row in the
//! memory store under `user`'s key (its name, saved set-up and the record to re-make
//! the AI), the newest row per AI winning — `rename` adds one. `dialogs` lists
//! them. `reopen {id, stamp?, peer_grants?}` binds a new cell to the dialog: the
//! live AI when another cell has it open (ONE dialog in several cells, updating
//! live), else the same AI re-made here — its history is in the store under its
//! own id. Which cells show an AI is the PAGE's count: it deletes the AI when its
//! last cell on it closes.

use std::sync::Arc;

use async_trait::async_trait;
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::{AgentId, Kernel};
use serde_json::{json, Map, Value};

use fantastic_ai_core::chat_bundle::HANDLER_MODULE as CHAT_HANDLER;
use fantastic_ai::remote_provider::PROVIDER_FIELD;

use fantastic_host::ClientCfg;

/// What [`BackendBundle::pair_specs`] makes of a spec: the provider's spec (none for a spec
/// that is already a chat), the chat's, and the lines the asker supplied.
type PairSpecs = (Option<Map<String, Value>>, Map<String, Value>, Map<String, Value>);
use fantastic_host::cps::{self, Done};
use fantastic_host::Host;

/// The `handler_module` this bundle answers to.
pub const HANDLER_MODULE: &str = "canvas.tools";

pub mod follow;
pub mod page;
pub mod record;
pub mod state;
pub mod verbs;
#[cfg(test)]
mod tests;

/// What the bundle is for, and how an AI places, views and connects what it makes on a
/// canvas; how to call it is rendered from its declared verbs (`docs`, `reflect`).
const MAN: &str = include_str!("backend/docs.md");

/// THE RENDERER of a canvas shown on another one: its name and a link that opens it.
const CANVAS_RENDERER: &str = include_str!("backend/canvas_renderer.js");


/// WHAT A CANVAS NAMES FOR THE CHATS IT MAKES, read off its record (#920): their store
/// (`memory_store_id`), the system block's view and file (`file_bridge_id`,
/// `system_prompt_file`, copied to each chat), and the person whose questions they ask
/// (`person_id`). The shell's own set-up flows read the main canvas's.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct ChatFields {
    /// The chats' memory store.
    pub store: String,
    /// The system block's file view and the file in it, when the view is in the tree.
    pub prompt: Option<(String, String)>,
    /// The person a chat asks its questions of.
    pub person: Option<String>,
}

impl ChatFields {
    /// `from`'s record's fields. A record naming no store is the refusal.
    pub(crate) fn of(host: &Host, from: &str) -> Result<Self, String> {
        let meta = host.kernel.resolve_target(from).map(|a| a.record().meta).unwrap_or_default();
        let s = |k: &str| meta.get(k).and_then(Value::as_str).filter(|v| !v.is_empty()).map(str::to_string);
        let store = s("memory_store_id").ok_or_else(|| format!("`{from}` names no `memory_store_id`: its chats have no store"))?;
        let prompt = match (s("file_bridge_id"), s("system_prompt_file")) {
            (Some(b), Some(f)) if host.kernel.exists(&b) => Some((b, f)),
            _ => None,
        };
        Ok(Self { store, prompt, person: s("person_id") })
    }
}

/// TEST ONLY: what the blueprint's main canvas names, the system block's view in the tree or not.
#[cfg(test)]
pub(crate) fn chat_fields(prompt: bool) -> ChatFields {
    ChatFields {
        store: "memory".into(),
        prompt: prompt.then(|| ("prompt_file".into(), "prompt.md".into())),
        person: Some("user".into()),
    }
}

/// The memory store canvas `me` keeps its chats, its kept dialogs and its document in.
pub(crate) fn chat_store(host: &Host, me: &AgentId) -> Result<String, String> {
    ChatFields::of(host, me.as_str()).map(|f| f.store)
}

/// What a chat may call on its provider: its line on it.
const PROVIDER_VERBS: [&str; 3] = ["complete", "watch", "capabilities"];

/// The spec fields BOTH records carry: the model the chat runs (the provider's default), and
/// the window it fits the conversation to.
const BOTH: [&str; 2] = ["model", "context_window"];

/// THE CANVAS'S PRESETS (`backend/presets.yaml`): the records the page makes (a terminal,
/// a file view) and the ids it names (the sidebar). Parsed when asked; a broken file is
/// the verb's refusal.
const PRESETS: &str = include_str!("backend/presets.yaml");

/// [`PRESETS`], parsed.
fn stock_presets() -> Result<Map<String, Value>, String> {
    serde_yaml::from_str(PRESETS).map_err(|e| format!("backend/presets.yaml: {e}"))
}

/// Who a canvas verb's kernel calls (`create_agent`, `update_agent`, `delete_agent`) go
/// as. The shell's own calls (the root AI, the saved set-ups) are the operator's. A verb
/// that acts for an asker — the page's leg among them, judged by its own lines like any
/// other — is checked as the asker, rule 5 included (gm rule 7, Q39):
///
/// - its CREATES are the canvas node's own, checked as the asker too
///   ([`create_child`]): the asker's lines must allow the child as asked, and the canvas
///   node sends the create as itself, so its own create line writes the child (its forced
///   values, the garage's forced `can` among them) and its own lines are what it hands
///   out. The child is what both allow;
/// - its deletes and updates go as the asker ([`Host::asker_then`]).
///
/// An asker's flow is a chain of continuations (#795), and a continuation runs with no
/// identity of its own: [`By::here`] CAPTURES the identity of the verb's dispatch (its
/// asker, and the agent's own sender and origin), and each call of the chain is made
/// under it.
#[derive(Debug, Clone)]
pub(crate) enum By {
    /// The in-process shell: [`Host::operator_then`].
    Operator,
    /// The asker of the running dispatch, inside the canvas node's handler.
    Asker { asker: Option<fantastic_kernel::Asker>, agent: fantastic_kernel::Inherited },
}

impl By {
    /// The identity of the dispatch running here: its asker and the agent's own.
    pub(crate) fn here() -> Self {
        By::Asker { asker: fantastic_kernel::Asker::current(), agent: fantastic_kernel::Inherited::capture() }
    }

    fn is_asker(&self) -> bool {
        matches!(self, By::Asker { .. })
    }

    /// `work` under the running agent's own identity (nothing for the operator).
    async fn within<R>(&self, work: impl std::future::Future<Output = R>) -> R {
        match self {
            By::Operator => work.await,
            By::Asker { agent, .. } => agent.clone().scope(work).await,
        }
    }

    /// THE AGENT'S OWN CALL (the operator's for the shell): `then` runs once, with the settle
    /// or the launch's refusal.
    pub(crate) async fn own<F, Fut>(&self, host: &Host, target: &str, payload: Value, then: F)
    where
        F: FnOnce(fantastic_kernel::Outcome) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        match self {
            By::Operator => host.operator_then(target, payload, then).await,
            By::Asker { agent, .. } => agent.clone().scope(host.agent_then(target, payload, then)).await,
        }
    }

    /// [`Self::own`] of a whole item (one that carries a binary body): the agent's own
    /// call, the operator's for the shell.
    pub(crate) async fn own_item<F, Fut>(&self, host: &Host, item: fantastic_kernel::Item, then: F)
    where
        F: FnOnce(fantastic_kernel::Outcome) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        match self {
            By::Operator => fantastic_kernel::send::as_operator(host.kernel.call_then(item, then)).await,
            By::Asker { agent, .. } => agent.clone().scope(host.kernel.call_then(item, then)).await,
        }
    }

    /// [`Self::asker`] of a payload carrying a secret at `secret` (a key): the operator's
    /// for the shell, else checked as the asker.
    pub(crate) async fn asker_secret<F, Fut>(&self, host: &Host, target: &str, payload: Value, secret: &[&str], then: F)
    where
        F: FnOnce(fantastic_kernel::Outcome) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        match self {
            By::Operator => host.operator_secret_then(target, payload, secret, then).await,
            By::Asker { asker, .. } => host.asker_secret_then(asker, target, payload, secret, then).await,
        }
    }

    /// THE ASKER'S CALL (the operator's for the shell).
    pub(crate) async fn asker<F, Fut>(&self, host: &Host, target: &str, payload: Value, then: F)
    where
        F: FnOnce(fantastic_kernel::Outcome) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        match self {
            By::Operator => host.operator_then(target, payload, then).await,
            By::Asker { asker, .. } => host.asker_then(asker, target, payload, then).await,
        }
    }
}

/// The key a canvas verb was given (`add_mcp`, `configure_mcp` `key`), stored in `store`
/// ([`key_store`]). The `set` is checked as the asker (#917): it lands only when the asker
/// holds the store's `set` line; the shell stores as the operator. No asker holds a line
/// on a key's read, so none can read a key back.
async fn store_key(host: &Host, by: &By, store: &str, module: &str, endpoint: &str, key: &str, done: Done<Result<String, String>>) {
    let by2 = by.clone();
    let done = cps::done(move |r: Result<String, String>| async move { by2.within(done(r)).await });
    crate::kern::keys::store(host, by, store, module, endpoint, key, done).await;
}

/// THE KEY STORE OF A FLOW AT canvas node `me` (#918): the one its asker names
/// (`credential_store_id`, its own or its nearest ancestor's: the page leg's web host,
/// the coding CLI's leg), else, for the operator, the one the canvas names.
pub(crate) fn key_store(host: &Host, by: &By, me: &AgentId) -> Result<String, String> {
    match by {
        By::Asker { asker: Some(a), .. } if a.id().is_some() => {
            crate::kern::keys::store_for(host, a.id().expect("an asking agent").as_str())
        }
        _ => crate::kern::keys::store_for(host, me.as_str()),
    }
}

/// THE ASKER'S CHECK of a create under `parent` ([`Kernel::check_asker_create`]) for a
/// create the canvas node then sends as itself; the operator's passes. `Ok` carries the
/// id to make.
pub(crate) async fn asker_may_create(host: &Host, by: &By, parent: &AgentId, record: &Map<String, Value>) -> Result<String, Value> {
    if !by.is_asker() {
        return Ok(record.get("id").and_then(Value::as_str).unwrap_or_default().to_string());
    }
    by.within(async { host.kernel.check_asker_create(parent, record) }).await.map(|ok| ok.id)
}

/// Send `payload` to the root as `by`; `then` gets the reply. For [`By::Asker`]: as the asker.
async fn to_kernel<F, Fut>(host: &Host, by: &By, payload: Value, then: F)
where
    F: FnOnce(Value) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    by.asker(host, "kernel", payload, move |out| then(out.result)).await;
}

/// THE CANVAS'S CREATE of one child, `spec` a `create_agent` payload naming its
/// parent. For [`By::Asker`] (rule 7: "also checked as the asker"):
///
/// 1. the asker's check ([`Kernel::check_asker_create`]) on the child as asked: its
///    bundle, id and fields, and `asked` — the `can` lines the ASKER supplied (`None`:
///    none). The lines the canvas adds itself (the store, the provider, `$parent`, the
///    key) are the canvas node's own hand-outs;
/// 2. the id it answers and the values the asker's lines force go into the spec;
/// 3. the canvas node sends the create AS ITSELF ([`By::own`]): its create line and its
///    cap must allow the child, force their values over it, and hold every line of its
///    `can` (the asker's included).
///
/// For [`By::Operator`]: the operator's create. A `meta` in `spec` is carried to the
/// parent (the canvas places the cell by it). `then` gets the reply.
async fn create_child<F, Fut>(host: &Host, by: &By, mut spec: Map<String, Value>, asked: Option<Value>, then: F)
where
    F: FnOnce(Value) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    if !by.is_asker() {
        return by.own(host, "kernel", Value::Object(spec), move |out| then(out.result)).await;
    }
    let parent = AgentId::from(spec.get("parent_id").and_then(Value::as_str).unwrap_or(""));
    // the entries of `agents` (#918) are the asker's creates too: each checked as the asker
    // under the same parent (the new agent's subtree is under it), its id and forced
    // values written into the entry
    let mut entries = match spec.remove("agents") {
        Some(Value::Array(a)) => a,
        _ => Vec::new(),
    };
    for entry in &mut entries {
        let Some(e) = entry.as_object_mut() else { continue };
        let record: Map<String, Value> = e.iter().filter(|(k, _)| !matches!(k.as_str(), "can" | "meta" | "agents")).map(|(k, v)| (k.clone(), v.clone())).collect();
        match by.within(async { host.kernel.check_asker_create(&parent, &record) }).await {
            Err(refused) => return then(refused).await,
            Ok(ok) => {
                e.insert("id".into(), json!(ok.id));
                e.extend(ok.forced);
            }
        }
    }
    if !entries.is_empty() {
        spec.insert("agents".into(), Value::Array(entries));
    }
    // `meta` is the parent's to read, never a record field
    let mut record: Map<String, Value> = spec.iter().filter(|(k, _)| !matches!(k.as_str(), "type" | "parent_id" | "can" | "meta" | "agents")).map(|(k, v)| (k.clone(), v.clone())).collect();
    if let Some(can) = asked.filter(|c| c.as_object().is_none_or(|m| !m.is_empty())) {
        record.insert("can".into(), can);
    }
    // the check reads the identity of the running dispatch: the captured one
    let checked = by.within(async { host.kernel.check_asker_create(&parent, &record) }).await;
    match checked {
        Err(refused) => then(refused).await,
        Ok(ok) => {
            spec.insert("id".into(), json!(ok.id));
            spec.extend(ok.forced);
            by.own(host, "kernel", Value::Object(spec), move |out| then(out.result)).await;
        }
    }
}

/// The provider's id of the AI `ai` that [`BackendBundle::make_ai`] makes.
pub(crate) fn provider_id(ai: &str) -> String {
    format!("{ai}_provider")
}

/// A spec field the provider's record does not carry: one the CHAT's record declares (its
/// conversation's settings, its prompt, its request knobs, #632) but [`BOTH`].
fn chat_only(k: &str) -> bool {
    !BOTH.contains(&k) && fantastic_ai::chat::RECORD.schema()["properties"].get(k).is_some()
}

/// The share of `spec` that sits on the CHAT's record: its own fields, its knobs and the
/// shared ones.
pub(crate) fn chat_part(spec: &Map<String, Value>) -> Map<String, Value> {
    spec.iter().filter(|(k, _)| chat_only(k) || BOTH.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect()
}

/// ONE AI spec split onto the pair's two records (#632): the PROVIDER's share (every field
/// the chat's record does not own) and the CHAT's ([`chat_part`]). The one split
/// [`BackendBundle::pair_specs`] makes and a saved set-up is judged by
/// (`kern::saved::save`).
pub(crate) fn split(spec: &Map<String, Value>) -> (Map<String, Value>, Map<String, Value>) {
    let provider = spec
        .iter()
        .filter(|(k, _)| !chat_only(k))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    (provider, chat_part(spec))
}

/// The provider agent the chat `ai` names, when it is an agent here.
pub(crate) fn provider_of(host: &Host, ai: &str) -> Option<String> {
    let p = host.kernel.resolve_target(ai).and_then(|a| a.record().meta.get(PROVIDER_FIELD).and_then(Value::as_str).map(str::to_string))?;
    host.kernel.exists(p.as_str()).then_some(p)
}

/// The memory-store row kind a kept dialog is recorded as (under `user`'s key).
const DIALOG: &str = "dialog";

/// A saved set-up-record field the dialog snapshot never carries (identity, wiring,
/// authority — added again when the AI is re-made).
const NOT_SNAPSHOT: [&str; 6] = ["id", "parent_id", "guid", "agents", "memory_store_id", "can"];

/// What an AI's line on the memory store calls (the tree's chat line): its rows, `copy`
/// of its own rows to a fork it makes, and `search` (its `grep` searches its rows there).
const STORE_VERBS: [&str; 4] = ["append", "read", "copy", "search"];

/// What a chat calls on `user`: the questions it asks the person. The canvas hands them out
/// from its own line on `user` (round 3, owner); the answers are the person's alone, sent
/// by the page's leg (#918).
const USER_VERBS: [&str; 2] = ["inquiry", "inquiries"];

/// What a chat calls on the project's system block (the `prompt_file` view): the
/// verbs the lib's prompt loader sends it — its text (`read`) and its changes (`watch`).
const PROMPT_VERBS: [&str; 2] = ["read", "watch"];

/// The bundle.
#[derive(Default)]
pub struct BackendBundle;

pub(crate) fn hex8() -> String {
    let mut b = [0u8; 4];
    let _ = getrandom::getrandom(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

impl BackendBundle {
    fn host(kernel: &Arc<Kernel>) -> Option<Host> {
        let root = kernel.root()?.id.0.clone();
        Some(Host { kernel: Arc::clone(kernel), cfg: ClientCfg::here(), root })
    }

    /// `presets`: the canvas's presets (`presets.yaml`: the records a pick or a drop makes,
    /// the sidebar's id, the coding agents' finder's id) and the saved set-ups' default,
    /// `preferred` left out when the canvas may not read the saved set-ups (a nested canvas
    /// holds no line on them). It runs nothing: the '+' popup asks the finder itself.
    async fn presets(host: &Host, done: Done<Value>) {
        crate::kern::saved::shelf(
            host,
            cps::done(move |r: Result<crate::kern::saved::Shelf, String>| async move {
                let answer = match stock_presets() {
                    Ok(mut out) => {
                        if let Ok(sh) = r {
                            out.insert("preferred".into(), json!(sh.preferred));
                        }
                        Value::Object(out)
                    }
                    Err(e) => fantastic_kernel::refusal::refusal(fantastic_kernel::refusal::INVALID_META, e),
                };
                done(answer).await;
            }),
        )
        .await;
    }

    /// `spawn`: `meta` places what it makes on this canvas (the AI's chat, the bundle's instance).
    async fn spawn(host: &Host, by: &By, me: &AgentId, a: verbs::Spawn, meta: Option<Map<String, Value>>, done: Done<Value>) {
        let (host2, by2, me2) = (host.clone(), by.clone(), me.clone());
        crate::kern::saved::shelf(
            host,
            cps::done(move |r: Result<crate::kern::saved::Shelf, String>| async move {
                let (host, by, me) = (host2, by2, me2);
                let stamp = a.stamp;
                let peer = a.peer_grants;
                let shelf = match r {
                    Ok(s) => s,
                    Err(e) => return done(fantastic_kernel::refusal_hint(fantastic_kernel::refusal::NOT_FOUND, e, "the user's saved set-ups are not readable")).await,
                };
                // a STARTER (the double-click's "python agent"): the starter's program
                // folder, and one `py_agent.tools` agent holding its record
                if let Some(kind) = a.bundle.as_deref() {
                    return Self::spawn_bundle(&host, &by, &me, kind, stamp, meta, done).await;
                }
                let name = match a.saved {
                    Some(n) => n,
                    None => match &shelf.preferred {
                        Some(n) => n.clone(),
                        None => {
                            return done(fantastic_kernel::refusal_hint(fantastic_kernel::refusal::NOT_FOUND, "no default AI set-up", "open ⚙ AI set-up: save one and make it your default")).await;
                        }
                    },
                };
                let Some(t) = shelf.saved.iter().find(|t| t.name == name) else {
                    return done(fantastic_kernel::refusal_hint(fantastic_kernel::refusal::NOT_FOUND, format!("no saved set-up `{name}`"), "open ⚙ AI set-up to see your saved set-ups")).await;
                };
                if let Err(r) = crate::kern::setup::check_backend(&host, &t.handler()) {
                    return done(fantastic_kernel::refusal_hint(fantastic_kernel::refusal::BAD_ARG, format!("saved set-up `{name}` is not an AI set-up: {}", r["error"].as_str().unwrap_or("")), "open ⚙ AI set-up to see your saved set-ups")).await;
                }
                let ai = format!("ai_{}", hex8());
                let mut spec: Map<String, Value> = t.record.clone();
                spec.extend(stamp);
                // what the set-up is stays what it is, whatever the stamp says
                spec.insert("handler_module".into(), json!(t.handler()));
                let (handler, model) = (t.handler(), t.model());
                let (h2, by2, ai2, name2, me3) = (host.clone(), by.clone(), ai.clone(), name.clone(), me.clone());
                Self::make_ai_placed(
                    &host,
                    &by,
                    &me,
                    &me,
                    &ai,
                    spec,
                    peer,
                    meta,
                    cps::done(move |r: Result<(), String>| async move {
                        match r {
                            // EVERY dialog is KEPT from its start (owner 2026-10-12: no ephemeral
                            // chats — the canvas and the terminal keep them alike): listed for reopening
                            Ok(()) => {
                                let ai3 = ai2.clone();
                                Self::keep_with(
                                    &h2,
                                    &by2,
                                    &me3,
                                    ai2,
                                    None,
                                    Some(name2.clone()),
                                    cps::done(move |kept: Value| async move {
                                        if kept.get("error").is_some() {
                                            return done(kept).await;
                                        }
                                        done(json!({"id": ai3, "root": ai3, "saved": name2, "handler_module": handler, "model": model,
                                               "dialog_name": kept["name"]}))
                                        .await;
                                    }),
                                )
                                .await;
                            }
                            Err(e) => done(fantastic_kernel::refusal(fantastic_kernel::refusal::BAD_ARG, format!("spawn: the AI from saved set-up `{name2}`: {e}"))).await,
                        }
                    }),
                )
                .await;
            }),
        )
        .await;
    }

    /// A starter placed (owner's workflow b): ONE `py_agent.tools` agent made under
    /// `canvas_root`, its record naming the `starter` and the NEW folder its program goes
    /// in (`programs/py_<hex>/` of the state folder), with `PATH` for the program. At its
    /// first boot the agent writes the starter's files there and takes its program
    /// settings on its own record.
    async fn spawn_bundle(
        host: &Host,
        by: &By,
        me: &AgentId,
        kind: &str,
        stamp: Map<String, Value>,
        meta: Option<Map<String, Value>>,
        done: Done<Value>,
    ) {
        let state = match host.kernel.state_dir() {
            Ok(p) => p,
            Err(e) => return done(fantastic_kernel::refusal(fantastic_kernel::refusal::NOT_FOUND, format!("spawn: the state folder: {e}"))).await,
        };
        let name = format!("py_{}", &hex8()[..6]);
        let id = format!("{name}_1");
        let folder = state.join("programs").join(&id).display().to_string();
        let mut spec = stamp;
        for (k, v) in [("starter", json!(kind)), ("folder", json!(folder)), ("inherit_env", json!(["PATH"]))] {
            spec.insert(k.into(), v);
        }
        for (k, v) in [("type", json!("create_agent")), ("parent_id", json!(me.0)), ("id", json!(id)), ("handler_module", json!(fantastic_py_agent::HANDLER_MODULE))] {
            spec.insert(k.into(), v);
        }
        let asked = spec.get("can").cloned();
        spec.remove("meta");
        if let Some(m) = meta {
            spec.insert("meta".into(), Value::Object(m));
        }
        create_child(host, by, spec, asked, move |r| async move {
            if let Some(e) = r.get("error").and_then(Value::as_str) {
                return done(fantastic_kernel::refusal(fantastic_kernel::refusal::BAD_ARG, format!("spawn: the python agent `{id}`: {e}"))).await;
            }
            done(json!({"id": id, "root": id, "folder": folder, "kind": "bundle"})).await;
        })
        .await;
    }

    /// Make AI `ai` under `me`: the CHAT `ai` (`ai_chat.tools`, `provider_id` naming the
    /// provider) and its PROVIDER (`<ai>_provider`: the spec's backend handler, endpoint,
    /// models, key, prices) as the chat's child, in ONE create (#918 rule C), both on the
    /// project's memory store from the first pass (owner D4).
    /// The chat's record holds its lines on the store and on the provider's `complete` / `watch`;
    /// the provider's its line on the store (and its key's `get`). A spec whose handler is
    /// `ai_chat.tools` makes the chat alone, on the provider it names (#632: the caller names the
    /// provider; a new one is made only when none is named). A refused create makes neither.
    /// Its create goes as `by` ([`create_child`]: for an asker, checked as the asker with the
    /// lines the asker supplied, then made by the canvas node `me`).
    /// `from` is the record naming the chats' store, system block and person ([`ChatFields`]):
    /// a canvas's own, or the main canvas's for the shell's flows.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn make_ai(host: &Host, by: &By, me: &AgentId, from: &AgentId, ai: &str, spec: Map<String, Value>, peer: Map<String, Value>, done: Done<Result<(), String>>) {
        Self::make_ai_placed(host, by, me, from, ai, spec, peer, None, done).await;
    }

    /// [`Self::make_ai`], the chat's create carrying `meta` to `me` (a canvas places the
    /// chat's cell by it; the provider is placed in free space).
    #[allow(clippy::too_many_arguments)]
    async fn make_ai_placed(
        host: &Host,
        by: &By,
        me: &AgentId,
        from: &AgentId,
        ai: &str,
        mut spec: Map<String, Value>,
        peer: Map<String, Value>,
        meta: Option<Map<String, Value>>,
        done: Done<Result<(), String>>,
    ) {
        let handler = spec.get("handler_module").and_then(Value::as_str).unwrap_or("").to_string();
        let alone = handler == CHAT_HANDLER;
        // the store the spec names, else the one `from` names
        let named = spec.get("memory_store_id").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
        let mut fields = match ChatFields::of(host, from.as_str()) {
            Ok(f) => f,
            Err(e) if named.is_none() => return done(Err(e)).await,
            Err(_) => ChatFields::default(),
        };
        if let Some(s) = named {
            fields.store = s;
        }
        if !alone {
            let keys = match key_store(host, by, me) {
                Ok(k) => k,
                Err(e) => return done(Err(e)).await,
            };
            if let Err(e) = crate::kern::keys::attach(host, &keys, &handler, &mut spec) {
                return done(Err(e)).await;
            }
        }
        let (provider, mut chat, asked) = Self::pair_specs(me, ai, &fields, spec, peer);
        if let Some(m) = meta {
            chat.insert("meta".into(), Value::Object(m));
        }
        if provider.is_none() {
            if let Some(p) = chat.get(PROVIDER_FIELD).and_then(Value::as_str) {
                if let Err(e) = Self::is_provider(host, p, ai) {
                    return done(Err(e)).await;
                }
            }
        }
        // ONE create (#918, rule C): the chat with its provider under `agents`, so the
        // chat's line on the provider names an agent the same call makes; a refusal of
        // either makes neither
        if let Some(mut provider) = provider {
            provider.remove("type");
            provider.remove("parent_id");
            chat.insert("agents".into(), json!([provider]));
        }
        create_child(host, by, chat, Some(Value::Object(asked)), move |r| async move {
            match r.get("error").and_then(Value::as_str) {
                Some(e) => done(Err(e.to_string())).await,
                None => done(Ok(())).await,
            }
        })
        .await;
    }

    /// A chat names a provider: an agent here that is not one (its handler is no
    /// `*_backend.tools`) is refused by name. A provider on another kernel (`<guid>|<id>`), or
    /// one not here, is not judged.
    fn is_provider(host: &Host, provider: &str, ai: &str) -> Result<(), String> {
        let Some(handler) = host.kernel.resolve_target(provider).map(|a| a.record().handler_module) else {
            return Ok(());
        };
        if !handler.as_deref().is_some_and(|m| m.ends_with("_backend.tools")) {
            return Err(format!("`{provider}` is not a provider (a `*_backend.tools` agent): `{ai}` cannot name it"));
        }
        Ok(())
    }

    /// The `create_agent` specs (pure) of the PROVIDER of AI `ai` and of the CHAT `ai`, under `me`,
    /// on memory `store`. The provider takes the spec but the chat's own fields (`chat_only`:
    /// those the chat's record declares, its request knobs among them): its line on the store and
    /// its key's `get`. The chat takes those and [`BOTH`]: the lines a new chat cell gets
    /// (`initial-tree.md`) — the person's questions on `user`, the store (`copy` included, for its forks), the
    /// system block `prompt` when that view is here, and its provider's verbs — and the caller's
    /// own lines MERGED over them (the caller's win on a clash). A spec that is already a chat has
    /// no provider (`None`): its `provider_id` is its own. The third part is the lines the ASKER
    /// supplied (the peer's and the caller's): the asker's check holds the asker to them.
    fn pair_specs(me: &AgentId, ai: &str, fields: &ChatFields, mut spec: Map<String, Value>, peer: Map<String, Value>) -> PairSpecs {
        let store = fields.store.as_str();
        let taken = |spec: &mut Map<String, Value>, f: &str| match spec.remove(f) {
            Some(Value::Object(m)) => m,
            _ => Map::new(),
        };
        let caller_can = taken(&mut spec, "can");
        let alone = spec.get("handler_module").and_then(Value::as_str) == Some(CHAT_HANDLER);
        let prov = provider_id(ai);
        let (mut provider, mut chat) = split(&spec);
        if alone {
            chat = spec;
        }
        for (m, id) in [(&mut chat, ai), (&mut provider, prov.as_str())] {
            m.insert("type".into(), json!("create_agent"));
            m.insert("parent_id".into(), json!(me.0));
            m.insert("id".into(), json!(id));
            m.insert("memory_store_id".into(), json!(store));
        }
        chat.insert("handler_module".into(), json!(CHAT_HANDLER));
        // the chat's own lines: the store, its provider's verbs, the peer's and the
        // caller's (the caller's win on a clash); the provider's: the store and,
        // when its record names a key here, `get` on the key store
        let mut can = Map::new();
        if let Some(person) = &fields.person {
            can.insert(person.clone(), json!({"call": USER_VERBS}));
        }
        can.insert(store.to_string(), json!({"call": STORE_VERBS}));
        if let Some((bridge, file)) = &fields.prompt {
            can.insert(bridge.clone(), json!({"call": PROMPT_VERBS}));
            // the project's system block, named as it is made (`kern/prompt`: stamped on
            // every chat that names neither a file nor a bridge of its own)
            if !crate::kern::prompt::names_own(&chat) {
                chat.insert("file_bridge_id".into(), json!(bridge));
                chat.insert("system_prompt_file".into(), json!(file));
            }
        }
        let provider_spec = if alone {
            if let Some(p) = chat.get(PROVIDER_FIELD).and_then(Value::as_str) {
                can.insert(p.to_string(), json!({"call": PROVIDER_VERBS}));
            }
            None
        } else {
            chat.insert(PROVIDER_FIELD.into(), json!(prov));
            can.insert(prov.clone(), json!({"call": PROVIDER_VERBS}));
            let mut prov_can = Map::new();
            prov_can.insert(store.to_string(), json!({"call": STORE_VERBS}));
            // the key line is written here, by the creator, on the store the provider's
            // `credentials` names
            if let Some(keys) = provider.get("credentials").and_then(|c| c.get("store")).and_then(Value::as_str) {
                prov_can.insert(keys.into(), json!({"call": ["get"]}));
            }
            provider.insert("can".into(), Value::Object(prov_can));
            Some(provider)
        };
        let mut asked = peer;
        asked.extend(caller_can);
        can.extend(asked.clone());
        chat.insert("can".into(), Value::Object(can));
        (provider_spec, chat, asked)
    }

    /// Whether `id` sits under `me` (strictly).
    fn below(host: &Host, me: &AgentId, id: &str) -> bool {
        let mut cur = host.kernel.resolve_target(id).and_then(|a| a.record().parent_id);
        let mut hops = 0;
        while let Some(p) = cur {
            if p == me.0 {
                return true;
            }
            hops += 1;
            if hops > 4096 {
                return false;
            }
            cur = host.kernel.resolve_target(p.as_str()).and_then(|a| a.record().parent_id);
        }
        false
    }

    /// `create {record}` — one direct child of this backend agent; `meta` places its cell.
    async fn create(host: &Host, by: &By, me: &AgentId, child: verbs::ChildRecord, meta: Option<Map<String, Value>>, done: Done<Value>) {
        let handler = child.handler_module.clone();
        let handler = handler.as_str();
        let want_id = child.id.clone();
        let rec = child.into_map();
        // an AI is a chat on its provider: asked as either, the chat is the child
        let is_ai = crate::kern::setup::check_backend(host, handler).is_ok() || handler == CHAT_HANDLER;
        let made = if is_ai { CHAT_HANDLER } else { handler };
        // a child asked again is the same child
        if let Some(id) = want_id.as_deref() {
            if let Some(a) = host.kernel.resolve_target(id) {
                let r = a.record();
                if r.parent_id.as_deref() == Some(me.0.as_str()) && r.handler_module.as_deref() == Some(made) {
                    return done(json!({"id": id, "existed": true})).await;
                }
                return done(fantastic_kernel::refusal(fantastic_kernel::refusal::EXISTS, format!("create: `{id}` already exists elsewhere"))).await;
            }
        }
        // an AI is made the way every AI is (`make_ai`): a provider and its chat, on the project's
        // memory store from its first pass, the chat holding its lines on its store and its
        // provider. Equipment that is an AI reaches its memory store through this.
        if is_ai {
            let ai = match want_id {
                Some(id) => id,
                None => format!("ai_{}", hex8()),
            };
            let ai2 = ai.clone();
            return Self::make_ai_placed(
                host,
                by,
                me,
                me,
                &ai,
                rec,
                Map::new(),
                meta,
                cps::done(move |r: Result<(), String>| async move {
                    done(match r {
                        Ok(()) => json!({"id": ai2}),
                        Err(e) => fantastic_kernel::refusal(fantastic_kernel::refusal::BAD_ARG, format!("create: {e}")),
                    })
                    .await;
                }),
            )
            .await;
        }
        let mut spec = rec;
        spec.insert("type".into(), json!("create_agent"));
        spec.insert("parent_id".into(), json!(me.0));
        let asked = spec.get("can").cloned();
        if let Some(m) = meta {
            spec.insert("meta".into(), Value::Object(m));
        }
        create_child(host, by, spec, asked, move |r| async move {
            if let Some(e) = r.get("error").and_then(Value::as_str) {
                return done(fantastic_kernel::refusal(fantastic_kernel::refusal::BAD_ARG, format!("create: {e}"))).await;
            }
            done(r).await;
        })
        .await;
    }

    /// `delete {id}` — an agent of this node's subtree, and its own subtree: a chat takes the
    /// provider that is its child with it (#918).
    async fn delete(host: &Host, by: &By, me: &AgentId, id: &str, done: Done<Value>) {
        if !Self::below(host, me, id) {
            return done(fantastic_kernel::refusal(fantastic_kernel::refusal::NOT_FOUND, format!("delete: no {id:?} under `{}`", me.0))).await;
        }
        to_kernel(host, by, json!({"type": "delete_agent", "id": id}), move |r| async move { done(r).await }).await;
    }

    /// `add_mcp {url, key?}` — ONE remote MCP server as an agent (`mcp_client`):
    /// the key, when given, stored in the credential store bound to the url's
    /// host; the agent made under this node naming it, holding its line `get` on the store.
    async fn add_mcp(host: &Host, by: &By, me: &AgentId, a: verbs::AddMcp, done: Done<Value>) {
        const MCP: &str = fantastic_mcp_client::HANDLER_MODULE;
        let keys = match key_store(host, by, me) {
            Ok(k) => k,
            Err(e) => return done(fantastic_kernel::refusal(fantastic_kernel::refusal::BAD_ARG, format!("add_mcp: {e}"))).await,
        };
        let url = a.url;
        let stored_url = url.clone();
        let (h, by2, me2, keys2) = (host.clone(), by.clone(), me.clone(), keys.clone());
        let after_key = move |r: Result<(), String>| async move {
            if let Err(e) = r {
                return done(fantastic_kernel::refusal(fantastic_kernel::refusal::BAD_ARG, format!("add_mcp: the key: {e}"))).await;
            }
            let host_part = crate::kern::keys::host_of(&url).unwrap_or_default();
            let slug: String = host_part.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
            let id = format!("mcp_{}_{}", slug.trim_matches('_'), hex8());
            let mut spec = Map::new();
            spec.insert("type".into(), json!("create_agent"));
            spec.insert("parent_id".into(), json!(me2.0));
            spec.insert("id".into(), json!(id));
            spec.insert("handler_module".into(), json!(MCP));
            spec.insert("url".into(), json!(url));
            spec.insert("can".into(), json!({}));
            if let Ok(r) = crate::kern::keys::ref_for(MCP, &url) {
                if crate::kern::keys::has(&h, &keys2, &r) {
                    spec.insert("credentials".into(), json!({"store": keys2, "ref": r}));
                    // its line on the store, written here by the creator: `create_agent` boots it, and its
                    // boot already lists the server's tools with the key
                    spec.insert("can".into(), json!({keys2.clone(): {"call": ["get"]}}));
                }
            }
            create_child(&h, &by2, spec, None, move |r| async move {
                if let Some(e) = r.get("error").and_then(Value::as_str) {
                    return done(fantastic_kernel::refusal(fantastic_kernel::refusal::BAD_ARG, format!("add_mcp: {e}"))).await;
                }
                done(json!({"id": id})).await;
            })
            .await;
        };
        match a.key {
            Some(key) => {
                store_key(host, by, &keys, MCP, &stored_url, &key, cps::done(move |r: Result<String, String>| async move { after_key(r.map(|_| ())).await })).await;
            }
            None => after_key(Ok(())).await,
        }
    }

    /// `configure_mcp {id, url?, key?}` — an MCP agent's SETTINGS (owner 2026-10-11:
    /// "settings to edit mcp and reset"): a new url and / or key (stored bound to
    /// the url's host, named on the record), then `boot` — it connects again and
    /// lists the server's tools. Neither given: a reset (reconnect as it is).
    async fn configure_mcp(host: &Host, by: &By, a: verbs::ConfigureMcp, done: Done<Value>) {
        const MCP: &str = fantastic_mcp_client::HANDLER_MODULE;
        let id = a.id;
        let Some(meta) = Self::meta_of(host, &id) else {
            return done(fantastic_kernel::refusal(fantastic_kernel::refusal::NOT_FOUND, format!("configure_mcp: no agent {id:?}"))).await;
        };
        if host.kernel.resolve_target(id.as_str()).and_then(|a| a.record().handler_module.clone()).as_deref() != Some(MCP) {
            return done(fantastic_kernel::refusal(fantastic_kernel::refusal::BAD_ARG, format!("configure_mcp: {id:?} is not an MCP agent"))).await;
        }
        let url = match a.url {
            Some(u) => u,
            None => match meta.get("url").and_then(Value::as_str) {
                Some(u) => u.to_string(),
                None => return done(fantastic_kernel::refusal(fantastic_kernel::refusal::BAD_ARG, format!("configure_mcp: {id:?} records no url"))).await,
            },
        };
        // the MCP agent's canvas: the node it sits under
        let at = host.kernel.resolve_target(id.as_str()).and_then(|a| a.parent_id.clone()).unwrap_or_else(|| AgentId::from(id.as_str()));
        let keys = match key_store(host, by, &at) {
            Ok(k) => k,
            Err(e) => return done(fantastic_kernel::refusal(fantastic_kernel::refusal::BAD_ARG, format!("configure_mcp: {e}"))).await,
        };
        let stored_url = url.clone();
        let (h, by2, keys2) = (host.clone(), by.clone(), keys.clone());
        let after_key = move |r: Result<(), String>| async move {
            if let Err(e) = r {
                return done(fantastic_kernel::refusal(fantastic_kernel::refusal::BAD_ARG, format!("configure_mcp: the key: {e}"))).await;
            }
            let mut upd = json!({"type": "update_agent", "id": id, "url": url});
            // the key for the url's host, when one is stored — named; its line `get` is the
            // canvas's own hand-out (it holds the line; the asker holds none on the store)
            let mut key_line = None;
            if let Ok(r) = crate::kern::keys::ref_for(MCP, &url) {
                if crate::kern::keys::has(&h, &keys2, &r) {
                    upd["credentials"] = json!({"store": keys2, "ref": r});
                    let mut can = meta.get("can").and_then(Value::as_object).cloned().unwrap_or_default();
                    can.insert(keys2.clone(), json!({"call": ["get"]}));
                    key_line = Some(json!({"type": "update_agent", "id": id, "can": can}));
                }
            }
            let (h2, by3) = (h.clone(), by2.clone());
            // the reconnect is the asker's too: it updated the agent, it boots it
            let reboot = move |done: Done<Value>| async move {
                let (h5, by5) = (h2.clone(), by3.clone());
                by5.asker(&h5, &id.clone(), json!({"type": "boot"}), move |b| async move {
                    if let Some(e) = b.result.get("error").and_then(Value::as_str) {
                        return done(fantastic_kernel::refusal(fantastic_kernel::refusal::BAD_ARG, format!("configure_mcp: reconnecting: {e}"))).await;
                    }
                    done(json!({"id": id, "url": url})).await;
                })
                .await;
            };
            let (h4, by4) = (h.clone(), by2.clone());
            to_kernel(&h, &by2, upd, move |r| async move {
                if let Some(e) = r.get("error").and_then(Value::as_str) {
                    return done(fantastic_kernel::refusal(fantastic_kernel::refusal::BAD_ARG, format!("configure_mcp: {e}"))).await;
                }
                match key_line {
                    None => reboot(done).await,
                    Some(line) => {
                        by4.own(&h4, "kernel", line, move |out| async move {
                            if let Some(e) = out.result.get("error").and_then(Value::as_str) {
                                return done(fantastic_kernel::refusal(fantastic_kernel::refusal::BAD_ARG, format!("configure_mcp: the key line: {e}"))).await;
                            }
                            reboot(done).await;
                        })
                        .await;
                    }
                }
            })
            .await;
        };
        match a.key {
            Some(key) => {
                store_key(host, by, &keys, MCP, &stored_url, &key, cps::done(move |r: Result<String, String>| async move { after_key(r.map(|_| ())).await })).await;
            }
            None => after_key(Ok(())).await,
        }
    }

    /// `canvases` — every canvas, the main one (declarative `main: true`) first.
    fn canvases(host: &Host) -> Value {
        let mut out: Vec<Value> = crate::kern::web::canvases(host)
            .into_iter()
            .map(|id| {
                let m = Self::meta_of(host, &id).unwrap_or_default();
                json!({"id": id, "main": m.get("main") == Some(&json!(true)),
                    "name": m.get("display_name").and_then(Value::as_str).unwrap_or(id.strip_prefix("canvas_").unwrap_or(&id))})
            })
            .collect();
        out.sort_by_key(|c| c["main"] != json!(true));
        json!({"canvases": out})
    }

    fn meta_of(host: &Host, id: &str) -> Option<Map<String, Value>> {
        host.kernel.resolve_target(id).map(|a| a.record().meta.clone())
    }

    /// The kept dialogs: `dialog` rows in the AI store, the newest row per AI wins — `{id: {name,
    /// saved set-up, record}}`. Read with [`By::own`]: inside a handler (the canvas
    /// node's) the read is that agent's, checked against its own line on the
    /// store, and the rows are those under its own key; from the shell, the operator's. `done`
    /// gets them with the read's settle.
    pub(crate) async fn dialogs_map(host: &Host, by: &By, me: &AgentId, done: Done<Result<Map<String, Value>, String>>) {
        let store = match chat_store(host, me) {
            Ok(s) => s,
            Err(e) => return done(Err(e)).await,
        };
        by.own(host, &store, json!({"type": "read", "kinds": [DIALOG]}), move |out| async move {
            let r = out.result;
            if let Some(e) = r.get("error").and_then(Value::as_str) {
                return done(Err(format!("backend: reading the kept dialogs: {e}"))).await;
            }
            let mut out = Map::new();
            for row in r["rows"].as_array().cloned().unwrap_or_default() {
                if let Some(ai) = row.get("ai").and_then(Value::as_str) {
                    out.insert(ai.to_string(), json!({"name": row.get("name"), "saved": row.get("saved"), "record": row.get("record")}));
                }
            }
            done(Ok(out)).await;
        })
        .await;
    }

    /// One `dialog` row: AI `ai` kept as `name`. Appended with [`By::own`], as
    /// [`Self::dialogs_map`] reads: under the key of the agent whose handler runs it.
    async fn save_dialog(host: &Host, by: &By, me: &AgentId, ai: &str, d: &Value, done: Done<Result<(), String>>) {
        let store = match chat_store(host, me) {
            Ok(s) => s,
            Err(e) => return done(Err(e)).await,
        };
        let row = json!({"kind": DIALOG, "ai": ai, "name": d.get("name"), "saved": d.get("saved"), "record": d.get("record")});
        by.own(host, &store, json!({"type": "append", "rows": [row]}), move |out| async move {
            done(match out.result.get("error").and_then(Value::as_str) {
                Some(e) => Err(format!("backend: could not record the dialog: {e}")),
                None => Ok(()),
            })
            .await;
        })
        .await;
    }

    /// KEEP: the AI is on the project's memory store from its first pass, so a
    /// kept dialog is a recorded one — its name, saved set-up and how to re-make it.
    async fn keep(host: &Host, by: &By, me: &AgentId, a: verbs::Keep, done: Done<Value>) {
        Self::keep_with(host, by, me, a.id, a.name, None, done).await;
    }

    /// `keep`, with the saved set-up the AI was made from (`spawn` hands it over;
    /// the dialog row is the only place it is written).
    async fn keep_with(host: &Host, by: &By, me: &AgentId, ai: String, name: Option<String>, saved: Option<String>, done: Done<Value>) {
        let Some(meta) = Self::meta_of(host, &ai) else {
            return done(fantastic_kernel::refusal(fantastic_kernel::refusal::NOT_FOUND, format!("keep: no AI {ai:?}"))).await;
        };
        let (h, by2, me2) = (host.clone(), by.clone(), me.clone());
        Self::dialogs_map(
            host,
            by,
            me,
            cps::done(move |r: Result<Map<String, Value>, String>| async move {
                let host = h;
                let dialogs = match r {
                    Ok(d) => d,
                    Err(e) => return done(fantastic_kernel::refusal(fantastic_kernel::refusal::NOT_FOUND, e)).await,
                };
                if let Some(d) = dialogs.get(&ai) {
                    return done(json!({"kept": ai, "name": d["name"]})).await;
                }
                let snapshot = |m: &Map<String, Value>| -> Map<String, Value> {
                    m.iter().filter(|(k, _)| !NOT_SNAPSHOT.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect()
                };
                // the handler is on the record, not in its meta
                let handler_of = |id: &str| host.kernel.resolve_target(id).and_then(|a| a.record().handler_module);
                // the pair `make_ai` made is ONE provider-shaped record: the provider's fields under the
                // chat's, the provider's handler (a saved set-up's shape); a chat on a provider of its own
                // stays a chat record naming it
                let (mut record, handler) = match Self::meta_of(&host, &provider_id(&ai)).filter(|_| provider_of(&host, &ai).as_deref() == Some(provider_id(&ai).as_str())) {
                    Some(pm) => {
                        let mut r = snapshot(&pm);
                        r.extend(snapshot(&meta).into_iter().filter(|(k, _)| k != PROVIDER_FIELD));
                        (r, handler_of(&provider_id(&ai)))
                    }
                    None => (snapshot(&meta), handler_of(&ai)),
                };
                record.insert("handler_module".into(), json!(handler));
                let name = name.unwrap_or_else(|| ai.clone());
                let d = json!({"name": name, "saved": saved, "record": record});
                Self::save_dialog(
                    &host,
                    &by2,
                    &me2,
                    &ai.clone(),
                    &d,
                    cps::done(move |r: Result<(), String>| async move {
                        done(match r {
                            Ok(()) => json!({"kept": ai, "name": name}),
                            Err(e) => fantastic_kernel::refusal(fantastic_kernel::refusal::BAD_ARG, e),
                        })
                        .await;
                    }),
                )
                .await;
            }),
        )
        .await;
    }

    async fn rename(host: &Host, by: &By, me: &AgentId, a: verbs::Rename, done: Done<Value>) {
        let ai = a.id;
        let name = a.name;
        let (h, by2, me2) = (host.clone(), by.clone(), me.clone());
        Self::dialogs_map(
            host,
            by,
            me,
            cps::done(move |r: Result<Map<String, Value>, String>| async move {
                let dialogs = match r {
                    Ok(d) => d,
                    Err(e) => return done(fantastic_kernel::refusal(fantastic_kernel::refusal::NOT_FOUND, e)).await,
                };
                let Some(mut d) = dialogs.get(&ai).cloned() else {
                    return done(fantastic_kernel::refusal_hint(fantastic_kernel::refusal::NOT_FOUND, format!("rename: no kept dialog {ai:?}"), "keep it first")).await;
                };
                d["name"] = json!(name);
                let named = d["name"].clone();
                Self::save_dialog(
                    &h,
                    &by2,
                    &me2,
                    &ai.clone(),
                    &d,
                    cps::done(move |r: Result<(), String>| async move {
                        done(match r {
                            Ok(()) => json!({"id": ai, "name": named}),
                            Err(e) => fantastic_kernel::refusal(fantastic_kernel::refusal::BAD_ARG, e),
                        })
                        .await;
                    }),
                )
                .await;
            }),
        )
        .await;
    }

    async fn dialogs(host: &Host, by: &By, me: &AgentId, done: Done<Value>) {
        let h = host.clone();
        Self::dialogs_map(
            host,
            by,
            me,
            cps::done(move |r: Result<Map<String, Value>, String>| async move {
                done(match r {
                    Ok(d) => json!({"dialogs": d.iter().map(|(id, v)| json!({
                        "id": id, "name": v.get("name"), "saved": v.get("saved"),
                        "live": h.kernel.exists(id.as_str()),
                    })).collect::<Vec<_>>()}),
                    Err(e) => fantastic_kernel::refusal(fantastic_kernel::refusal::NOT_FOUND, e),
                })
                .await;
            }),
        )
        .await;
    }

    /// REOPEN a kept dialog in a new cell: the live AI when another cell has it
    /// open (one dialog, several cells), else the same AI re-made here
    /// — its history is in the memory store under its own id.
    /// `meta` places the re-made AI's cell; a live one is where it is.
    async fn reopen(host: &Host, by: &By, me: &AgentId, a: verbs::Reopen, meta: Option<Map<String, Value>>, done: Done<Value>) {
        let ai = a.id;
        let (h, by2, me2) = (host.clone(), by.clone(), me.clone());
        Self::dialogs_map(
            host,
            by,
            me,
            cps::done(move |r: Result<Map<String, Value>, String>| async move {
                let dialogs = match r {
                    Ok(d) => d,
                    Err(e) => return done(fantastic_kernel::refusal(fantastic_kernel::refusal::NOT_FOUND, e)).await,
                };
                let Some(d) = dialogs.get(&ai) else {
                    return done(fantastic_kernel::refusal(fantastic_kernel::refusal::NOT_FOUND, format!("reopen: no kept dialog {ai:?}"))).await;
                };
                let stamp = a.stamp;
                let peer = a.peer_grants;
                let (saved, named) = (d.get("saved").cloned(), d.get("name").cloned());
                if h.kernel.exists(ai.as_str()) {
                    return done(json!({"id": ai, "root": ai, "saved": saved, "name": named, "shared": true})).await;
                }
                let mut spec: Map<String, Value> = d.get("record").and_then(Value::as_object).cloned().unwrap_or_default();
                let mut handler = spec.get("handler_module").cloned();
                // a provider named `<ai>_provider` that is still here (one made on its own) is the AI's again: the chat is re-made on it
                let kept = provider_id(&ai);
                if handler.as_ref().and_then(Value::as_str) != Some(CHAT_HANDLER) && h.kernel.exists(&kept) {
                    spec = chat_part(&spec);
                    spec.insert(PROVIDER_FIELD.into(), json!(kept));
                    handler = Some(json!(CHAT_HANDLER));
                }
                spec.extend(stamp);
                // what the dialog's AI is stays what it is, whatever the stamp says
                if let Some(hm) = handler {
                    spec.insert("handler_module".into(), hm);
                }
                let ai2 = ai.clone();
                Self::make_ai_placed(
                    &h,
                    &by2,
                    &me2,
                    &me2,
                    &ai,
                    spec,
                    peer,
                    meta,
                    cps::done(move |r: Result<(), String>| async move {
                        done(match r {
                            Ok(()) => json!({"id": ai2, "root": ai2, "saved": saved, "name": named, "shared": false}),
                            Err(e) => fantastic_kernel::refusal(fantastic_kernel::refusal::BAD_ARG, format!("reopen: re-making the AI: {e}")),
                        })
                        .await;
                    }),
                )
                .await;
            }),
        )
        .await;
    }
}

#[async_trait]
impl Handler for BackendBundle {
    type Call = verbs::Call;

    fn name(&self) -> &str {
        HANDLER_MODULE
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

    fn renderer(&self, _record: &Map<String, Value>) -> Option<String> {
        Some(CANVAS_RENDERER.to_string())
    }

    async fn handle(&self, agent_id: &AgentId, call: Self::Call, kernel: &Arc<Kernel>) -> Result<Reply, BundleError> {
        if let verbs::Call::Reflect(_) = call {
            return Ok(Some(json!({
                "handler_module": HANDLER_MODULE,
                "sentence": MAN.lines().next().unwrap_or(MAN),
            })));
        }
        let Some(host) = Self::host(kernel) else {
            return Ok(Some(fantastic_kernel::refusal(fantastic_kernel::refusal::NOT_FOUND, "canvas: the kernel has no root")));
        };
        // BOOT answers at once: the follower starts, and the state check (hydrate) runs
        // as the canvas, its calls settling later (#795)
        if let verbs::Call::Boot(_) = call {
            follow::start(&host, agent_id);
            let me = agent_id.clone();
            fantastic_kernel::spawn_inherit(async move {
                follow::hydrate(&host, &By::here(), &me).await;
            });
            return Ok(Some(json!({"following": true})));
        }
        // EVERY OTHER VERB answers from a chain of calls (#795): the settle is deferred,
        // and the chain's last step settles it. The identity of this dispatch is captured
        // once ([`By::here`]); each call of the chain is made under it.
        let by = By::here();
        let me = agent_id.clone();
        let reply = fantastic_host::cps::reply_later(kernel, |done| async move {
            match call {
                verbs::Call::WebCall(a) => page::web_call(&host, &by, &me, a.payload, done).await,
                call => Self::run(&host, &by, &me, call, None, done).await,
            }
        })
        .await;
        Ok(Some(reply))
    }

    async fn on_delete(&self, agent_id: &AgentId, kernel: &Arc<Kernel>) -> Result<(), BundleError> {
        follow::stop(kernel, agent_id);
        Ok(())
    }

    async fn on_shutdown(&self, agent_id: &AgentId, kernel: &Arc<Kernel>) -> Result<(), BundleError> {
        follow::stop(kernel, agent_id);
        Ok(())
    }
}

impl BackendBundle {
    /// One of the canvas's own verbs, asked directly or through `web_call` ([`page`]);
    /// `meta` places what `create`, `spawn` and `reopen` make.
    pub(crate) async fn run(host: &Host, by: &By, me: &AgentId, call: verbs::Call, meta: Option<Map<String, Value>>, done: Done<Value>) {
        match call {
            verbs::Call::Reflect(_) | verbs::Call::Boot(_) | verbs::Call::WebCall(_) => {
                done(fantastic_kernel::refusal(fantastic_kernel::refusal::BAD_ARG, "canvas: not one of its own verbs")).await;
            }
            verbs::Call::Create(a) => Self::create(host, by, me, a.record, meta, done).await,
            verbs::Call::Delete(a) => Self::delete(host, by, me, &a.id, done).await,
            verbs::Call::Presets(_) => Self::presets(host, done).await,
            verbs::Call::Spawn(a) => Self::spawn(host, by, me, a, meta, done).await,
            verbs::Call::Keep(a) => Self::keep(host, by, me, a, done).await,
            verbs::Call::Rename(a) => Self::rename(host, by, me, a, done).await,
            verbs::Call::Dialogs(_) => Self::dialogs(host, by, me, done).await,
            verbs::Call::Reopen(a) => Self::reopen(host, by, me, a, meta, done).await,
            verbs::Call::NewCanvas(a) => {
                crate::kern::web::new_canvas(
                    host,
                    by,
                    &me.0,
                    &a.name,
                    cps::done(move |r: Result<String, String>| async move {
                        done(match r {
                            Ok(id) => json!({"id": id}),
                            Err(e) => fantastic_kernel::refusal(fantastic_kernel::refusal::BAD_ARG, e),
                        })
                        .await;
                    }),
                )
                .await;
            }
            verbs::Call::Canvases(_) => done(Self::canvases(host)).await,
            verbs::Call::AddMcp(a) => Self::add_mcp(host, by, me, a, done).await,
            verbs::Call::ConfigureMcp(a) => Self::configure_mcp(host, by, a, done).await,
        }
    }
}

/// The canvas's `create` of an AI record, on a real kernel (the memory store the AI names,
/// its grants, and the spec it is made from).
#[cfg(test)]
pub(crate) mod create_tests {
    use super::*;
    use fantastic_kernel::{Agent, Kernel};
    use std::path::PathBuf;

    /// A registered AI handler, registered under the name it carries.
    pub(crate) struct FakeAi(pub(crate) &'static str);

    fantastic_kernel::stand_in_verbs!(fake_ai_verbs { Ping "ping" {}, Complete "complete" {} });

    #[async_trait]
    impl Handler for FakeAi {
        type Call = fake_ai_verbs::Call;

        fn name(&self) -> &str {
            self.0
        }

        fn man(&self) -> &'static str {
            "A test stand-in AI handler."
        }

        fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
            fake_ai_verbs::VERBS
        }

        fn record(&self) -> &'static fantastic_kernel::RecordDecl {
            fantastic_kernel::fixture_record!()
        }

        async fn handle(&self, _id: &AgentId, call: Self::Call, _k: &Arc<Kernel>) -> Result<Option<Value>, BundleError> {
            Ok(match call {
                fake_ai_verbs::Call::Ping(_) => Some(json!({"pong": true})),
                fake_ai_verbs::Call::Complete(_) => Some(json!({"done": true})),
                fake_ai_verbs::Call::Reflect(_) => None,
            })
        }
    }

    /// The record of a backend that needs a field no saved spec here carries.
    mod needs_field {
        /// The one field its record requires.
        #[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
        #[allow(dead_code)]
        pub struct NeedsField {
            /// A field the specs of these tests do not carry.
            pub needed: String,
        }

        fantastic_kernel::record!(texts: fantastic_kernel::test_support::NO_TEXTS; NeedsField);
    }

    /// A backend whose record is refused at the write (a required field is missing): the make of a pair on it fails.
    struct RefusingAi;

    fantastic_kernel::stand_in_verbs!(refusing_ai_verbs { Ping "ping" {} });

    #[async_trait]
    impl Handler for RefusingAi {
        type Call = refusing_ai_verbs::Call;

        fn name(&self) -> &str {
            "ollama_backend.tools"
        }

        fn man(&self) -> &'static str {
            "A test stand-in backend whose record needs a field."
        }

        fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
            refusing_ai_verbs::VERBS
        }

        fn record(&self) -> &'static fantastic_kernel::RecordDecl {
            &needs_field::RECORD
        }

        async fn handle(&self, _id: &AgentId, call: Self::Call, _k: &Arc<Kernel>) -> Result<Option<Value>, BundleError> {
            Ok(match call {
                refusing_ai_verbs::Call::Ping(_) => Some(json!({"pong": true})),
                refusing_ai_verbs::Call::Reflect(_) => None,
            })
        }
    }

    fantastic_kernel::stand_in_verbs!(store_verbs {
        Append "append" { rows: Vec<serde_json::Value> },
        Read "read" { kinds: Option<Vec<String>> },
    });

    /// A memory store that keeps the rows appended to it and answers a read with all of them.
    #[derive(Default)]
    struct FakeStore(std::sync::Mutex<Vec<Value>>);

    #[async_trait]
    impl Handler for FakeStore {
        type Call = store_verbs::Call;

        fn name(&self) -> &str {
            "fake_store.tools"
        }

        fn man(&self) -> &'static str {
            "A test stand-in memory store."
        }

        fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
            store_verbs::VERBS
        }

        fn record(&self) -> &'static fantastic_kernel::RecordDecl {
            fantastic_kernel::fixture_record!()
        }

        async fn handle(&self, id: &AgentId, call: Self::Call, _k: &Arc<Kernel>) -> Result<Option<Value>, BundleError> {
            let mut rows = self.0.lock().unwrap();
            Ok(Some(match call {
                store_verbs::Call::Append(a) => {
                    rows.extend(a.rows);
                    json!({"ok": true})
                }
                store_verbs::Call::Read(_) => json!({"rows": *rows}),
                store_verbs::Call::Reflect(_) => json!({"id": id.as_str(), "sentence": "a store"}),
            }))
        }
    }

    /// `create` of a `{record}` payload.
    async fn create_rec(h: &Host, me: &AgentId, p: &Value) -> Value {
        cps::run(|d| BackendBundle::create(h, &By::Operator, me, serde_json::from_value(p["record"].clone()).expect("a child record"), None, d)).await
    }

    /// A host on a kernel whose root is `kernel`, the human `user`, a canvas `canvas_root`
    /// and the memory store `memory`. The test drives it as the operator.
    pub(crate) async fn host(name: &str) -> (Host, PathBuf) {
        let dir = std::env::temp_dir().join(format!("fc-create-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut kernel = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
            state_dir: dir.join(".fantastic"),
            work_dir: dir.clone(),
        });
        kernel.bundles.register(
            fantastic_core::HANDLER_MODULE,
            fantastic_core::KernelStateBundle::default(),
        );
        kernel.bundles.register(HANDLER_MODULE, BackendBundle);
        kernel.bundles.register("vllm_backend.tools", FakeAi("vllm_backend.tools"));
        kernel.bundles.register("ai_chat.tools", FakeAi("ai_chat.tools"));
        kernel.bundles.register("ollama_backend.tools", RefusingAi);
        kernel.bundles.register("fake_store.tools", FakeStore::default());
        kernel.bundles.register("file_bridge.tools", fantastic_file::FileBundle::default());
        kernel.bundles.register(fantastic_user::HANDLER_MODULE, fantastic_user::UserBundle);
        kernel.bundles.register(
            fantastic_user_home_store::user_store::HANDLER_MODULE,
            fantastic_user_home_store::user_store::UserStore::new(Ok(dir.join("home")), dir.join("project")),
        );
        let kernel = Arc::new(kernel);
        let root = Agent::new(
            AgentId::from("kernel"),
            Some(fantastic_core::HANDLER_MODULE.to_string()),
            None,
            Map::new(),
            dir.join(".fantastic"),
            false,
        );
        fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
        kernel.set_root(root);
        let h = Host { kernel, cfg: ClientCfg::here(), root: "kernel".to_string() };
        for spec in [
            json!({"parent_id": "kernel", "id": "memory", "handler_module": fantastic_core::HANDLER_MODULE}),
            // the key store each trust area names (#918)
            json!({"parent_id": "kernel", "id": "creds", "handler_module": fantastic_core::HANDLER_MODULE}),
            json!({"parent_id": "kernel", "id": fantastic_host::HUMAN, "handler_module": "user.tools",
                   "credential_store_id": "creds"}),
            // the canvas holds the lines its agents are given, as the blueprint's does:
            // a line over its cap is trimmed at the write (#918)
            json!({"parent_id": "kernel", "id": "canvas_root", "handler_module": HANDLER_MODULE,
                   "credential_store_id": "creds", "memory_store_id": "memory", "person_id": fantastic_host::HUMAN,
                   "can": {"memory": {"call": STORE_VERBS}, fantastic_host::HUMAN: {"call": ["inquiry", "inquiries"]}}}),
        ] {
            let mut payload = spec.as_object().unwrap().clone();
            payload.insert("type".into(), json!("create_agent"));
            let out = cps::op(&h, "kernel", Value::Object(payload)).await;
            assert!(out.result.get("error").is_none(), "{:?}", out.result);
        }
        (h, dir)
    }

    pub(crate) fn record_of(h: &Host, id: &str) -> Map<String, Value> {
        h.kernel.resolve_target(id).map(|a| a.record().meta.clone()).unwrap_or_default()
    }

    pub(crate) const PV: [&str; 3] = ["complete", "watch", "capabilities"];

    pub(crate) fn rec_ai(extra: Value) -> Value {
        let mut r = json!({"handler_module": "vllm_backend.tools", "id": "helper", "memory_store_id": "memory",
            "endpoint": "http://box.example:8000/v1", "model": "m1", "kv_overflow": "evict", "context_strategy": "none"});
        r.as_object_mut().unwrap().extend(extra.as_object().cloned().unwrap_or_default());
        r
    }

    #[tokio::test]
    async fn an_ai_made_on_a_canvas_is_a_provider_and_a_chat_naming_it() {
        let (h, dir) = host("ai").await;
        let me = AgentId::from("canvas_root");
        let out = create_rec(&h, &me, &json!({"record": rec_ai(json!({}))})).await;
        assert_eq!(out, json!({"id": "helper"}), "{out}");
        // one create (#918 rule C): the chat is the canvas's child, its provider the chat's
        for (id, parent) in [("helper", "canvas_root"), ("helper_provider", "helper")] {
            let rec = h.kernel.resolve_target(id).unwrap().record();
            assert_eq!(rec.parent_id.as_deref(), Some(parent), "{id} sits under {parent}");
        }
        let handler = |id: &str| h.kernel.resolve_target(id).unwrap().record().handler_module;
        assert_eq!(handler("helper").as_deref(), Some("ai_chat.tools"));
        assert_eq!(handler("helper_provider").as_deref(), Some("vllm_backend.tools"));
        let (chat, prov) = (record_of(&h, "helper"), record_of(&h, "helper_provider"));
        // the chat names its provider and holds the conversation; the endpoint is the provider's
        assert_eq!(chat["provider_id"], json!("helper_provider"));
        assert_eq!(chat["memory_store_id"], json!("memory"));
        assert_eq!(chat["model"], json!("m1"));
        assert_eq!(chat["context_strategy"], json!("none"));
        for f in ["endpoint", "credentials", "kv_overflow", "handler_module"] {
            assert!(chat.get(f).is_none(), "the chat holds no `{f}`");
        }
        assert_eq!(prov["endpoint"], json!("http://box.example:8000/v1"));
        assert_eq!(prov["kv_overflow"], json!("evict"));
        assert_eq!(prov["memory_store_id"], json!("memory"));
        assert!(prov.get("provider_id").is_none() && prov.get("context_strategy").is_none(), "the provider holds none of the chat's");
        // the lines, exactly, each in its holder's own record: the chat calls its store and
        // the provider's complete/watch, the provider its store; the store keeps no list
        assert_eq!(chat["can"], json!({"user": {"call": USER_VERBS}, "memory": {"call": STORE_VERBS}, "helper_provider": {"call": PV}}));
        assert_eq!(prov["can"], json!({"memory": {"call": STORE_VERBS}}));
        assert!(record_of(&h, "memory").get("can").is_none(), "the store holds no line");
        // asked again as either handler, it is the same child
        let again = create_rec(&h, &me, &json!({"record": rec_ai(json!({}))})).await;
        assert_eq!(again, json!({"id": "helper", "existed": true}), "{again}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The `can` the blueprint writes on agent `id` (the `@root` line left out).
    fn blueprint_can(id: &str) -> Map<String, Value> {
        fn find(list: &[Value], id: &str) -> Option<Value> {
            for e in list {
                if e["id"] == id {
                    return Some(e.clone());
                }
                if let Some(found) = e["agents"].as_array().and_then(|k| find(k, id)) {
                    return Some(found);
                }
            }
            None
        }
        let doc: Value = serde_yaml::from_str(crate::boot::seed::BLUEPRINT).expect("the blueprint parses");
        let mut can = find(doc["agents"].as_array().expect("agents"), id).expect("the agent is in the blueprint")["can"].as_object().expect("a can").clone();
        can.remove(crate::boot::seed::ROOT_PLACEHOLDER);
        can
    }

    /// The host of [`host`] with the blueprint's own lines on `canvas_root` and on the page's
    /// leg `canvas_ws` (a plain agent here that asks), a cell `tree_cell` with a child
    /// `tree_kid` and a cell `plain_cell` under `canvas_root`, and `programs` beside it. Each
    /// is a store (any bundle will do for a line's target).
    async fn blueprint_world(name: &str) -> (Host, PathBuf) {
        let (h, dir) = host(name).await;
        for (id, parent, handler) in [
            ("page_credentials", "kernel", fantastic_core::HANDLER_MODULE),
            ("canvas_ws", "kernel", fantastic_core::HANDLER_MODULE),
            ("tree_cell", "canvas_root", "fake_store.tools"),
            ("tree_kid", "tree_cell", "fake_store.tools"),
            ("plain_cell", "canvas_root", "fake_store.tools"),
            ("programs", "kernel", "fake_store.tools"),
        ] {
            let mut spec = json!({"type": "create_agent", "parent_id": parent, "id": id, "handler_module": handler});
            if id == "canvas_ws" {
                spec["credential_store_id"] = json!("page_credentials");
            }
            let r = cps::op(&h, "kernel", spec).await;
            assert!(r.result.get("error").is_none(), "{:?}", r.result);
        }
        for holder in ["canvas_root", "canvas_ws"] {
            for (target, line) in blueprint_can(holder) {
                fantastic_kernel::test_support::grant(&h.kernel, holder, &target, line);
            }
        }
        (h, dir)
    }

    /// `payload` as the page's leg: its `web_call` to the main canvas.
    async fn as_page(h: &Host, payload: Value) -> Value {
        let item = fantastic_kernel::Item::new(AgentId::from("canvas_root"), json!({"type": "web_call", "payload": payload}));
        fantastic_kernel::test_support::as_agent("canvas_ws", fantastic_kernel::test_support::settled(&h.kernel, vec![item])).await.remove(0).result
    }

    /// The page's leg makes an AI on the main canvas under the blueprint's own lines (#917):
    /// the provider and the chat are made, the chat's line on the provider just made reaches
    /// that one id by the named create line, and both hold the lines `make_ai` writes.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_page_makes_a_chat_under_the_blueprints_named_canvas_line() {
        let (h, dir) = blueprint_world("blueprint-chat").await;
        let r = as_page(&h, json!({"type": "create", "record": rec_ai(json!({"id": "pg"}))})).await;
        assert_eq!(r, json!({"id": "pg"}), "{r}");
        let (chat, prov) = (record_of(&h, "pg"), record_of(&h, "pg_provider"));
        assert_eq!(chat["provider_id"], json!("pg_provider"));
        assert_eq!(chat["can"], json!({"user": {"call": USER_VERBS}, "memory": {"call": STORE_VERBS}, "pg_provider": {"call": PV}}));
        assert_eq!(prov["can"], json!({"memory": {"call": STORE_VERBS}}));
        assert_eq!(h.kernel.resolve_target("pg_provider").unwrap().record().parent_id.as_deref(), Some("pg"), "the provider is the chat's child");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What the page's leg is answered when it makes a chat that also carries a `reflect`
    /// line on `target` (a peer line on an existing cell).
    async fn chat_with_peer_line(h: &Host, id: &str, target: &str) -> Value {
        as_page(h, json!({"type": "create", "record": rec_ai(json!({"id": id, "can": {target: {"call": ["reflect"]}}}))})).await
    }

    /// The main canvas's named create line holds no line on the cells it already has: a chat
    /// carrying a peer line on one (a plain cell, a cell with a child, the child) is refused
    /// by the canvas's own lines ("a writer hands out only what its own can holds") and
    /// nothing of it is made; a line the page's leg and the canvas both hold (`programs`) is handed out,
    /// and a bundle the line does not name is refused.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_peer_line_on_existing_cells_is_the_canvas_lines_to_hand_out() {
        let (h, dir) = blueprint_world("blueprint-peer").await;
        for target in ["plain_cell", "tree_cell", "tree_kid"] {
            let id = format!("p_{target}");
            let r = chat_with_peer_line(&h, &id, target).await;
            let e = r["error"].as_str().unwrap_or_default();
            assert!(e.contains("'canvas_root' holds no call 'reflect'"), "{target}: {r}");
            assert!(!h.kernel.exists(&id) && !h.kernel.exists(&format!("{id}_provider")), "{target}: nothing of the pair is made");
        }
        let r = as_page(&h, json!({"type": "create", "record": rec_ai(json!({"id": "p_programs", "can": {"programs": {"call": ["run"]}}}))})).await;
        assert_eq!(r, json!({"id": "p_programs"}), "{r}");
        assert_eq!(record_of(&h, "p_programs")["can"]["programs"], json!({"call": ["run"]}));
        let r = as_page(&h, json!({"type": "create", "record": {"handler_module": "fake_store.tools", "id": "unnamed"}})).await;
        assert!(r.get("error").is_some() && !h.kernel.exists("unnamed"), "{r}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// RULE C (#918): a chat the page makes on the main canvas may carry lines only on
    /// agents made in the same create call, or ones the canvas holds itself. An EXISTING
    /// `ai_chat` cell (`pg`) or provider (`pg_provider`) under `canvas_root` is neither: a
    /// new chat naming either in a line is refused and nothing of the pair is made.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn rule_c_a_new_chat_naming_an_existing_chat_or_provider_is_refused() {
        let (h, dir) = blueprint_world("blueprint-rule-c").await;
        let r = as_page(&h, json!({"type": "create", "record": rec_ai(json!({"id": "pg"}))})).await;
        assert_eq!(r, json!({"id": "pg"}), "{r}");
        for target in ["pg", "pg_provider"] {
            let id = format!("c_{target}");
            let r = as_page(&h, json!({"type": "create", "record": rec_ai(json!({"id": id, "can": {target: {"call": ["complete"]}}}))})).await;
            assert!(r.get("error").is_some(), "{target}: {r}");
            assert!(!h.kernel.exists(&id) && !h.kernel.exists(&format!("{id}_provider")), "{target}: nothing of the pair is made");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// gm rule 7, Q39: the canvas `create` and `delete` act for the asker, so the kernel checks
    /// them as the asker. A call line on the canvas node gives no create; the asker's own create
    /// line is what lets it delete an agent it selects; rule 5 holds through the verb.
    #[tokio::test]
    async fn a_canvas_create_or_delete_is_checked_as_the_asker() {
        let (h, dir) = host("asker").await;
        for (id, parent) in [("asker", "kernel"), ("self_asker", "canvas_root"), ("seeded", "canvas_root")] {
            let r = cps::op(&h, "kernel", json!({"type": "create_agent", "parent_id": parent, "id": id, "handler_module": "fake_store.tools"}))
                .await;
            assert!(r.result.get("error").is_none(), "{:?}", r.result);
        }
        let ask = |who: &'static str, p: Value| {
            let h = &h;
            async move {
                let item = fantastic_kernel::Item::new(AgentId::from("canvas_root"), p);
                fantastic_kernel::test_support::as_agent(who, fantastic_kernel::test_support::settled(&h.kernel, vec![item])).await.remove(0).result
            }
        };
        // a call line on the canvas node, no create line: the create is refused, nothing is made
        fantastic_kernel::test_support::grant(&h.kernel, "asker", "canvas_root", json!({"call": ["create", "delete"]}));
        let r = ask("asker", json!({"type": "create", "record": {"handler_module": "fake_store.tools", "id": "made"}})).await;
        assert!(r.get("error").is_some(), "{r}");
        assert!(!h.kernel.exists("made"), "the asker holds no create line");
        let r = ask("asker", json!({"type": "delete", "id": "seeded"})).await;
        assert!(r.get("error").is_some(), "{r}");
        assert!(h.kernel.exists("seeded"), "the asker holds no delete on `seeded`");
        // a create line on the canvas that selects `seeded` and the asker itself
        fantastic_kernel::test_support::grant(&h.kernel, "self_asker", "$parent", json!({"call": ["delete"]}));
        fantastic_kernel::test_support::grant(&h.kernel, "self_asker", "canvas_root", json!({"create": {"who": ["*"], "what": "*"}}));
        // rule 5: never its own record, even through the canvas verb
        let r = ask("self_asker", json!({"type": "delete", "id": "self_asker"})).await;
        assert!(r.get("error").is_some(), "{r}");
        assert!(h.kernel.exists("self_asker"), "nothing deletes its own record");
        // its own line covers an agent it selects
        let r = ask("self_asker", json!({"type": "delete", "id": "seeded"})).await;
        assert!(r.get("error").is_none(), "{r}");
        assert!(!h.kernel.exists("seeded"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// gm rule 7 (F1): a canvas `create` asked for by an agent is what BOTH allow. The asker's
    /// lines must allow the child as asked (its bundle, id, fields and the lines it supplies);
    /// the canvas node then creates it as itself, so its own create line selects the bundle,
    /// forces its values (the garage's forced `can`) and must hold every line handed out.
    #[tokio::test]
    async fn a_canvas_create_is_what_the_canvas_and_the_asker_both_allow() {
        let (h, dir) = host("both").await;
        for (id, parent, hm) in [
            ("garage", "canvas_root", HANDLER_MODULE),
            ("sub", "canvas_root", HANDLER_MODULE),
            ("leg", "kernel", "fake_store.tools"),
            ("narrow", "kernel", "fake_store.tools"),
            ("keyed", "kernel", "fake_store.tools"),
            ("keys", "kernel", "fake_store.tools"),
        ] {
            let r = cps::op(&h, "kernel", json!({"type": "create_agent", "parent_id": parent, "id": id, "handler_module": hm})).await;
            assert!(r.result.get("error").is_none(), "{:?}", r.result);
        }
        let g = |holder: &str, target: &str, level: Value| fantastic_kernel::test_support::grant(&h.kernel, holder, target, level);
        let star = json!({"who": ["*"], "what": "*"});
        // the legs: a create line on the user space (it calls the canvases below it)
        g("leg", "canvas_root", json!({"create": star}));
        g("keyed", "canvas_root", json!({"create": star}));
        g("keyed", "keys", json!({"call": ["ping"]}));
        g("narrow", "canvas_root", json!({"create": {"who": ["n_*"], "what": {"fake_store.tools": {}}}}));
        // its create line selects no canvas: calling the garage is its own line
        g("narrow", "garage", json!({"call": ["create"]}));
        // the canvases: the garage forces a `can`, `sub` frees `can`; canvas_root caps their key line
        g("garage", "garage", json!({"create": {"who": ["*"], "what": {"fake_store.tools": {"note": "*", "can": {"keys": {"call": ["ping"]}}}}}}));
        g("garage", "keys", json!({"call": ["ping"]}));
        g("sub", "sub", json!({"create": {"who": ["*"], "what": {"fake_store.tools": {"can": "*"}}}}));
        g("sub", "keys", json!({"call": ["ping"]}));
        g("canvas_root", "keys", json!({"call": ["ping"]}));
        let ask = |who: &'static str, node: &'static str, record: Value| {
            let h = &h;
            async move {
                let item = fantastic_kernel::Item::new(AgentId::from(node), json!({"type": "create", "record": record}));
                fantastic_kernel::test_support::as_agent(who, fantastic_kernel::test_support::settled(&h.kernel, vec![item])).await.remove(0).result
            }
        };
        // both allow it: made by the garage, its forced `can` over the child, the asked field kept
        let r = ask("leg", "garage", json!({"handler_module": "fake_store.tools", "id": "s1", "note": "n"})).await;
        assert!(r.get("error").is_none(), "{r}");
        let rec = h.kernel.resolve_target("s1").expect("made").record();
        assert_eq!(rec.parent_id.as_deref(), Some("garage"));
        assert_eq!(rec.meta["can"], json!({"keys": {"call": ["ping"]}}), "the garage line's forced can");
        assert_eq!(rec.meta["note"], json!("n"));
        // the asker allows it and the garage's line does not select the bundle: the garage
        // creates under itself by position, so it is made
        let r = ask("leg", "garage", json!({"handler_module": "user.tools", "id": "u1"})).await;
        assert!(r.get("error").is_none(), "{r}");
        assert!(h.kernel.exists("u1"));
        // the garage allows it, the asker's `who` does not: refused; inside its `who`, made
        let r = ask("narrow", "garage", json!({"handler_module": "fake_store.tools", "id": "s2"})).await;
        assert!(r.get("error").is_some(), "{r}");
        assert!(!h.kernel.exists("s2"));
        let r = ask("narrow", "garage", json!({"handler_module": "fake_store.tools", "id": "n_1"})).await;
        assert!(r.get("error").is_none(), "{r}");
        assert_eq!(h.kernel.resolve_target("n_1").expect("made").record().meta["can"], json!({"keys": {"call": ["ping"]}}));
        // a field the garage frees and the asker's line does not name: refused
        let r = ask("narrow", "garage", json!({"handler_module": "fake_store.tools", "id": "n_2", "note": "x"})).await;
        assert!(r.get("error").is_some(), "{r}");
        assert!(!h.kernel.exists("n_2"));
        // a line the asker supplies: the canvas holds it, the asker does not — refused
        let r = ask("leg", "sub", json!({"handler_module": "fake_store.tools", "id": "c1", "can": {"keys": {"call": ["ping"]}}})).await;
        assert!(r.get("error").is_some(), "{r}");
        assert!(!h.kernel.exists("c1"));
        // an asker that holds it too: made, by the canvas node, with the line
        let r = ask("keyed", "sub", json!({"handler_module": "fake_store.tools", "id": "c2", "can": {"keys": {"call": ["ping"]}}})).await;
        assert!(r.get("error").is_none(), "{r}");
        assert_eq!(h.kernel.resolve_target("c2").expect("made").record().meta["can"], json!({"keys": {"call": ["ping"]}}));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #616: nothing adds the key's `get` for the asker. A spec naming a key, made through the
    /// generic `create_agent` path with no line, is made with no `credentials` line; and a pair
    /// whose provider names no key gets none either.
    #[tokio::test]
    async fn a_spec_naming_a_key_gets_no_credentials_line_unless_its_creator_writes_it() {
        let (h, dir) = host("nokeyline").await;
        let r = cps::op(
            &h,
            "kernel",
            json!({"type": "create_agent", "parent_id": "kernel", "id": "keyed_agent", "handler_module": "fake_store.tools",
                   "credentials": {"store": "credentials", "ref": "vllm/h"}}),
        )
        .await;
        assert!(r.result.get("error").is_none(), "{:?}", r.result);
        let rec = record_of(&h, "keyed_agent");
        assert!(rec.get("can").and_then(|c| c.get("credentials")).is_none(), "{rec:?}");
        let spec = json!({"handler_module": "vllm_backend.tools", "endpoint": "http://h/v1", "model": "m1"});
        let (prov, _chat, _asked) = BackendBundle::pair_specs(&AgentId::from("canvas_root"), "helper", &chat_fields(false), spec.as_object().unwrap().clone(), Map::new());
        assert_eq!(prov.expect("a provider")["can"], json!({"memory": {"call": STORE_VERBS}}), "no key named, no line on the key store");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// F5: code inside a handler says whose send it makes. `Host::agent_then` is the running
    /// agent's own, checked against its lines (never the operator's); in the shell's operator
    /// scope it is the operator's; with no scope at all it is refused (lost identity is never
    /// the operator). `Host::asker_then` is the asker's: the operator when the operator asked.
    #[tokio::test]
    async fn an_agent_send_inside_a_dispatch_is_that_agents_and_the_shells_is_the_operators() {
        let (h, dir) = host("whose").await;
        for id in ["inside", "box", "box2"] {
            let r = cps::op(&h, "kernel", json!({"type": "create_agent", "parent_id": "kernel", "id": id, "handler_module": "fake_store.tools"})).await;
            assert!(r.result.get("error").is_none(), "{:?}", r.result);
        }
        let read = json!({"type": "read"});
        // the shell's operator scope: the operator's
        assert!(fantastic_kernel::send::as_operator(cps::agent_op(&h, "box", read.clone())).await.result.get("error").is_none());
        // no scope at all (a bare spawn): nobody's, refused
        assert!(cps::agent_op(&h, "box", read.clone()).await.result.get("error").is_some());
        // inside `inside`'s dispatch: its own send, and it holds no line on `box`
        let r = fantastic_kernel::test_support::as_agent("inside", cps::agent_op(&h, "box", read.clone())).await.result;
        assert_eq!(r, fantastic_kernel::unknown_agent("box"), "{r}");
        fantastic_kernel::test_support::grant(&h.kernel, "inside", "box", json!({"call": ["read"]}));
        let r = fantastic_kernel::test_support::as_agent("inside", cps::agent_op(&h, "box", read.clone())).await.result;
        assert!(r.get("error").is_none(), "{r}");
        // the asker's send, asked by the operator: the operator's, where the agent holds nothing
        let r = fantastic_kernel::test_support::as_agent("inside", cps::agent_op(&h, "box2", read.clone())).await.result;
        assert_eq!(r, fantastic_kernel::unknown_agent("box2"), "{r}");
        let r = fantastic_kernel::test_support::as_agent("inside", async { cps::asker_op(&h, &fantastic_kernel::Asker::current(), "box2", read.clone()).await }).await.result;
        assert!(r.get("error").is_none(), "{r}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_chat_refused_makes_no_provider() {
        let (h, dir) = host("refused").await;
        let me = AgentId::from("canvas_root");
        let first = cps::run(|d| BackendBundle::make_ai(&h, &By::Operator, &me, &me, "taken", rec_ai(json!({})).as_object().unwrap().clone(), Map::new(), d)).await;
        assert!(first.is_ok(), "{first:?}");
        // the chat id is taken now: the second make is refused whole, and `taken_provider`
        // (the first chat's child) is not replaced
        let before = record_of(&h, "taken_provider");
        let second = cps::run(|d| BackendBundle::make_ai(&h, &By::Operator, &me, &me, "taken", rec_ai(json!({"endpoint": "http://other/v1"})).as_object().unwrap().clone(), Map::new(), d)).await;
        assert!(second.is_err(), "the chat `taken` exists");
        assert_eq!(record_of(&h, "taken_provider"), before, "the provider is the first one");
        assert!(h.kernel.exists("taken"), "the first chat is untouched");
        // a provider id that is taken refuses the chat with it
        let r = cps::op(&h, "kernel", json!({"type": "create_agent", "parent_id": "kernel", "id": "free_provider", "handler_module": "vllm_backend.tools"})).await;
        assert!(r.result.get("error").is_none(), "{:?}", r.result);
        let third = cps::run(|d| BackendBundle::make_ai(&h, &By::Operator, &me, &me, "free", rec_ai(json!({})).as_object().unwrap().clone(), Map::new(), d)).await;
        assert!(third.is_err() && !h.kernel.exists("free"), "no chat without its provider: {third:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn delete_takes_the_chat_and_its_provider() {
        let (h, dir) = host("delete").await;
        let me = AgentId::from("canvas_root");
        let made = create_rec(&h, &me, &json!({"record": rec_ai(json!({}))})).await;
        assert_eq!(made, json!({"id": "helper"}), "{made}");
        let out = cps::run(|d| BackendBundle::delete(&h, &By::Operator, &me, "helper", d)).await;
        assert!(out.get("error").is_none(), "{out}");
        assert!(!h.kernel.exists("helper"), "the chat is gone");
        assert!(!h.kernel.exists("helper_provider"), "its provider, the chat's child, goes with it");
        // a new pair is made the same way
        let again = cps::run(|d| BackendBundle::make_ai(&h, &By::Operator, &me, &me, "again", rec_ai(json!({})).as_object().unwrap().clone(), Map::new(), d)).await;
        assert!(again.is_ok(), "{again:?}");
        assert!(h.kernel.exists("again_provider"));
        // the provider itself is deleted like any agent, the chat stays
        let out = cps::run(|d| BackendBundle::delete(&h, &By::Operator, &me, "again_provider", d)).await;
        assert!(out.get("error").is_none(), "{out}");
        assert!(!h.kernel.exists("again_provider") && h.kernel.exists("again"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_chat_asked_for_names_its_provider_and_holds_its_line_on_it() {
        let (h, dir) = host("chat-only").await;
        let me = AgentId::from("canvas_root");
        // in the canvas's tree: a line on it is live by position (#918)
        let prov = cps::op(&h, "kernel", json!({"type": "create_agent", "parent_id": "canvas_root", "id": "prov", "handler_module": "vllm_backend.tools"}))
            .await;
        assert!(prov.result.get("error").is_none(), "{:?}", prov.result);
        let out = create_rec(
            &h,
            &me,
            &json!({"record": {"handler_module": "ai_chat.tools", "id": "mine", "provider_id": "prov", "memory_store_id": "memory"}}),
        )
        .await;
        assert_eq!(out, json!({"id": "mine"}), "{out}");
        assert!(!h.kernel.exists("mine_provider"), "no second provider");
        assert_eq!(record_of(&h, "mine")["can"]["prov"], json!({"call": PV}));
        assert!(record_of(&h, "prov").get("can").is_none(), "the provider keeps no list of callers");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_chat_naming_no_provider_is_refused_and_a_taken_id_is_refused() {
        let (h, dir) = host("admit").await;
        let me = AgentId::from("canvas_root");
        // a chat naming an agent that is no provider is refused by name, and that agent is untouched
        let r = create_rec(&h, &me, &json!({"record": {"handler_module": "ai_chat.tools", "id": "mine", "provider_id": "memory", "memory_store_id": "memory"}})).await;
        assert!(r["error"].as_str().is_some_and(|e| e.contains("`memory` is not a provider")), "{r}");
        assert!(!h.kernel.exists("mine"));
        // a chat whose id is taken is refused
        let prov = cps::op(&h, "kernel", json!({"type": "create_agent", "parent_id": "kernel", "id": "prov", "handler_module": "vllm_backend.tools"}))
            .await;
        assert!(prov.result.get("error").is_none(), "{:?}", prov.result);
        let ok = create_rec(&h, &me, &json!({"record": {"handler_module": "ai_chat.tools", "id": "other", "provider_id": "prov", "memory_store_id": "memory"}})).await;
        assert_eq!(ok, json!({"id": "other"}), "{ok}");
        let again = cps::run(|d| BackendBundle::make_ai(&h, &By::Operator, &me, &me, "other", json!({"handler_module": "ai_chat.tools", "provider_id": "prov", "memory_store_id": "memory"}).as_object().unwrap().clone(), Map::new(), d)).await;
        assert!(again.is_err(), "the chat `other` exists");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn keep_records_the_pair_as_one_provider_shaped_record() {
        let (h, dir) = host("keep").await;
        let me = AgentId::from("canvas_root");
        let made = cps::run(|d| BackendBundle::make_ai(&h, &By::Operator, &me, &me, "helper", rec_ai(json!({})).as_object().unwrap().clone(), Map::new(), d)).await;
        assert!(made.is_ok(), "{made:?}");
        // the kept dialog is a row on the project's store: that store keeps rows
        cps::op(&h, "kernel", json!({"type": "delete_agent", "id": "memory"})).await;
        let store = cps::op(&h, "kernel", json!({"type": "create_agent", "parent_id": "kernel", "id": "memory", "handler_module": "fake_store.tools"}))
            .await;
        assert!(store.result.get("error").is_none(), "{:?}", store.result);
        fantastic_kernel::test_support::grant(&h.kernel, fantastic_host::HUMAN, "memory", json!({"call": ["*"]}));
        // the shell's own calls: the operator's
        let out = fantastic_kernel::send::as_operator(cps::run(|d| BackendBundle::keep(&h, &By::Operator, &me, verbs::Keep { id: "helper".into(), name: Some("kept".into()) }, d))).await;
        assert_eq!(out["kept"], json!("helper"), "{out}");
        let rows = fantastic_kernel::send::as_operator(cps::run(|d| BackendBundle::dialogs_map(&h, &By::Operator, &me, d))).await.unwrap();
        let rec = &rows["helper"]["record"];
        assert_eq!(rec["handler_module"], json!("vllm_backend.tools"), "the provider's handler, not the chat's");
        assert_eq!(rec["endpoint"], json!("http://box.example:8000/v1"), "the provider's fields");
        assert_eq!(rec["context_strategy"], json!("none"), "under the chat's");
        assert!(rec.get("provider_id").is_none(), "the saved set-up names no provider: it is made again at reopen");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn keep_writes_the_saved_set_up_on_the_dialog_row_and_not_on_the_chat_record() {
        let (h, dir) = host("keep-saved").await;
        let me = AgentId::from("canvas_root");
        let made = cps::run(|d| BackendBundle::make_ai(&h, &By::Operator, &me, &me, "helper", rec_ai(json!({})).as_object().unwrap().clone(), Map::new(), d)).await;
        assert!(made.is_ok(), "{made:?}");
        assert!(meta_has_no_saved(&h, "helper"), "a made chat carries no `saved` field");
        cps::op(&h, "kernel", json!({"type": "delete_agent", "id": "memory"})).await;
        let store = cps::op(&h, "kernel", json!({"type": "create_agent", "parent_id": "kernel", "id": "memory", "handler_module": "fake_store.tools"}))
            .await;
        assert!(store.result.get("error").is_none(), "{:?}", store.result);
        fantastic_kernel::test_support::grant(&h.kernel, fantastic_host::HUMAN, "memory", json!({"call": ["*"]}));
        // what `spawn` hands over: the set-up's name, kept on the row (ai_settings reads it from here)
        // the shell's own calls: the operator's
        let out = fantastic_kernel::send::as_operator(cps::run(|d| BackendBundle::keep_with(&h, &By::Operator, &me, "helper".into(), None, Some("mine".into()), d))).await;
        assert_eq!(out["kept"], json!("helper"), "{out}");
        let rows = fantastic_kernel::send::as_operator(cps::run(|d| BackendBundle::dialogs_map(&h, &By::Operator, &me, d))).await.unwrap();
        assert_eq!(rows["helper"]["saved"], json!("mine"), "{rows:?}");
        assert!(rows["helper"]["record"].get("saved").is_none(), "{rows:?}");
        assert!(meta_has_no_saved(&h, "helper"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn meta_has_no_saved(h: &Host, id: &str) -> bool {
        BackendBundle::meta_of(h, id).is_some_and(|m| !m.contains_key("saved"))
    }

    #[tokio::test]
    async fn the_canvas_node_checks_every_call_against_its_declared_verbs() {
        let (h, dir) = host("declared").await;
        let ask = |p: Value| {
            let h = &h;
            async move { cps::op(h, "canvas_root", p).await.result }
        };
        let why = |r: &Value| (r["reason"].as_str().map(str::to_string), r["arg"].as_str().map(str::to_string));
        let r = ask(json!({"type": "zzz_nope"})).await;
        assert_eq!(r["reason"], "unhandled", "{r}");
        for v in verbs::VERBS.iter().map(|v| v.name).chain(["reflect"]) {
            assert!(r["error"].as_str().unwrap().contains(v), "{v} in {r}");
        }
        for v in verbs::VERBS {
            let r = ask(json!({"type": v.name, "zzz_unknown": 1})).await;
            assert_eq!(why(&r), (Some("bad_arg".into()), Some("zzz_unknown".into())), "{}: {r}", v.name);
            let required: Vec<String> = fantastic_kernel::verbs::args(v.schema()).into_iter().filter(|a| a.required).map(|a| a.name).collect();
            if !required.is_empty() {
                let r = ask(json!({"type": v.name})).await;
                assert_eq!(r["reason"], "missing_arg", "{}: {r}", v.name);
                assert!(required.iter().any(|n| r["arg"] == json!(n)), "{}: {r}", v.name);
            }
        }
        // wrongly typed, never coerced
        for (p, arg) in [
            (json!({"type": "create", "record": "x"}), "record"),
            (json!({"type": "delete", "id": 3}), "id"),
            (json!({"type": "spawn", "saved": ""}), "saved"),
            (json!({"type": "spawn", "stamp": []}), "stamp"),
            (json!({"type": "spawn", "peer_grants": "all"}), "peer_grants"),
            (json!({"type": "keep", "id": "a", "name": 3}), "name"),
            (json!({"type": "rename", "id": "a", "name": 3}), "name"),
            (json!({"type": "reopen", "id": "a", "stamp": 1}), "stamp"),
            (json!({"type": "add_mcp", "url": "  "}), "url"),
            (json!({"type": "configure_mcp", "id": "a", "key": 3}), "key"),
            (json!({"type": "configure_mcp", "id": "a", "url": ""}), "url"),
            (json!({"type": "configure_mcp", "id": "a", "url": "  "}), "url"),
            (json!({"type": "web_call", "payload": "state"}), "payload"),
        ] {
            let r = ask(p.clone()).await;
            assert_eq!(why(&r), (Some("bad_arg".into()), Some(arg.into())), "{p}: {r}");
        }
        // an empty required text is a wrong value
        let r = ask(json!({"type": "new_canvas", "name": ""})).await;
        assert_eq!(why(&r), (Some("bad_arg".into()), Some("name".into())), "{r}");
        let r = ask(json!({"type": "create", "record": {}})).await;
        assert_eq!(why(&r), (Some("missing_arg".into()), Some("record.handler_module".into())), "{r}");
        // a structural field makes a different agent: refused by the declared schema
        for f in ["type", "parent_id", "guid", "agents"] {
            let r = ask(json!({"type": "create", "record": {"handler_module": "file_bridge.tools", f: "x"}})).await;
            assert_eq!(why(&r), (Some("bad_arg".into()), Some(format!("record.{f}"))), "{f}: {r}");
        }
        for f in ["type", "id", "parent_id", "guid", "handler_module", "agents"] {
            for (verb, extra) in [("spawn", json!({})), ("reopen", json!({"id": "a"}))] {
                let mut call = extra;
                call["type"] = json!(verb);
                call["stamp"] = json!({f: "x"});
                let r = ask(call).await;
                assert_eq!(why(&r), (Some("bad_arg".into()), Some(format!("stamp.{f}"))), "{verb} {f}: {r}");
            }
        }
        // the record declares `main` and no other field
        let bundle = &BackendBundle as &dyn fantastic_kernel::Bundle;
        let fields = |v: Value| v.as_object().unwrap().clone();
        assert!(bundle.check_record("update_agent", &fields(json!({"main": true}))).is_ok());
        assert!(bundle.check_record("update_agent", &fields(json!({"main": "yes"}))).is_err());
        assert!(bundle.check_record("update_agent", &fields(json!({"stray": 1}))).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn an_ai_naming_a_store_of_its_own_holds_its_line_on_that_store() {
        let (h, dir) = host("own").await;
        cps::op(&h, "kernel", json!({"type": "create_agent", "parent_id": "canvas_root", "id": "own_store", "handler_module": fantastic_core::HANDLER_MODULE}))
            .await;
        let out = create_rec(
            &h,
            &AgentId::from("canvas_root"),
            &json!({"record": {"handler_module": "vllm_backend.tools", "id": "helper2", "memory_store_id": "own_store"}}),
        )
        .await;
        assert_eq!(out, json!({"id": "helper2"}), "{out}");
        assert_eq!(record_of(&h, "helper2")["memory_store_id"], json!("own_store"));
        assert_eq!(record_of(&h, "helper2")["can"]["own_store"], json!({"call": STORE_VERBS}));
        assert!(record_of(&h, "helper2")["can"].get("memory").is_none(), "no line on the project's store");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_plain_agent_made_on_a_canvas_names_no_store() {
        let (h, dir) = host("plain").await;
        let out = create_rec(
            &h,
            &AgentId::from("canvas_root"),
            &json!({"record": {"handler_module": "file_bridge.tools", "id": "plain_exec"}}),
        )
        .await;
        assert_eq!(out.get("id"), Some(&json!("plain_exec")), "{out}");
        let meta = record_of(&h, "plain_exec");
        assert!(meta.get("memory_store_id").is_none());
        assert!(meta.get("can").and_then(|c| c.get("memory")).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_pair_specs_split_the_fields_and_merge_the_callers_lines_over_the_defaults() {
        let me = AgentId::from("canvas_root");
        let spec = json!({
            "handler_module": "vllm_backend.tools",
            "endpoint": "http://h/v1",
            "credentials": {"store": "credentials", "ref": "vllm/h"},
            "model": "m1",
            "caching": "auto",
            "temperature": 0.5,
            "max_tokens": 4096,
            "can": {"tool_a": {"call": ["run"]}, "memory": {"call": ["read"]}},
        });
        let (prov, chat, asked) = BackendBundle::pair_specs(
            &me,
            "helper",
            &chat_fields(true),
            spec.as_object().unwrap().clone(),
            Map::from_iter([("peer_b".to_string(), json!({"call": ["send"]}))]),
        );
        let prov = prov.expect("a provider");
        assert_eq!((prov["type"].clone(), prov["parent_id"].clone(), prov["id"].clone()), (json!("create_agent"), json!("canvas_root"), json!("helper_provider")));
        assert_eq!(prov["handler_module"], json!("vllm_backend.tools"));
        assert_eq!(prov["endpoint"], json!("http://h/v1"));
        assert_eq!(prov["model"], json!("m1"));
        assert!(prov.get("caching").is_none() && prov.get("provider_id").is_none());
        // the request knobs are the chat's (#632)
        assert!(prov.get("temperature").is_none() && prov.get("max_tokens").is_none(), "{prov:?}");
        assert_eq!((chat["temperature"].clone(), chat["max_tokens"].clone()), (json!(0.5), json!(4096)));
        // the key's `get` is the provider's line; the caller's tool lines are the chat's
        assert_eq!(prov["can"], json!({"memory": {"call": STORE_VERBS}, "credentials": {"call": ["get"]}}));
        assert_eq!(chat["handler_module"], json!("ai_chat.tools"));
        assert_eq!(chat["id"], json!("helper"));
        assert_eq!(chat["provider_id"], json!("helper_provider"));
        assert_eq!(chat["memory_store_id"], json!("memory"));
        assert_eq!(chat["caching"], json!("auto"));
        assert!(chat.get("endpoint").is_none() && chat.get("credentials").is_none());
        // the caller's own `memory` line wins a clash; the store is named either way
        assert_eq!(chat["can"]["memory"], json!({"call": ["read"]}));
        assert_eq!(chat["can"]["tool_a"], json!({"call": ["run"]}));
        assert_eq!(chat["can"]["peer_b"], json!({"call": ["send"]}));
        assert_eq!(chat["can"]["helper_provider"], json!({"call": ["complete", "watch", "capabilities"]}));
        assert!(chat["can"].get("credentials").is_none());
        assert!(chat.get("callable_by").is_none(), "no target keeps a list of callers");
        // the lines a new chat cell gets: the person's questions, the system block's `read` and `watch`
        assert_eq!(chat["can"]["user"], json!({"call": ["inquiry", "inquiries"]}), "a chat never answers a question");
        assert_eq!(chat["can"]["prompt_file"], json!({"call": ["read", "watch"]}));
        // the lines the ASKER supplied, apart: the caller's (winning a clash) and the peer's
        assert_eq!(
            Value::Object(asked),
            json!({"peer_b": {"call": ["send"]}, "tool_a": {"call": ["run"]}, "memory": {"call": ["read"]}})
        );
        // no system block view here: no line on it; the store line carries `copy` for a fork
        let (_, chat, _) = BackendBundle::pair_specs(&me, "h2", &chat_fields(false), json!({"handler_module": "vllm_backend.tools"}).as_object().unwrap().clone(), Map::new());
        assert!(chat["can"].get("prompt_file").is_none());
        assert_eq!(chat["can"]["memory"], json!({"call": ["append", "read", "copy", "search"]}));
    }

    /// What a canvas's chats are given is what its record names: the store, the person, and
    /// the system block once its view is in the tree; a canvas naming no store makes no chat.
    #[tokio::test]
    async fn a_canvas_names_its_chats_store_person_and_system_block() {
        let (h, dir) = host("chatfields").await;
        let f = ChatFields::of(&h, "canvas_root").unwrap();
        assert_eq!(f, ChatFields { store: "memory".into(), prompt: None, person: Some(fantastic_host::HUMAN.into()) }, "no view in the tree: no block");
        let named = cps::op(&h, "kernel", json!({"type": "update_agent", "id": "canvas_root", "file_bridge_id": "creds", "system_prompt_file": "p.md"})).await;
        assert!(named.result.get("error").is_none(), "{:?}", named.result);
        assert_eq!(ChatFields::of(&h, "canvas_root").unwrap().prompt, Some(("creds".into(), "p.md".into())));
        let err = ChatFields::of(&h, fantastic_host::HUMAN).unwrap_err();
        assert!(err.contains("memory_store_id"), "{err}");
        // what `pair_specs` writes: the person's questions line and the block, on the chat
        let (_, chat, _) = BackendBundle::pair_specs(&AgentId::from("canvas_root"), "c", &ChatFields::of(&h, "canvas_root").unwrap(), json!({"handler_module": "vllm_backend.tools"}).as_object().unwrap().clone(), Map::new());
        assert_eq!(chat["can"][fantastic_host::HUMAN], json!({"call": USER_VERBS}));
        assert_eq!((chat["file_bridge_id"].clone(), chat["system_prompt_file"].clone()), (json!("creds"), json!("p.md")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `presets` answers the presets and the saved set-ups' default, and runs nothing; a
    /// canvas that may not read the saved set-ups still gets the records, the sidebar and
    /// the coding agents' finder.
    #[tokio::test]
    async fn presets_answers_without_the_saved_set_ups_it_may_not_read() {
        let (h, dir) = host("presets_saved").await;
        let home = cps::op(&h, "kernel", json!({"type": "create_agent", "parent_id": "kernel", "id": crate::kern::saved::HOME_ID, "handler_module": fantastic_user_home_store::user_store::HANDLER_MODULE})).await;
        assert!(home.result.get("error").is_none(), "{:?}", home.result);
        let me = AgentId::from("canvas_root");
        let ask = || {
            let item = fantastic_kernel::Item::new(me.clone(), json!({"type": "presets"}));
            fantastic_kernel::test_support::as_agent("canvas_root", fantastic_kernel::test_support::send_settled(&h.kernel, vec![item]))
        };
        fantastic_kernel::test_support::grant(&h.kernel, "canvas_root", crate::kern::saved::HOME_ID, json!({"call": ["load_tree"]}));
        let r = ask().await.remove(0).result;
        assert!(r.get("preferred").is_some(), "{r}");
        assert_eq!(r["programs"], json!("programs"));
        // no line on the saved set-ups: the rest, no `preferred`
        fantastic_kernel::test_support::grant(&h.kernel, "canvas_root", crate::kern::saved::HOME_ID, json!({"call": ["reflect"]}));
        let r = ask().await.remove(0).result;
        assert!(r.get("error").is_none() && r.get("preferred").is_none(), "{r}");
        assert_eq!((r["sidebar"].clone(), r["records"]["file"]["handler_module"].clone()), (json!("sidebar"), json!("file_bridge.tools")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Every request knob (#632) a spec carries lands on the chat and never on its provider.
    #[test]
    fn pair_specs_routes_every_knob_to_the_chat() {
        let me = AgentId::from("canvas_root");
        let mut spec = Map::new();
        spec.insert("handler_module".into(), json!("vllm_backend.tools"));
        for k in fantastic_ai::record::KNOBS {
            spec.insert(k.to_string(), json!(format!("v_{k}")));
        }
        let (prov, chat, _) = BackendBundle::pair_specs(&me, "helper", &chat_fields(false), spec, Map::new());
        let prov = prov.expect("a provider");
        for k in fantastic_ai::record::KNOBS {
            assert_eq!(chat.get(k), Some(&json!(format!("v_{k}"))), "{k} on the chat");
            assert!(prov.get(k).is_none(), "{k} leaked to the provider: {prov:?}");
        }
    }

    /// The pages records come from the canvass presets: a terminal is an exec agent with a
    /// login shell, a file view sits on `files` with its line there, and the sidebar is named.
    #[test]
    fn the_presets_name_the_pages_records_and_ids() {
        let p = stock_presets().expect("presets.yaml parses");
        assert_eq!(p["records"]["terminal"]["handler_module"], json!("exec_bridge.tools"));
        assert_eq!(p["records"]["terminal"]["shell"], json!("login"));
        assert_eq!(p["records"]["file"]["bridge"], json!("files"));
        assert_eq!(p["records"]["file"]["can"]["files"]["call"], json!(["list", "read", "watch_path", "unwatch_path", "watch"]));
        assert_eq!(p["sidebar"], json!("sidebar"));
        assert_eq!(p["programs"], json!("programs"), "the coding agents' finder, by its id");
    }
}
