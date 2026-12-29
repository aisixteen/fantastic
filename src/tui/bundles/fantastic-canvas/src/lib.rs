//! THE CANVAS: `canvas_root`, the main canvas (`main: true`) — THE USER SPACE — and every canvas nested
//! under it. Each of its direct children is a CELL on its page (the tree, owner
//! 2026-10-04; v9 2026-11-23; the thin client, canvas phase).
//!
//! ```text
//!   canvas_root                   canvas.tools
//!   ├── exec_bridge_* · ai_* · py_*   its cells
//!   └── canvas_garage             a nested canvas: a cell here, a page of its own
//! ```
//!
//! THE PAGE IS ITS WEB SIDE: the page calls this canvas's own verbs (its frame
//! controls and reads, [`page`]); the canvas does the kernel calls a frame control asks for, as itself,
//! under its own lines, and keeps what is its own (places, hide/min/max, order,
//! terminal renderer) in the memory store ([`state`]). It follows its children's create,
//! update and delete on its own inbox from its `boot` on ([`follow`]) and tells the
//! page `frame`, `redraw`, `drop` and `canvas` there. What an AI reads of all this is
//! its man text (`docs.md`).
//!
//! `create {record}` makes one direct child; `delete {id}` removes an agent of its
//! subtree.
//!
//! Its verbs are declared in [`verbs`]; `reflect` and `docs` render them.
//!
//! The host knows NOTHING of the page's composition. `stamp` is the CALLER's:
//! record fields it wants on the agent a starter makes, copied without being read.
//!
//! AI AGENTS are records like any other (owner 2026-12-19, #1165): a chat and its
//! provider come from yaml records or plain verbs, each record holding its own lines.
//! `create` makes exactly the record it is given.
//!
//! KEPT DIALOGS. `keep {id, name?}` records the dialog: a `dialog` row in the
//! memory store under the canvas's own key (its name), the newest row per AI
//! winning — `rename` adds one. `dialogs` lists them. `reopen {id}` binds a new
//! cell to the dialog's live AI (ONE dialog in several cells, updating live); its
//! history is in the store under its own id.

use std::sync::Arc;

use async_trait::async_trait;
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::{AgentId, Kernel};
use serde_json::{json, Map, Value};

use fantastic_host::cps::{self, Done};
use fantastic_host::ClientCfg;
use fantastic_host::Host;

pub use by::By;
use by::{create_child, store_of, to_kernel};

/// The descriptions of this crate's verb and record schemas, by key (#760).
pub(crate) static SCHEMA_TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/schema.txt"));

/// What the canvas says in its replies.
static TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/texts.txt"));

/// This bundle's text `key` with its parameters filled.
pub(crate) fn text(key: &str, params: &[(&str, &str)]) -> String {
    TEXTS.render(key, params)
}

/// The `handler_module` this bundle answers to.
pub const HANDLER_MODULE: &str = "canvas.tools";

pub mod by;
pub mod follow;
pub mod link;
pub mod page;
pub mod record;
pub mod state;
#[cfg(test)]
mod tests;
pub mod tree;
pub mod verbs;

/// What the bundle is for, and how an AI places, views and connects what it makes on a
/// canvas; how to call it is rendered from its declared verbs (`docs`, `reflect`).
const MAN: &str = include_str!("docs.md");

/// THE RENDERER of a canvas shown on another one: its name and a link that opens it.
const CANVAS_RENDERER: &str = include_str!("canvas_renderer.js");

/// THE CANVAS'S PRESETS (`presets.yaml`): the records the page makes (a terminal,
/// a file view) and the line a file view holds on its bridge. No id: the canvas's own record
/// names what it consumes ([`consumed`]). Parsed when asked; a broken file is the verb's refusal.
const PRESETS: &str = include_str!("presets.yaml");

/// The record fields naming the look of the page that opens a canvas: its reflect carries them.
pub const LOOK: [&str; 2] = ["skin_id", "background_id"];

/// [`PRESETS`], parsed.
fn stock_presets() -> Result<Map<String, Value>, String> {
    serde_yaml::from_str(PRESETS).map_err(|e| format!("presets.yaml: {e}"))
}

/// The presets as the canvas `rec` gives them (#920): its `sidebar_id` and `programs_id` as
/// `sidebar` and `programs`, and the file view on its `files_id` with its line there. A field
/// the record leaves out is left out; the page draws no sidebar, finds no coding agents, or
/// makes a file view on no bridge.
fn consumed(mut out: Map<String, Value>, rec: &Map<String, Value>) -> Map<String, Value> {
    let line = out.remove("file_line").unwrap_or(Value::Null);
    let named = |k: &str| rec.get(k).and_then(Value::as_str).map(str::to_string);
    for (field, key) in [("sidebar_id", "sidebar"), ("programs_id", "programs")] {
        if let Some(id) = named(field) {
            out.insert(key.into(), json!(id));
        }
    }
    if let (Some(files), Some(file)) = (
        named("files_id"),
        out.get_mut("records")
            .and_then(|r| r.get_mut("file"))
            .and_then(Value::as_object_mut),
    ) {
        file.insert("bridge".into(), json!(files));
        file.insert("can".into(), json!({ files: line }));
    }
    out
}

/// The memory-store row kind a kept dialog is recorded as (under the canvas's own key).
const DIALOG: &str = "dialog";

/// The bundle.
#[derive(Default)]
pub struct CanvasBundle;

pub fn hex8() -> String {
    let mut b = [0u8; 4];
    let _ = getrandom::getrandom(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The `host[:port]` of an endpoint URL, lowercased: what an MCP agent's id is named by.
fn host_of(endpoint: &str) -> String {
    let rest = endpoint.split_once("://").map_or(endpoint, |(_, r)| r);
    rest.split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .rsplit('@')
        .next()
        .unwrap_or("")
        .to_lowercase()
}

impl CanvasBundle {
    fn host(kernel: &Arc<Kernel>) -> Option<Host> {
        let root = kernel.root()?.id.0.clone();
        Some(Host {
            kernel: Arc::clone(kernel),
            cfg: ClientCfg::here(),
            root,
        })
    }

    /// `presets`: the canvas's presets (`presets.yaml`: the records a pick or a drop makes;
    /// with what its own record names it consumes, [`consumed`]). It runs nothing: the '+'
    /// popup asks the finder itself.
    fn presets(host: &Host, me: &AgentId) -> Value {
        let rec = host
            .kernel
            .resolve_target(me.as_str())
            .map(|a| a.record().meta.clone())
            .unwrap_or_default();
        match stock_presets() {
            Ok(out) => Value::Object(consumed(out, &rec)),
            Err(e) => {
                fantastic_kernel::refusal::refusal(fantastic_kernel::refusal::INVALID_META, e)
            }
        }
    }

    /// `spawn`: a starter placed (owner's workflow b): ONE `py_agent.tools` agent made under
    /// `canvas_root`, its record naming the `starter` and the NEW folder its program goes
    /// in (`programs/py_<hex>/` of the state folder), and the two agents it goes through made
    /// with it as its children: the exec agent `<id>_exec`, which runs the program there with
    /// `PATH`, and the file agent `<id>_files`, which serves `programs/`. At its first boot
    /// the agent writes the starter's files there and takes its program settings on its own
    /// record.
    async fn spawn(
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
            Err(e) => {
                return done(fantastic_kernel::refusal(
                    fantastic_kernel::refusal::NOT_FOUND,
                    text("spawn.state_folder", &[("why", &e.to_string())]),
                ))
                .await
            }
        };
        let name = format!("py_{}", &hex8()[..6]);
        let id = format!("{name}_1");
        let folder = state.join("programs").join(&id).display().to_string();
        let (exec, files) = (format!("{id}_exec"), format!("{id}_files"));
        let mut spec = stamp;
        for (k, v) in [
            ("starter", json!(kind)),
            ("folder", json!(id)),
            ("exec_bridge_id", json!(exec)),
            ("file_bridge_id", json!(files)),
            (
                "agents",
                json!([
                    {"id": exec, "handler_module": "exec_bridge.tools", "allowed": [".*"],
                     "cwd": format!("@state/programs/{id}"), "inherit_env": ["PATH"],
                     "can": {id.as_str(): {"call": ["result"]}}},
                    {"id": files, "handler_module": "file_bridge.tools",
                     "root": "@state/programs", "allow": [id]},
                ]),
            ),
        ] {
            spec.insert(k.into(), v);
        }
        for (k, v) in [
            ("type", json!("create_agent")),
            ("parent_id", json!(me.0)),
            ("id", json!(id)),
            ("handler_module", json!(fantastic_py_agent::HANDLER_MODULE)),
        ] {
            spec.insert(k.into(), v);
        }
        let asked = spec.get("can").cloned();
        spec.remove("meta");
        if let Some(m) = meta {
            spec.insert("meta".into(), Value::Object(m));
        }
        create_child(host, by, spec, asked, move |r| async move {
            if let Some(e) = r.get("error").and_then(Value::as_str) {
                return done(fantastic_kernel::refusal(
                    fantastic_kernel::refusal::BAD_ARG,
                    text("spawn.agent", &[("id", &id), ("why", e)]),
                ))
                .await;
            }
            done(json!({"id": id, "root": id, "folder": folder, "kind": "bundle"})).await;
        })
        .await;
    }

    /// Whether `id` sits under `me` (strictly).
    fn below(host: &Host, me: &AgentId, id: &str) -> bool {
        let mut cur = host
            .kernel
            .resolve_target(id)
            .and_then(|a| a.record().parent_id);
        let mut hops = 0;
        while let Some(p) = cur {
            if p == me.0 {
                return true;
            }
            hops += 1;
            if hops > 4096 {
                return false;
            }
            cur = host
                .kernel
                .resolve_target(p.as_str())
                .and_then(|a| a.record().parent_id);
        }
        false
    }

    /// `create {record}` — one direct child of this canvas, exactly as asked; `meta` places
    /// its cell.
    async fn create(
        host: &Host,
        by: &By,
        me: &AgentId,
        child: verbs::ChildRecord,
        meta: Option<Map<String, Value>>,
        done: Done<Value>,
    ) {
        let handler = child.handler_module.clone();
        let want_id = child.id.clone();
        let rec = child.into_map();
        // a child asked again is the same child
        if let Some(id) = want_id.as_deref() {
            if let Some(a) = host.kernel.resolve_target(id) {
                let r = a.record();
                if r.parent_id.as_deref() == Some(me.0.as_str())
                    && r.handler_module.as_deref() == Some(handler.as_str())
                {
                    return done(json!({"id": id, "existed": true})).await;
                }
                return done(fantastic_kernel::refusal(
                    fantastic_kernel::refusal::EXISTS,
                    text("create.exists", &[("id", id)]),
                ))
                .await;
            }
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
                let why = format!("create: {e}");
                let code = fantastic_kernel::refusal::BAD_ARG;
                return done(match r.get("hint").and_then(Value::as_str) {
                    Some(hint) => fantastic_kernel::refusal_hint(code, why, hint),
                    None => fantastic_kernel::refusal(code, why),
                })
                .await;
            }
            done(r).await;
        })
        .await;
    }

    /// `delete {id}` — an agent of this node's subtree, and its own subtree (a chat takes the
    /// provider that is its child with it).
    async fn delete(host: &Host, by: &By, me: &AgentId, id: &str, done: Done<Value>) {
        if !Self::below(host, me, id) {
            return done(fantastic_kernel::refusal(
                fantastic_kernel::refusal::NOT_FOUND,
                format!("delete: no {id:?} under `{}`", me.0),
            ))
            .await;
        }
        to_kernel(
            host,
            by,
            json!({"type": "delete_agent", "id": id}),
            move |r| async move { done(r).await },
        )
        .await;
    }

    /// `add_mcp {url}` — ONE remote MCP server as an agent (`mcp_client`) made under this
    /// node. A key it needs is its record's (`credentials` and its line on the store),
    /// written like any record.
    async fn add_mcp(host: &Host, by: &By, me: &AgentId, a: verbs::AddMcp, done: Done<Value>) {
        const MCP: &str = fantastic_mcp_client::HANDLER_MODULE;
        let url = a.url;
        let slug: String = host_of(&url)
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        let id = format!("mcp_{}_{}", slug.trim_matches('_'), hex8());
        let mut spec = Map::new();
        spec.insert("type".into(), json!("create_agent"));
        spec.insert("parent_id".into(), json!(me.0));
        spec.insert("id".into(), json!(id));
        spec.insert("handler_module".into(), json!(MCP));
        spec.insert("url".into(), json!(url));
        spec.insert("can".into(), json!({}));
        create_child(host, by, spec, None, move |r| async move {
            if let Some(e) = r.get("error").and_then(Value::as_str) {
                return done(fantastic_kernel::refusal(
                    fantastic_kernel::refusal::BAD_ARG,
                    format!("add_mcp: {e}"),
                ))
                .await;
            }
            done(json!({"id": id})).await;
        })
        .await;
    }

    /// `configure_mcp {id, url?}` — an MCP agent's SETTINGS (owner 2026-10-11:
    /// "settings to edit mcp and reset"): a new url, then `boot` — it connects again and
    /// lists the server's tools. No url: a reset (reconnect as it is).
    async fn configure_mcp(host: &Host, by: &By, a: verbs::ConfigureMcp, done: Done<Value>) {
        const MCP: &str = fantastic_mcp_client::HANDLER_MODULE;
        let id = a.id;
        let Some(meta) = Self::meta_of(host, &id) else {
            return done(fantastic_kernel::refusal(
                fantastic_kernel::refusal::NOT_FOUND,
                text("configure_mcp.no_agent", &[("id", &format!("{id:?}"))]),
            ))
            .await;
        };
        if host
            .kernel
            .resolve_target(id.as_str())
            .and_then(|a| a.record().handler_module.clone())
            .as_deref()
            != Some(MCP)
        {
            return done(fantastic_kernel::refusal(
                fantastic_kernel::refusal::BAD_ARG,
                text("configure_mcp.not_mcp", &[("id", &format!("{id:?}"))]),
            ))
            .await;
        }
        let url = match a.url {
            Some(u) => u,
            None => match meta.get("url").and_then(Value::as_str) {
                Some(u) => u.to_string(),
                None => {
                    return done(fantastic_kernel::refusal(
                        fantastic_kernel::refusal::BAD_ARG,
                        text("configure_mcp.no_url", &[("id", &format!("{id:?}"))]),
                    ))
                    .await
                }
            },
        };
        let upd = json!({"type": "update_agent", "id": id, "url": url});
        let (h, by2) = (host.clone(), by.clone());
        to_kernel(host, by, upd, move |r| async move {
            if let Some(e) = r.get("error").and_then(Value::as_str) {
                return done(fantastic_kernel::refusal(
                    fantastic_kernel::refusal::BAD_ARG,
                    format!("configure_mcp: {e}"),
                ))
                .await;
            }
            // the reconnect is the asker's too: it updated the agent, it boots it
            by2.asker(
                &h,
                &id.clone(),
                json!({"type": "boot"}),
                move |b| async move {
                    if let Some(e) = b.result.get("error").and_then(Value::as_str) {
                        return done(fantastic_kernel::refusal(
                            fantastic_kernel::refusal::BAD_ARG,
                            format!("configure_mcp: reconnecting: {e}"),
                        ))
                        .await;
                    }
                    done(json!({"id": id, "url": url})).await;
                },
            )
            .await;
        })
        .await;
    }

    /// `canvases` — every canvas, the main one (declarative `main: true`) first.
    fn canvases(host: &Host) -> Value {
        let mut out: Vec<Value> = tree::canvases(host)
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
        host.kernel
            .resolve_target(id)
            .map(|a| a.record().meta.clone())
    }

    /// The kept dialogs: `dialog` rows in the AI store, the newest row per AI wins — `{id:
    /// {name}}`. Read with [`By::own`]: inside a handler (the canvas node's) the read is that
    /// agent's, checked against its own line on the store, and the rows are those under its
    /// own key; from the shell, the operator's. `done` gets them with the read's settle.
    pub(crate) async fn dialogs_map(
        host: &Host,
        by: &By,
        me: &AgentId,
        done: Done<Result<Map<String, Value>, String>>,
    ) {
        let store = match store_of(host, me) {
            Ok(s) => s,
            Err(e) => return done(Err(e)).await,
        };
        by.own(
            host,
            &store,
            json!({"type": "read", "kinds": [DIALOG]}),
            move |out| async move {
                let r = out.result;
                if let Some(e) = r.get("error").and_then(Value::as_str) {
                    return done(Err(text("dialogs.read", &[("why", e)]))).await;
                }
                let mut out = Map::new();
                for row in r["rows"].as_array().cloned().unwrap_or_default() {
                    if let Some(ai) = row.get("ai").and_then(Value::as_str) {
                        out.insert(ai.to_string(), json!({"name": row.get("name")}));
                    }
                }
                done(Ok(out)).await;
            },
        )
        .await;
    }

    /// One `dialog` row: AI `ai` kept as `name`. Appended with [`By::own`], as
    /// [`Self::dialogs_map`] reads: under the key of the agent whose handler runs it.
    async fn save_dialog(
        host: &Host,
        by: &By,
        me: &AgentId,
        ai: &str,
        name: &Value,
        done: Done<Result<(), String>>,
    ) {
        let store = match store_of(host, me) {
            Ok(s) => s,
            Err(e) => return done(Err(e)).await,
        };
        let row = json!({"kind": DIALOG, "ai": ai, "name": name});
        by.own(
            host,
            &store,
            json!({"type": "append", "rows": [row]}),
            move |out| async move {
                done(match out.result.get("error").and_then(Value::as_str) {
                    Some(e) => Err(text("dialogs.record", &[("why", e)])),
                    None => Ok(()),
                })
                .await;
            },
        )
        .await;
    }

    /// KEEP: the AI is on the project's memory store from its first pass, so a kept dialog
    /// is a recorded one — its name.
    async fn keep(host: &Host, by: &By, me: &AgentId, a: verbs::Keep, done: Done<Value>) {
        let ai = a.id;
        if Self::meta_of(host, &ai).is_none() {
            return done(fantastic_kernel::refusal(
                fantastic_kernel::refusal::NOT_FOUND,
                text("keep.no_ai", &[("ai", &format!("{ai:?}"))]),
            ))
            .await;
        }
        let (h, by2, me2) = (host.clone(), by.clone(), me.clone());
        Self::dialogs_map(
            host,
            by,
            me,
            cps::done(move |r: Result<Map<String, Value>, String>| async move {
                let dialogs = match r {
                    Ok(d) => d,
                    Err(e) => {
                        return done(fantastic_kernel::refusal(
                            fantastic_kernel::refusal::NOT_FOUND,
                            e,
                        ))
                        .await
                    }
                };
                if let Some(d) = dialogs.get(&ai) {
                    return done(json!({"kept": ai, "name": d["name"]})).await;
                }
                let name = a.name.unwrap_or_else(|| ai.clone());
                Self::save_dialog(
                    &h,
                    &by2,
                    &me2,
                    &ai.clone(),
                    &json!(name),
                    cps::done(move |r: Result<(), String>| async move {
                        done(match r {
                            Ok(()) => json!({"kept": ai, "name": name}),
                            Err(e) => {
                                fantastic_kernel::refusal(fantastic_kernel::refusal::BAD_ARG, e)
                            }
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
                    Err(e) => {
                        return done(fantastic_kernel::refusal(
                            fantastic_kernel::refusal::NOT_FOUND,
                            e,
                        ))
                        .await
                    }
                };
                if !dialogs.contains_key(&ai) {
                    return done(fantastic_kernel::refusal_hint(
                        fantastic_kernel::refusal::NOT_FOUND,
                        text("rename.not_kept", &[("ai", &format!("{ai:?}"))]),
                        text("rename.not_kept.hint", &[]),
                    ))
                    .await;
                }
                let named = json!(name);
                Self::save_dialog(
                    &h,
                    &by2,
                    &me2,
                    &ai.clone(),
                    &named.clone(),
                    cps::done(move |r: Result<(), String>| async move {
                        done(match r {
                            Ok(()) => json!({"id": ai, "name": named}),
                            Err(e) => {
                                fantastic_kernel::refusal(fantastic_kernel::refusal::BAD_ARG, e)
                            }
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
                        "id": id, "name": v.get("name"),
                        "live": h.kernel.exists(id.as_str()),
                    })).collect::<Vec<_>>()}),
                    Err(e) => fantastic_kernel::refusal(fantastic_kernel::refusal::NOT_FOUND, e),
                })
                .await;
            }),
        )
        .await;
    }

    /// REOPEN a kept dialog in a new cell: its live AI (one dialog, several cells). An AI
    /// that is no longer in the tree is made again from its records, never here; its history
    /// is in the memory store under its own id.
    async fn reopen(host: &Host, by: &By, me: &AgentId, a: verbs::Reopen, done: Done<Value>) {
        let ai = a.id;
        let h = host.clone();
        Self::dialogs_map(
            host,
            by,
            me,
            cps::done(move |r: Result<Map<String, Value>, String>| async move {
                let dialogs = match r {
                    Ok(d) => d,
                    Err(e) => {
                        return done(fantastic_kernel::refusal(
                            fantastic_kernel::refusal::NOT_FOUND,
                            e,
                        ))
                        .await
                    }
                };
                let Some(d) = dialogs.get(&ai) else {
                    return done(fantastic_kernel::refusal(
                        fantastic_kernel::refusal::NOT_FOUND,
                        text("reopen.not_kept", &[("ai", &format!("{ai:?}"))]),
                    ))
                    .await;
                };
                if !h.kernel.exists(ai.as_str()) {
                    return done(fantastic_kernel::refusal_hint(
                        fantastic_kernel::refusal::NOT_FOUND,
                        text("reopen.gone", &[("ai", &format!("{ai:?}"))]),
                        text("reopen.gone.hint", &[]),
                    ))
                    .await;
                }
                done(json!({"id": ai, "root": ai, "name": d.get("name"), "shared": true})).await;
            }),
        )
        .await;
    }
}

#[async_trait]
impl Handler for CanvasBundle {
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

    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        // REFLECT: what it is, the skin and background its record names for the page that
        // opens it (#920: the page reads them here, it names no agent of its own), and its own
        // URL on the web host its record names (`link`, #1271): asked of that host, the
        // canvas's own call, so the settle follows its reply (#920)
        if let verbs::Call::Reflect(_) = call {
            let rec = kernel
                .resolve_target(agent_id.as_str())
                .map(|a| a.record().meta.clone())
                .unwrap_or_default();
            let mut out = json!({
                "handler_module": HANDLER_MODULE,
                "sentence": MAN.lines().next().unwrap_or(MAN),
            });
            for k in LOOK {
                if let Some(v) = rec.get(k).filter(|v| v.is_string()) {
                    out[k] = v.clone();
                }
            }
            let Some(host) = Self::host(kernel) else {
                return Ok(Some(out));
            };
            let (by, me) = (By::here(), agent_id.clone());
            let reply = cps::reply_later(kernel, |done| async move {
                let then = cps::done(move |url: Result<String, String>| async move {
                    let mut out = out;
                    if let Ok(url) = url {
                        out["url"] = json!(url);
                    }
                    done(out).await;
                });
                link::url(&host, &by, me.as_str(), then).await;
            })
            .await;
            return Ok(Some(reply));
        }
        let Some(host) = Self::host(kernel) else {
            return Ok(Some(fantastic_kernel::refusal(
                fantastic_kernel::refusal::NOT_FOUND,
                text("no_root", &[]),
            )));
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
            Self::run(&host, &by, &me, call, done).await;
        })
        .await;
        Ok(Some(reply))
    }

    async fn on_delete(&self, agent_id: &AgentId, kernel: &Arc<Kernel>) -> Result<(), BundleError> {
        follow::stop(kernel, agent_id);
        if let Some(host) = Self::host(kernel) {
            state::purge(&host, agent_id);
        }
        Ok(())
    }

    async fn on_shutdown(
        &self,
        agent_id: &AgentId,
        kernel: &Arc<Kernel>,
    ) -> Result<(), BundleError> {
        follow::stop(kernel, agent_id);
        Ok(())
    }
}

impl CanvasBundle {
    /// One of the canvas's own verbs; `meta` on `create` and `spawn` places what they make.
    pub(crate) async fn run(
        host: &Host,
        by: &By,
        me: &AgentId,
        call: verbs::Call,
        done: Done<Value>,
    ) {
        match call {
            verbs::Call::Reflect(_) | verbs::Call::Boot(_) => {
                done(fantastic_kernel::refusal(
                    fantastic_kernel::refusal::BAD_ARG,
                    text("not_a_verb", &[]),
                ))
                .await;
            }
            verbs::Call::State(_) => page::state_of(host, by, me, done).await,
            verbs::Call::Move(a) => page::move_cell(host, by, me, a, done).await,
            verbs::Call::Lock(a) => page::lock(host, by, me, a, done).await,
            verbs::Call::Hide(a) => page::flag(host, by, me, "hide", a.id, done).await,
            verbs::Call::Show(a) => page::flag(host, by, me, "show", a.id, done).await,
            verbs::Call::Min(a) => page::flag(host, by, me, "min", a.id, done).await,
            verbs::Call::Max(a) => page::flag(host, by, me, "max", a.id, done).await,
            verbs::Call::TerminalRenderer(a) => {
                page::terminal_renderer(host, by, me, a, done).await
            }
            verbs::Call::Create(a) => Self::create(host, by, me, a.record, a.meta, done).await,
            verbs::Call::Delete(a) => Self::delete(host, by, me, &a.id, done).await,
            verbs::Call::Presets(_) => done(Self::presets(host, me)).await,
            verbs::Call::Spawn(a) => {
                Self::spawn(host, by, me, &a.bundle, a.stamp, a.meta, done).await
            }
            verbs::Call::Keep(a) => Self::keep(host, by, me, a, done).await,
            verbs::Call::Rename(a) => Self::rename(host, by, me, a, done).await,
            verbs::Call::Dialogs(_) => Self::dialogs(host, by, me, done).await,
            verbs::Call::Reopen(a) => Self::reopen(host, by, me, a, done).await,
            verbs::Call::NewCanvas(a) => {
                tree::new_canvas(
                    host,
                    by,
                    &me.0,
                    &a.name,
                    cps::done(move |r: Result<String, String>| async move {
                        done(match r {
                            Ok(id) => json!({"id": id}),
                            Err(e) => {
                                fantastic_kernel::refusal(fantastic_kernel::refusal::BAD_ARG, e)
                            }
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

/// A test host with the canvas registered: for this crate's tests and the host's.
#[cfg(any(test, feature = "test-support"))]
pub mod testing {
    use super::*;
    use fantastic_kernel::Agent;
    use std::path::PathBuf;

    /// What a chat's line on the memory store calls in these tests: its rows, `copy` of them
    /// to a fork, and `search`.
    pub const STORE_VERBS: [&str; 4] = ["append", "read", "copy", "search"];

    /// A stand-in under the bundle name it carries: it answers `ping` and `complete`.
    pub struct Stand(pub &'static str);

    fantastic_kernel::stand_in_verbs!(stand_verbs { Ping "ping" {}, Complete "complete" {} });

    #[async_trait]
    impl Handler for Stand {
        type Call = stand_verbs::Call;

        fn name(&self) -> &str {
            self.0
        }

        fn man(&self) -> &'static str {
            "A test stand-in agent."
        }

        fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
            stand_verbs::VERBS
        }

        fn record(&self) -> &'static fantastic_kernel::RecordDecl {
            fantastic_kernel::fixture_record!()
        }

        async fn handle(
            &self,
            _id: &AgentId,
            call: Self::Call,
            _k: &Arc<Kernel>,
        ) -> Result<Reply, BundleError> {
            Ok(match call {
                stand_verbs::Call::Ping(_) => Some(json!({"pong": true})),
                stand_verbs::Call::Complete(_) => Some(json!({"done": true})),
                stand_verbs::Call::Reflect(_) => None,
            })
        }
    }

    fantastic_kernel::stand_in_verbs!(store_verbs {
        Append "append" { rows: Vec<serde_json::Value> },
        Read "read" { kinds: Option<Vec<String>> },
    });

    /// A memory store that keeps the rows appended to it and answers a read with all of them.
    #[derive(Default)]
    pub struct FakeStore(std::sync::Mutex<Vec<Value>>);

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

        async fn handle(
            &self,
            id: &AgentId,
            call: Self::Call,
            _k: &Arc<Kernel>,
        ) -> Result<Reply, BundleError> {
            let mut rows = self.0.lock().unwrap();
            Ok(Some(match call {
                store_verbs::Call::Append(a) => {
                    rows.extend(a.rows);
                    json!({"ok": true})
                }
                store_verbs::Call::Read(_) => json!({"rows": *rows}),
                store_verbs::Call::Reflect(_) => {
                    json!({"id": id.as_str(), "sentence": "a store"})
                }
            }))
        }
    }

    /// A host on a kernel whose root is `kernel`, a canvas `canvas_root` and the memory
    /// store `memory` (a stand-in), with stand-ins for a chat (`ai_chat.tools`), a provider
    /// (`vllm_backend.tools`), a program agent and its two bridges, and a row store
    /// (`fake_store.tools`). The test drives it as the operator.
    pub async fn host(name: &str) -> (Host, PathBuf) {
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
        kernel.bundles.register(HANDLER_MODULE, CanvasBundle);
        for name in [
            "vllm_backend.tools",
            "ai_chat.tools",
            "file_bridge.tools",
            "exec_bridge.tools",
            fantastic_py_agent::HANDLER_MODULE,
        ] {
            kernel.bundles.register(name, Stand(name));
        }
        kernel
            .bundles
            .register("fake_store.tools", FakeStore::default());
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
        let h = Host {
            kernel,
            cfg: ClientCfg::here(),
            root: "kernel".to_string(),
        };
        for spec in [
            json!({"parent_id": "kernel", "id": "memory", "handler_module": fantastic_core::HANDLER_MODULE}),
            json!({"parent_id": "kernel", "id": "canvas_root", "handler_module": HANDLER_MODULE,
                   "memory_store_id": "memory", "can": {"memory": {"call": STORE_VERBS}}}),
        ] {
            let mut payload = spec.as_object().unwrap().clone();
            payload.insert("type".into(), json!("create_agent"));
            let out = cps::op(&h, "kernel", Value::Object(payload)).await;
            assert!(out.result.get("error").is_none(), "{:?}", out.result);
        }
        (h, dir)
    }
}

/// The canvas's `create`, `delete`, kept dialogs and declared verbs, on a real kernel.
#[cfg(test)]
pub(crate) mod create_tests {
    use super::testing::STORE_VERBS;
    use super::*;
    use std::path::PathBuf;

    /// `create` of a `{record}` payload.
    async fn create_rec(h: &Host, me: &AgentId, p: &Value) -> Value {
        cps::run(|d| {
            CanvasBundle::create(
                h,
                &By::Operator,
                me,
                serde_json::from_value(p["record"].clone()).expect("a child record"),
                None,
                d,
            )
        })
        .await
    }

    /// A host on a kernel whose root is `kernel`, a canvas `canvas_root`
    /// and the memory store `memory`. The test drives it as the operator.
    pub(crate) async fn host(name: &str) -> (Host, PathBuf) {
        super::testing::host(name).await
    }

    pub(crate) fn record_of(h: &Host, id: &str) -> Map<String, Value> {
        h.kernel
            .resolve_target(id)
            .map(|a| a.record().meta.clone())
            .unwrap_or_default()
    }

    /// A chat record as the page's leg would ask for one: exactly the record it is made from.
    fn chat_rec(id: &str, can: Value) -> Value {
        json!({"handler_module": "ai_chat.tools", "id": id, "provider_id": format!("{id}_provider"),
               "memory_store_id": "memory", "can": can})
    }

    #[tokio::test]
    async fn create_makes_exactly_the_record_it_is_given() {
        let (h, dir) = host("as-asked").await;
        let me = AgentId::from("canvas_root");
        let rec = chat_rec("helper", json!({"memory": {"call": STORE_VERBS}}));
        let out = create_rec(&h, &me, &json!({"record": rec})).await;
        assert_eq!(out["id"], json!("helper"), "{out}");
        let made = h.kernel.resolve_target("helper").unwrap().record();
        assert_eq!(made.parent_id.as_deref(), Some("canvas_root"));
        assert_eq!(made.handler_module.as_deref(), Some("ai_chat.tools"));
        let chat = record_of(&h, "helper");
        assert_eq!(chat["provider_id"], json!("helper_provider"));
        assert_eq!(chat["can"], json!({"memory": {"call": STORE_VERBS}}));
        assert!(
            !h.kernel.exists("helper_provider"),
            "no provider is made beside it"
        );
        // asked again as the same handler, it is the same child
        let again = create_rec(&h, &me, &json!({"record": chat_rec("helper", json!({}))})).await;
        assert_eq!(again, json!({"id": "helper", "existed": true}), "{again}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The `can` the blueprint writes on agent `id` (the `@root` line left out).
    /// The host's blueprint, read from its file: the lines the canvas holds there.
    const BLUEPRINT: &str = include_str!("../../../blueprint.yaml");
    /// The blueprint's stand-in for the kernel root.
    const ROOT_PLACEHOLDER: &str = "@root";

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
        let doc: Value = serde_yaml::from_str(BLUEPRINT).expect("the blueprint parses");
        let mut can = find(doc["agents"].as_array().expect("agents"), id)
            .expect("the agent is in the blueprint")["can"]
            .as_object()
            .expect("a can")
            .clone();
        can.remove(ROOT_PLACEHOLDER);
        can
    }

    /// The host of [`host`] with the blueprint's own lines on `canvas_root` and on the page's
    /// leg `canvas_ws` (a plain agent here that asks), a cell `tree_cell` with a child
    /// `tree_kid` and a cell `plain_cell` under `canvas_root`, `programs` and `files` beside it. Each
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
            ("files", "kernel", "fake_store.tools"),
        ] {
            let spec = json!({"type": "create_agent", "parent_id": parent, "id": id, "handler_module": handler});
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

    /// `payload` as the page's leg: its call to the main canvas.
    async fn as_page(h: &Host, payload: Value) -> Value {
        let item = fantastic_kernel::Item::new(AgentId::from("canvas_root"), payload);
        fantastic_kernel::test_support::as_agent(
            "canvas_ws",
            fantastic_kernel::test_support::settled(&h.kernel, vec![item]),
        )
        .await
        .remove(0)
        .result
    }

    /// What the page's leg is answered when it makes a chat that carries a `reflect` line on
    /// `target` (a peer line on an existing cell).
    async fn chat_with_peer_line(h: &Host, id: &str, target: &str) -> Value {
        as_page(h, json!({"type": "create", "record": chat_rec(id, json!({target: {"call": ["reflect"]}}))})).await
    }

    /// The page's "python agent" tile: the shipped lines of the page's leg let `spawn` make the
    /// program agent with its exec agent and its file agent. The `files` line forced on every
    /// file agent the page makes is under the program agent's cap; the exec agent, as which
    /// the program calls, holds its one line back and nothing else.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_page_spawns_a_starter_with_its_two_agents_by_the_shipped_lines() {
        let (h, dir) = blueprint_world("blueprint-spawn").await;
        let r = as_page(&h, json!({"type": "spawn", "bundle": "python_agent"})).await;
        let id = r["id"].as_str().unwrap_or_else(|| panic!("{r}"));
        assert!(h.kernel.exists(&format!("{id}_files")), "{r}");
        assert_eq!(
            record_of(&h, &format!("{id}_exec"))["can"],
            json!({id: {"call": ["result"]}})
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The main canvas's named create line holds no line on the cells it already has: a chat
    /// carrying a peer line on one (a plain cell, a cell with a child, the child) is refused
    /// by the canvas's own lines ("a writer hands out only what its own can holds") and
    /// nothing is made; a line the page's leg and the canvas both hold (`programs`) is handed
    /// out, and a bundle the line does not name is refused.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_peer_line_on_existing_cells_is_the_canvas_lines_to_hand_out() {
        let (h, dir) = blueprint_world("blueprint-peer").await;
        for target in ["plain_cell", "tree_cell", "tree_kid"] {
            let id = format!("p_{target}");
            let r = chat_with_peer_line(&h, &id, target).await;
            let e = r["error"].as_str().unwrap_or_default();
            assert!(
                e.contains("'canvas_root' holds no call 'reflect'"),
                "{target}: {r}"
            );
            assert!(!h.kernel.exists(&id), "{target}: nothing is made");
        }
        let r = as_page(&h, json!({"type": "create", "record": chat_rec("p_programs", json!({"programs": {"call": ["run"]}}))})).await;
        assert_eq!(r["id"], json!("p_programs"), "{r}");
        assert_eq!(
            record_of(&h, "p_programs")["can"]["programs"],
            json!({"call": ["run"]})
        );
        let r = as_page(&h, json!({"type": "create", "record": {"handler_module": "fake_store.tools", "id": "unnamed"}})).await;
        assert!(
            r.get("error").is_some() && !h.kernel.exists("unnamed"),
            "{r}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A chat that may hand out a line itself, asking the canvas for a cell with it: the canvas
    /// still refuses (its own lines hold none), and says how the chat makes that cell itself.
    /// An asker that is no chat is not told of a chat's verb.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_refused_line_tells_a_chat_how_to_make_the_cell_itself() {
        let (h, dir) = blueprint_world("line-hint").await;
        for (id, hm) in [("asking_chat", "ai_chat.tools"), ("asking_plain", "fake_store.tools")] {
            let r = cps::op(&h, "kernel", json!({"type": "create_agent", "parent_id": "canvas_root", "id": id, "handler_module": hm})).await;
            assert!(r.result.get("error").is_none(), "{:?}", r.result);
            for (target, line) in [
                ("canvas_root", json!({"call": ["create"], "create": {"who": ["*"], "what": "*"}})),
                ("plain_cell", json!({"call": ["reflect"]})),
            ] {
                fantastic_kernel::test_support::grant(&h.kernel, id, target, line);
            }
            let made = format!("{id}_cell");
            let item = fantastic_kernel::Item::new(
                AgentId::from("canvas_root"),
                json!({"type": "create", "record": chat_rec(&made, json!({"plain_cell": {"call": ["reflect"]}}))}),
            );
            let r = fantastic_kernel::test_support::as_agent(
                id,
                fantastic_kernel::test_support::settled(&h.kernel, vec![item]),
            )
            .await
            .remove(0)
            .result;
            let e = r["error"].as_str().unwrap_or_default();
            assert!(e.contains("'canvas_root' holds no call 'reflect'"), "{r}");
            assert!(!h.kernel.exists(&made), "nothing is made");
            let hint = r["hint"].as_str().unwrap_or_default();
            if hm == "ai_chat.tools" {
                for part in ["subagent", "asking_chat", "parent_id=canvas_root"] {
                    assert!(hint.contains(part), "{part}: {r}");
                }
            } else {
                assert!(!hint.is_empty() && !hint.contains("subagent"), "{r}");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// RULE C (#918): a chat the page makes on the main canvas may carry lines only on
    /// agents the canvas holds itself. An EXISTING `ai_chat` cell (`pg`) under `canvas_root`
    /// is not one: a new chat naming it in a line is refused and nothing is made.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn rule_c_a_new_chat_naming_an_existing_chat_is_refused() {
        let (h, dir) = blueprint_world("blueprint-rule-c").await;
        let r = as_page(
            &h,
            json!({"type": "create", "record": chat_rec("pg", json!({}))}),
        )
        .await;
        assert_eq!(r["id"], json!("pg"), "{r}");
        let r = as_page(&h, json!({"type": "create", "record": chat_rec("c_pg", json!({"pg": {"call": ["complete"]}}))})).await;
        assert!(r.get("error").is_some(), "{r}");
        assert!(!h.kernel.exists("c_pg"), "nothing is made");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// gm rule 7, Q39: the canvas `create` and `delete` act for the asker, so the kernel checks
    /// them as the asker. A call line on the canvas node gives no create; the asker's own create
    /// line is what lets it delete an agent it selects; rule 5 holds through the verb.
    #[tokio::test]
    async fn a_canvas_create_or_delete_is_checked_as_the_asker() {
        let (h, dir) = host("asker").await;
        for (id, parent) in [
            ("asker", "kernel"),
            ("self_asker", "canvas_root"),
            ("seeded", "canvas_root"),
        ] {
            let r = cps::op(&h, "kernel", json!({"type": "create_agent", "parent_id": parent, "id": id, "handler_module": "fake_store.tools"}))
                .await;
            assert!(r.result.get("error").is_none(), "{:?}", r.result);
        }
        let ask = |who: &'static str, p: Value| {
            let h = &h;
            async move {
                let item = fantastic_kernel::Item::new(AgentId::from("canvas_root"), p);
                fantastic_kernel::test_support::as_agent(
                    who,
                    fantastic_kernel::test_support::settled(&h.kernel, vec![item]),
                )
                .await
                .remove(0)
                .result
            }
        };
        // a call line on the canvas node, no create line: the create is refused, nothing is made
        fantastic_kernel::test_support::grant(
            &h.kernel,
            "asker",
            "canvas_root",
            json!({"call": ["create", "delete"]}),
        );
        let r = ask("asker", json!({"type": "create", "record": {"handler_module": "fake_store.tools", "id": "made"}})).await;
        assert!(r.get("error").is_some(), "{r}");
        assert!(!h.kernel.exists("made"), "the asker holds no create line");
        let r = ask("asker", json!({"type": "delete", "id": "seeded"})).await;
        assert!(r.get("error").is_some(), "{r}");
        assert!(
            h.kernel.exists("seeded"),
            "the asker holds no delete on `seeded`"
        );
        // a create line on the canvas that selects `seeded` and the asker itself
        fantastic_kernel::test_support::grant(
            &h.kernel,
            "self_asker",
            "$parent",
            json!({"call": ["delete"]}),
        );
        fantastic_kernel::test_support::grant(
            &h.kernel,
            "self_asker",
            "canvas_root",
            json!({"create": {"who": ["*"], "what": "*"}}),
        );
        // rule 5: never its own record, even through the canvas verb
        let r = ask("self_asker", json!({"type": "delete", "id": "self_asker"})).await;
        assert!(r.get("error").is_some(), "{r}");
        assert!(
            h.kernel.exists("self_asker"),
            "nothing deletes its own record"
        );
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
        let g = |holder: &str, target: &str, level: Value| {
            fantastic_kernel::test_support::grant(&h.kernel, holder, target, level)
        };
        let star = json!({"who": ["*"], "what": "*"});
        // the legs: a create line on the user space (it calls the canvases below it)
        g("leg", "canvas_root", json!({"create": star}));
        g("keyed", "canvas_root", json!({"create": star}));
        g("keyed", "keys", json!({"call": ["ping"]}));
        g(
            "narrow",
            "canvas_root",
            json!({"create": {"who": ["n_*"], "what": {"fake_store.tools": {}}}}),
        );
        // its create line selects no canvas: calling the garage is its own line
        g("narrow", "garage", json!({"call": ["create"]}));
        // the canvases: the garage forces a `can`, `sub` frees `can`; canvas_root caps their key line
        g(
            "garage",
            "garage",
            json!({"create": {"who": ["*"], "what": {"fake_store.tools": {"note": "*", "can": {"keys": {"call": ["ping"]}}}}}}),
        );
        g("garage", "keys", json!({"call": ["ping"]}));
        g(
            "sub",
            "sub",
            json!({"create": {"who": ["*"], "what": {"fake_store.tools": {"can": "*"}}}}),
        );
        g("sub", "keys", json!({"call": ["ping"]}));
        g("canvas_root", "keys", json!({"call": ["ping"]}));
        let ask = |who: &'static str, node: &'static str, record: Value| {
            let h = &h;
            async move {
                let item = fantastic_kernel::Item::new(
                    AgentId::from(node),
                    json!({"type": "create", "record": record}),
                );
                fantastic_kernel::test_support::as_agent(
                    who,
                    fantastic_kernel::test_support::settled(&h.kernel, vec![item]),
                )
                .await
                .remove(0)
                .result
            }
        };
        // both allow it: made by the garage, its forced `can` over the child, the asked field kept
        let r = ask(
            "leg",
            "garage",
            json!({"handler_module": "fake_store.tools", "id": "s1", "note": "n"}),
        )
        .await;
        assert!(r.get("error").is_none(), "{r}");
        let rec = h.kernel.resolve_target("s1").expect("made").record();
        assert_eq!(rec.parent_id.as_deref(), Some("garage"));
        assert_eq!(
            rec.meta["can"],
            json!({"keys": {"call": ["ping"]}}),
            "the garage line's forced can"
        );
        assert_eq!(rec.meta["note"], json!("n"));
        // the asker allows it and the garage's line does not select the bundle: the garage
        // creates under itself by position, so it is made
        let r = ask(
            "leg",
            "garage",
            json!({"handler_module": "file_bridge.tools", "id": "u1"}),
        )
        .await;
        assert!(r.get("error").is_none(), "{r}");
        assert!(h.kernel.exists("u1"));
        // the garage allows it, the asker's `who` does not: refused; inside its `who`, made
        let r = ask(
            "narrow",
            "garage",
            json!({"handler_module": "fake_store.tools", "id": "s2"}),
        )
        .await;
        assert!(r.get("error").is_some(), "{r}");
        assert!(!h.kernel.exists("s2"));
        let r = ask(
            "narrow",
            "garage",
            json!({"handler_module": "fake_store.tools", "id": "n_1"}),
        )
        .await;
        assert!(r.get("error").is_none(), "{r}");
        assert_eq!(
            h.kernel.resolve_target("n_1").expect("made").record().meta["can"],
            json!({"keys": {"call": ["ping"]}})
        );
        // a field the garage frees and the asker's line does not name: refused
        let r = ask(
            "narrow",
            "garage",
            json!({"handler_module": "fake_store.tools", "id": "n_2", "note": "x"}),
        )
        .await;
        assert!(r.get("error").is_some(), "{r}");
        assert!(!h.kernel.exists("n_2"));
        // a line the asker supplies: the canvas holds it, the asker does not — refused
        let r = ask("leg", "sub", json!({"handler_module": "fake_store.tools", "id": "c1", "can": {"keys": {"call": ["ping"]}}})).await;
        assert!(r.get("error").is_some(), "{r}");
        assert!(!h.kernel.exists("c1"));
        // an asker that holds it too: made, by the canvas node, with the line
        let r = ask("keyed", "sub", json!({"handler_module": "fake_store.tools", "id": "c2", "can": {"keys": {"call": ["ping"]}}})).await;
        assert!(r.get("error").is_none(), "{r}");
        assert_eq!(
            h.kernel.resolve_target("c2").expect("made").record().meta["can"],
            json!({"keys": {"call": ["ping"]}})
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #616: nothing adds the key's `get` for the asker. A spec naming a key, made through the
    /// generic `create_agent` path with no line, is made with no `credentials` line.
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
        assert!(
            rec.get("can").and_then(|c| c.get("credentials")).is_none(),
            "{rec:?}"
        );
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
        assert!(
            fantastic_kernel::send::as_operator(cps::agent_op(&h, "box", read.clone()))
                .await
                .result
                .get("error")
                .is_none()
        );
        // no scope at all (a bare spawn): nobody's, refused
        assert!(cps::agent_op(&h, "box", read.clone())
            .await
            .result
            .get("error")
            .is_some());
        // inside `inside`'s dispatch: its own send, and it holds no line on `box`
        let r = fantastic_kernel::test_support::as_agent(
            "inside",
            cps::agent_op(&h, "box", read.clone()),
        )
        .await
        .result;
        assert_eq!(
            r,
            fantastic_kernel::test_support::unknown_to(&h.kernel, "inside", "box"),
            "{r}"
        );
        fantastic_kernel::test_support::grant(
            &h.kernel,
            "inside",
            "box",
            json!({"call": ["read"]}),
        );
        let r = fantastic_kernel::test_support::as_agent(
            "inside",
            cps::agent_op(&h, "box", read.clone()),
        )
        .await
        .result;
        assert!(r.get("error").is_none(), "{r}");
        // the asker's send, asked by the operator: the operator's, where the agent holds nothing
        let r = fantastic_kernel::test_support::as_agent(
            "inside",
            cps::agent_op(&h, "box2", read.clone()),
        )
        .await
        .result;
        assert_eq!(
            r,
            fantastic_kernel::test_support::unknown_to(&h.kernel, "inside", "box2"),
            "{r}"
        );
        let r = fantastic_kernel::test_support::as_agent("inside", async {
            cps::asker_op(
                &h,
                &fantastic_kernel::Asker::current(),
                "box2",
                read.clone(),
            )
            .await
        })
        .await
        .result;
        assert!(r.get("error").is_none(), "{r}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn delete_takes_the_chat_and_its_provider() {
        let (h, dir) = host("delete").await;
        let me = AgentId::from("canvas_root");
        for (id, parent, hm) in [
            ("helper", "canvas_root", "ai_chat.tools"),
            ("helper_provider", "helper", "vllm_backend.tools"),
        ] {
            let r = cps::op(&h, "kernel", json!({"type": "create_agent", "parent_id": parent, "id": id, "handler_module": hm})).await;
            assert!(r.result.get("error").is_none(), "{:?}", r.result);
        }
        let out = cps::run(|d| CanvasBundle::delete(&h, &By::Operator, &me, "helper", d)).await;
        assert!(out.get("error").is_none(), "{out}");
        assert!(!h.kernel.exists("helper"), "the chat is gone");
        assert!(
            !h.kernel.exists("helper_provider"),
            "its provider, the chat's child, goes with it"
        );
        // the provider itself is deleted like any agent, the chat stays
        for (id, parent, hm) in [
            ("again", "canvas_root", "ai_chat.tools"),
            ("again_provider", "again", "vllm_backend.tools"),
        ] {
            let r = cps::op(&h, "kernel", json!({"type": "create_agent", "parent_id": parent, "id": id, "handler_module": hm})).await;
            assert!(r.result.get("error").is_none(), "{:?}", r.result);
        }
        let out =
            cps::run(|d| CanvasBundle::delete(&h, &By::Operator, &me, "again_provider", d)).await;
        assert!(out.get("error").is_none(), "{out}");
        assert!(!h.kernel.exists("again_provider") && h.kernel.exists("again"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// KEPT DIALOGS: `keep` records the dialog as a row on the canvas's store, `rename` names
    /// it again, `dialogs` lists it with its AI live, and `reopen` binds a cell to that live
    /// AI; a kept AI no longer in the tree is refused by name.
    #[tokio::test]
    async fn keep_records_a_dialog_and_reopen_binds_its_live_ai() {
        let (h, dir) = host("keep").await;
        let me = AgentId::from("canvas_root");
        // the kept dialog is a row on the project's store: that store keeps rows
        cps::op(
            &h,
            "kernel",
            json!({"type": "delete_agent", "id": "memory"}),
        )
        .await;
        for (id, parent, hm) in [
            ("memory", "kernel", "fake_store.tools"),
            ("helper", "canvas_root", "ai_chat.tools"),
        ] {
            let r = cps::op(&h, "kernel", json!({"type": "create_agent", "parent_id": parent, "id": id, "handler_module": hm})).await;
            assert!(r.result.get("error").is_none(), "{:?}", r.result);
        }
        // the shell's own calls: the operator's
        let call = |c: verbs::Call| {
            let (h, me) = (h.clone(), me.clone());
            fantastic_kernel::send::as_operator(async move {
                cps::run(|d| CanvasBundle::run(&h, &By::Operator, &me, c, d)).await
            })
        };
        let out = call(verbs::Call::Keep(verbs::Keep {
            id: "helper".into(),
            name: Some("kept".into()),
        }))
        .await;
        assert_eq!(out, json!({"kept": "helper", "name": "kept"}), "{out}");
        let out = call(verbs::Call::Rename(verbs::Rename {
            id: "helper".into(),
            name: "renamed".into(),
        }))
        .await;
        assert_eq!(out, json!({"id": "helper", "name": "renamed"}), "{out}");
        let out = call(verbs::Call::Dialogs(verbs::Dialogs {})).await;
        assert_eq!(
            out,
            json!({"dialogs": [{"id": "helper", "name": "renamed", "live": true}]}),
            "the newest row wins"
        );
        let out = call(verbs::Call::Reopen(verbs::Reopen {
            id: "helper".into(),
        }))
        .await;
        assert_eq!(
            out,
            json!({"id": "helper", "root": "helper", "name": "renamed", "shared": true}),
            "{out}"
        );
        cps::op(
            &h,
            "kernel",
            json!({"type": "delete_agent", "id": "helper"}),
        )
        .await;
        let out = call(verbs::Call::Reopen(verbs::Reopen {
            id: "helper".into(),
        }))
        .await;
        assert!(
            out["error"]
                .as_str()
                .is_some_and(|e| e.contains("not in the tree")),
            "{out}"
        );
        let out = call(verbs::Call::Reopen(verbs::Reopen {
            id: "nobody".into(),
        }))
        .await;
        assert!(
            out["error"]
                .as_str()
                .is_some_and(|e| e.contains("no kept dialog")),
            "{out}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn the_canvas_node_checks_every_call_against_its_declared_verbs() {
        let (h, dir) = host("declared").await;
        let ask = |p: Value| {
            let h = &h;
            async move { cps::op(h, "canvas_root", p).await.result }
        };
        let why = |r: &Value| {
            (
                r["reason"].as_str().map(str::to_string),
                r["arg"].as_str().map(str::to_string),
            )
        };
        let r = ask(json!({"type": "zzz_nope"})).await;
        assert_eq!(r["reason"], "unhandled", "{r}");
        for v in verbs::VERBS.iter().map(|v| v.name).chain(["reflect"]) {
            assert!(r["error"].as_str().unwrap().contains(v), "{v} in {r}");
        }
        for v in verbs::VERBS {
            let r = ask(json!({"type": v.name, "zzz_unknown": 1})).await;
            assert_eq!(
                why(&r),
                (Some("bad_arg".into()), Some("zzz_unknown".into())),
                "{}: {r}",
                v.name
            );
            let required: Vec<String> = fantastic_kernel::verbs::args(v.schema())
                .into_iter()
                .filter(|a| a.required)
                .map(|a| a.name)
                .collect();
            if !required.is_empty() {
                let r = ask(json!({"type": v.name})).await;
                assert_eq!(r["reason"], "missing_arg", "{}: {r}", v.name);
                assert!(
                    required.iter().any(|n| r["arg"] == json!(n)),
                    "{}: {r}",
                    v.name
                );
            }
        }
        // of another type than declared
        for (p, arg) in [
            (json!({"type": "create", "record": "x"}), "record"),
            (json!({"type": "delete", "id": 3}), "id"),
            (json!({"type": "spawn", "bundle": ""}), "bundle"),
            (
                json!({"type": "spawn", "bundle": "b", "stamp": []}),
                "stamp",
            ),
            (json!({"type": "keep", "id": "a", "name": 3}), "name"),
            (json!({"type": "rename", "id": "a", "name": 3}), "name"),
            (json!({"type": "reopen", "id": 1}), "id"),
            (json!({"type": "add_mcp", "url": "  "}), "url"),
            (
                json!({"type": "configure_mcp", "id": "a", "url": ""}),
                "url",
            ),
            (
                json!({"type": "configure_mcp", "id": "a", "url": "  "}),
                "url",
            ),
        ] {
            let r = ask(p.clone()).await;
            assert_eq!(
                why(&r),
                (Some("bad_arg".into()), Some(arg.into())),
                "{p}: {r}"
            );
        }
        // an empty required text is a wrong value
        let r = ask(json!({"type": "new_canvas", "name": ""})).await;
        assert_eq!(
            why(&r),
            (Some("bad_arg".into()), Some("name".into())),
            "{r}"
        );
        let r = ask(json!({"type": "create", "record": {}})).await;
        assert_eq!(
            why(&r),
            (
                Some("missing_arg".into()),
                Some("record.handler_module".into())
            ),
            "{r}"
        );
        // a structural field makes a different agent: refused by the declared schema
        for f in ["type", "parent_id", "guid", "agents"] {
            let r = ask(json!({"type": "create", "record": {"handler_module": "file_bridge.tools", f: "x"}})).await;
            assert_eq!(
                why(&r),
                (Some("bad_arg".into()), Some(format!("record.{f}"))),
                "{f}: {r}"
            );
        }
        for f in [
            "type",
            "id",
            "parent_id",
            "guid",
            "handler_module",
            "agents",
        ] {
            let r = ask(json!({"type": "spawn", "bundle": "b", "stamp": {f: "x"}})).await;
            assert_eq!(
                why(&r),
                (Some("bad_arg".into()), Some(format!("stamp.{f}"))),
                "spawn {f}: {r}"
            );
        }
        // the record declares `main` and no other field
        let bundle = &CanvasBundle as &dyn fantastic_kernel::Bundle;
        let fields = |v: Value| v.as_object().unwrap().clone();
        assert!(bundle
            .check_record("update_agent", &fields(json!({"main": true})))
            .is_ok());
        assert!(bundle
            .check_record("update_agent", &fields(json!({"main": "yes"})))
            .is_err());
        assert!(bundle
            .check_record("update_agent", &fields(json!({"stray": 1})))
            .is_err());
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

    /// `presets` answers the presets and what the canvas's record names, and runs nothing.
    #[tokio::test]
    async fn presets_answers_the_records_and_what_the_canvas_names() {
        let (h, dir) = host("presets").await;
        let named = cps::op(&h, "kernel", json!({"type": "update_agent", "id": "canvas_root", "sidebar_id": "left", "programs_id": "finder"})).await;
        assert!(named.result.get("error").is_none(), "{:?}", named.result);
        let me = AgentId::from("canvas_root");
        let item = fantastic_kernel::Item::new(me.clone(), json!({"type": "presets"}));
        let r = fantastic_kernel::test_support::as_agent(
            "canvas_root",
            fantastic_kernel::test_support::send_settled(&h.kernel, vec![item]),
        )
        .await
        .remove(0)
        .result;
        assert!(r.get("error").is_none(), "{r}");
        assert_eq!(r["programs"], json!("finder"), "the record's `programs_id`");
        assert_eq!(
            (
                r["sidebar"].clone(),
                r["records"]["file"]["handler_module"].clone()
            ),
            (json!("left"), json!("file_bridge.tools"))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #920: the page reads the skin and the background off the canvas it opens: the canvas's
    /// reflect carries what its record names, and a canvas naming none carries none.
    #[tokio::test]
    async fn the_canvas_reflect_names_the_skin_and_background_its_record_names() {
        let (h, dir) = host("look").await;
        let reflect = || async {
            cps::op(&h, "canvas_root", json!({"type": "reflect"}))
                .await
                .result
        };
        let r = reflect().await;
        assert!(
            r.get("skin_id").is_none() && r.get("background_id").is_none(),
            "{r}"
        );
        let named = cps::op(&h, "kernel", json!({"type": "update_agent", "id": "canvas_root", "skin_id": "look", "background_id": "backdrop"})).await;
        assert!(named.result.get("error").is_none(), "{:?}", named.result);
        let r = reflect().await;
        assert_eq!(
            (r["skin_id"].clone(), r["background_id"].clone()),
            (json!("look"), json!("backdrop")),
            "{r}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The pages records come from the canvass presets: a terminal is an exec agent with a
    /// login shell, a file view sits on the bridge the canvas's record names with its line
    /// there, and the sidebar and the finder are the ones its record names (#920).
    #[test]
    fn the_presets_name_the_pages_records_and_what_the_canvas_consumes() {
        let p = consumed(
            stock_presets().expect("presets.yaml parses"),
            &serde_json::from_value(
                json!({"sidebar_id": "left", "programs_id": "finder", "files_id": "project"}),
            )
            .expect("a record"),
        );
        assert_eq!(
            p["records"]["terminal"]["handler_module"],
            json!("exec_bridge.tools")
        );
        assert_eq!(p["records"]["terminal"]["shell"], json!("login"));
        assert_eq!(p["records"]["file"]["bridge"], json!("project"));
        assert_eq!(
            p["records"]["file"]["can"]["project"]["call"],
            json!([
                "list",
                "read",
                "watch_path",
                "unwatch_path",
                "watch",
                "read_stream"
            ])
        );
        assert_eq!(p["sidebar"], json!("left"));
        assert_eq!(
            p["programs"],
            json!("finder"),
            "the coding agents' finder, by the record's id"
        );
        assert!(p.get("file_line").is_none(), "{p:?}");
        let bare = consumed(stock_presets().expect("parses"), &Map::new());
        assert!(
            bare.get("sidebar").is_none()
                && bare.get("programs").is_none()
                && bare["records"]["file"].get("bridge").is_none(),
            "a canvas that names none consumes none: {bare:?}"
        );
    }
}
