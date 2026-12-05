//! THE CANVAS'S WEB SIDE: `web_call {payload: {type, …}}`, the one way in from the page
//! (its frame controls) and from the canvas's own renderer. Every type validates its
//! own payload; an unknown type is refused (`unknown_web`). What a control changes on
//! an agent goes to the kernel AS THE CANVAS, under its own lines; what is the canvas's
//! own (hide, min, max, pin, order, background, skin, terminal renderer) is its state
//! in the memory store ([`super::state`]).
//!
//! | type | args | does | reply |
//! |---|---|---|---|
//! | `state` | — | read | `{canvas, display_name, cells, order, bg, skin, terminal_renderer}` |
//! | `renderer` | `id` | the renderer of an agent under the canvas | `{id, source}` (`null`: name only) |
//! | `move` | `id, x, y, w, h` | `update_agent {id, meta:{x,y,w,h}}` | the update's reply |
//! | `lock` | `id, on` | `update_agent {id, delete_lock}` | the update's reply |
//! | `hide` `show` `min` `max` `pin` `unpin` | `id` | the cell's flags | `{id, place}` |
//! | `order` | `ids` | the cells' order | `{order}` |
//! | `bg` | `source` | the background | `{bg}` |
//! | `skin` | `name` | the skin | `{skin}` |
//! | `terminal_renderer` | `value` | `auto`, `webgl` or `dom` | `{terminal_renderer}` |
//! | `delete` | `id` | `delete_agent {id}` | the delete's reply |
//! | `export` | `id, path` | `user export_subtree` | its reply |
//! | `import` | `import_subtree`'s args | `user import_subtree` | its reply |
//! | the canvas's verbs | their args (+ `meta` on `create`, `spawn`, `reopen`) | the verb | its reply |

use fantastic_kernel::declared::web::{unknown_web, WebPayload};
use fantastic_kernel::refusal::{BAD_ARG, NOT_FOUND};
use fantastic_kernel::{refusal, AgentId};
use futures_util::FutureExt;
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Map, Value};

use super::follow::{self, CANVAS, FRAME};
use super::state::{self, Doc, TERMINAL_RENDERERS};
use super::{verbs, BackendBundle, By};
use crate::kern::cps::Done;
use crate::kern::host::Host;

/// The canvas's own verbs the page reaches through `web_call` (their schemas still judge).
const VERB_TYPES: [&str; 10] = ["create", "spawn", "presets", "new_canvas", "add_mcp", "configure_mcp", "keep", "rename", "dialogs", "reopen"];

/// Of those, the ones whose agent the canvas places by a `meta`.
const PLACED: [&str; 3] = ["create", "spawn", "reopen"];

/// Every payload type the canvas answers.
pub const TYPES: [&str; 27] = [
    "state", "renderer", "move", "lock", "hide", "show", "min", "max", "pin", "unpin", "order", "bg", "skin",
    "terminal_renderer", "delete", "export", "import", "create", "spawn", "presets", "new_canvas", "add_mcp",
    "configure_mcp", "keep", "rename", "dialogs", "reopen",
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Id {
    id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Move {
    id: String,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Lock {
    id: String,
    on: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Order {
    ids: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BgArg {
    #[serde(default)]
    source: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Skin {
    #[serde(default)]
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TerminalRenderer {
    value: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Export {
    id: String,
    path: String,
}

/// `import`: `user`'s `import_subtree` arguments, judged here: the team goes on this
/// canvas or under it, and every port binds an agent there (upward stays closed).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Import {
    path: String,
    parent_id: String,
    #[serde(default)]
    bind: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    allow_code: Option<bool>,
    #[serde(default)]
    approve: Option<bool>,
}

/// The payload's own fields as `T`, or the refusal naming what is wrong.
fn args<T: DeserializeOwned>(ty: &str, rest: &Map<String, Value>) -> Result<T, Value> {
    serde_json::from_value(Value::Object(rest.clone())).map_err(|e| refusal(BAD_ARG, format!("web_call {ty}: {e}")))
}

/// `id` is a cell of `me` (a live direct child), else the refusal.
fn child(host: &Host, me: &AgentId, ty: &str, id: &str) -> Result<(), Value> {
    if follow::is_child(&host.kernel, me, id) {
        Ok(())
    } else {
        Err(refusal(NOT_FOUND, format!("web_call {ty}: no cell {id:?} on `{}`", me.0)))
    }
}

/// ANSWER ONE `web_call` of the canvas `me`.
pub async fn web_call(host: &Host, by: &By, me: &AgentId, payload: WebPayload, done: Done<Value>) {
    // what the page's leg asks is the canvas's own work; any other asker stays itself
    let by = &by.for_page();
    let ty = payload.r#type;
    let rest = payload.rest;
    macro_rules! take {
        ($t:ty) => {
            match args::<$t>(&ty, &rest) {
                Ok(a) => a,
                Err(r) => return done(r).await,
            }
        };
    }
    match ty.as_str() {
        "state" => {
            if !rest.is_empty() {
                return done(refusal(BAD_ARG, "web_call state: takes no argument")).await;
            }
            state_of(host, by, me, done).await;
        }
        "renderer" => {
            let a = take!(Id);
            if a.id == me.0 {
                return done(refusal(BAD_ARG, "web_call renderer: the page draws the canvas itself; ask for an agent on it")).await;
            }
            if !BackendBundle::below(host, me, &a.id) {
                return done(refusal(NOT_FOUND, format!("web_call renderer: no agent {:?} under `{}`", a.id, me.0))).await;
            }
            // a folder bundle's renderer is a file: read off the async runtime
            let (k, id) = (std::sync::Arc::clone(&host.kernel), a.id.clone());
            let source = tokio::task::spawn_blocking(move || super::renderer_of(&k, &id)).await.ok().flatten();
            done(json!({"id": a.id, "source": source})).await;
        }
        "move" => {
            let a = take!(Move);
            if let Err(r) = child(host, me, &ty, &a.id) {
                return done(r).await;
            }
            let p = json!({"type": "update_agent", "id": a.id, "meta": {"x": a.x, "y": a.y, "w": a.w, "h": a.h}});
            by.own(host, "kernel", p, move |out| async move { done(out.result).await }).await;
        }
        "lock" => {
            let a = take!(Lock);
            if let Err(r) = child(host, me, &ty, &a.id) {
                return done(r).await;
            }
            let lock = if a.on { json!(true) } else { Value::Null };
            let p = json!({"type": "update_agent", "id": a.id, "delete_lock": lock});
            by.own(host, "kernel", p, move |out| async move { done(out.result).await }).await;
        }
        "hide" | "show" | "min" | "max" | "pin" | "unpin" => {
            let a = take!(Id);
            if let Err(r) = child(host, me, &ty, &a.id) {
                return done(r).await;
            }
            flags(host, by, me, ty.clone(), a.id, done).await;
        }
        "order" => {
            let a = take!(Order);
            canvas_level(host, by, me, done, move |doc| {
                let mut order: Vec<String> = Vec::new();
                for id in a.ids.into_iter().chain(doc.order.clone()) {
                    if doc.cells.contains_key(&id) && !order.contains(&id) {
                        order.push(id);
                    }
                }
                doc.order = order;
                json!({"order": doc.order})
            })
            .await;
        }
        "bg" => {
            let a = take!(BgArg);
            canvas_level(host, by, me, done, move |doc| {
                doc.bg.source = a.source;
                json!({"bg": doc.bg})
            })
            .await;
        }
        "skin" => {
            let a = take!(Skin);
            canvas_level(host, by, me, done, move |doc| {
                doc.skin = a.name;
                json!({"skin": doc.skin})
            })
            .await;
        }
        "terminal_renderer" => {
            let a = take!(TerminalRenderer);
            if !TERMINAL_RENDERERS.contains(&a.value.as_str()) {
                return done(refusal(BAD_ARG, format!("web_call terminal_renderer: {:?} is none of {}", a.value, TERMINAL_RENDERERS.join(", ")))).await;
            }
            canvas_level(host, by, me, done, move |doc| {
                doc.terminal_renderer = a.value;
                json!({"terminal_renderer": doc.terminal_renderer})
            })
            .await;
        }
        "delete" => {
            let a = take!(Id);
            if let Err(r) = child(host, me, &ty, &a.id) {
                return done(r).await;
            }
            by.own(host, "kernel", json!({"type": "delete_agent", "id": a.id}), move |out| async move { done(out.result).await }).await;
        }
        "export" => {
            let a = take!(Export);
            if !BackendBundle::below(host, me, &a.id) {
                return done(refusal(NOT_FOUND, format!("web_call export: no agent {:?} under `{}`", a.id, me.0))).await;
            }
            let p = json!({"type": "export_subtree", "agent_id": a.id, "path": a.path});
            by.page_asker(host, crate::env::HUMAN, p, move |out| async move { done(out.result).await }).await;
        }
        "import" => {
            let a = take!(Import);
            let here = |id: &str| id == me.0 || BackendBundle::below(host, me, id);
            if !here(&a.parent_id) {
                return done(refusal(NOT_FOUND, format!("web_call import: no agent {:?} on or under `{}`", a.parent_id, me.0))).await;
            }
            if let Some((port, id)) = a.bind.iter().find(|(_, id)| !here(id)) {
                return done(refusal(NOT_FOUND, format!("web_call import: port {port:?} binds {id:?}, not on or under `{}`", me.0))).await;
            }
            let mut p = json!({"type": "import_subtree", "path": a.path, "parent_id": a.parent_id, "bind": a.bind});
            for (k, v) in [("allow_code", a.allow_code), ("approve", a.approve)] {
                if let Some(v) = v {
                    p[k] = json!(v);
                }
            }
            by.page_asker(host, crate::env::HUMAN, p, move |out| async move { done(out.result).await }).await;
        }
        t if VERB_TYPES.contains(&t) => {
            let mut p = rest;
            let meta = if PLACED.contains(&t) {
                match p.remove("meta") {
                    None | Some(Value::Null) => None,
                    Some(Value::Object(m)) => Some(m),
                    Some(_) => return done(refusal(BAD_ARG, format!("web_call {t}: `meta` is an object"))).await,
                }
            } else {
                None
            };
            p.insert("type".into(), json!(t));
            // the verb's own declaration judges the arguments, as for a direct call
            match <verbs::Call as fantastic_kernel::Parse>::parse(me.as_str(), &Value::Object(p), &[]) {
                Ok(call) => BackendBundle::run(host, by, me, call, meta, done).await,
                Err(refused) => done(refused).await,
            }
        }
        other => done(unknown_web(me.as_str(), other, &TYPES)).await,
    }
}

/// `state`: the canvas as the page draws it. The document is made to hold exactly the
/// live children first ([`follow::settle`]).
async fn state_of(host: &Host, by: &By, me: &AgentId, done: Done<Value>) {
    let (h, by2, me2) = (host.clone(), by.clone(), me.clone());
    state::with_doc(
        host,
        by,
        me,
        Box::new(move |doc: &mut Doc| {
            let (dropped, placed) = follow::settle(&h.kernel, &me2, doc);
            let cells: Vec<Value> = doc.order.iter().filter_map(|id| doc.cells.get(id).map(|p| follow::cell(&h.kernel, id, p))).collect();
            let display = h
                .kernel
                .resolve_target(me2.as_str())
                .and_then(|a| a.record().meta.get("display_name").and_then(Value::as_str).map(str::to_string))
                .unwrap_or_else(|| me2.0.clone());
            let reply = json!({
                "canvas": me2.0, "display_name": display, "cells": cells, "order": doc.order,
                "bg": doc.bg, "skin": doc.skin, "terminal_renderer": doc.terminal_renderer,
            });
            async move {
                for id in &dropped {
                    follow::emit(&h, &by2, &me2, json!({"type": follow::DROP, "id": id})).await;
                }
                for (id, p) in &placed {
                    let c = follow::cell(&h.kernel, id, p);
                    follow::emit(&h, &by2, &me2, json!({"type": FRAME, "cell": c})).await;
                }
                if !dropped.is_empty() || !placed.is_empty() {
                    state::save_quiet(&h, &by2, &me2).await;
                }
                done(reply).await;
            }
            .boxed()
        }),
    )
    .await;
}

/// `hide` / `show` / `min` / `max` / `pin` / `unpin` on cell `id`: `min` and `max`
/// toggle (and each clears the other). The page is told `frame`.
async fn flags(host: &Host, by: &By, me: &AgentId, ty: String, id: String, done: Done<Value>) {
    let (h, by2, me2) = (host.clone(), by.clone(), me.clone());
    state::with_doc(
        host,
        by,
        me,
        Box::new(move |doc: &mut Doc| {
            let mut p = doc.cells.get(&id).cloned().unwrap_or_else(|| doc.place_for(None));
            match ty.as_str() {
                "hide" => p.hidden = true,
                "show" => p.hidden = false,
                "min" => {
                    p.min = !p.min;
                    p.max = p.max && !p.min;
                }
                "max" => {
                    p.max = !p.max;
                    p.min = p.min && !p.max;
                }
                "pin" => p.pin = true,
                _ => p.pin = false,
            }
            doc.put(&id, p.clone());
            async move {
                let c = follow::cell(&h.kernel, &id, &p);
                follow::emit(&h, &by2, &me2, json!({"type": FRAME, "cell": c})).await;
                state::save_quiet(&h, &by2, &me2).await;
                done(json!({"id": id, "place": p})).await;
            }
            .boxed()
        }),
    )
    .await;
}

/// A canvas-level change (`order`, `bg`, `skin`, `terminal_renderer`): `change` sets
/// it and answers what it now is, which the page is told as `canvas`.
async fn canvas_level<F>(host: &Host, by: &By, me: &AgentId, done: Done<Value>, change: F)
where
    F: FnOnce(&mut Doc) -> Value + Send + 'static,
{
    let (h, by2, me2) = (host.clone(), by.clone(), me.clone());
    state::with_doc(
        host,
        by,
        me,
        Box::new(move |doc: &mut Doc| {
            let reply = change(doc);
            async move {
                let mut ev = reply.clone();
                ev["type"] = json!(CANVAS);
                follow::emit(&h, &by2, &me2, ev).await;
                state::save_quiet(&h, &by2, &me2).await;
                done(reply).await;
            }
            .boxed()
        }),
    )
    .await;
}
