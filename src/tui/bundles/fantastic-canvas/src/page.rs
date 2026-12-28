//! THE CANVAS'S PAGE VERBS: the page's frame controls and its `state` read,
//! each one of the canvas's own declared verbs ([`super::verbs`]), called by the page
//! directly. What a control changes on an agent goes to the kernel AS THE CANVAS, under
//! its own lines; what is the canvas's own (hide, min, max, terminal
//! renderer) is its state in the memory store ([`super::state`]).
//!
//! | verb | args | does | reply |
//! |---|---|---|---|
//! | `state` | — | read | `{canvas, display_name, cells, order, terminal_renderer}` |
//! | `move` | `id, x, y, w, h` | `update_agent {id, meta:{x,y,w,h}}` | the update's reply |
//! | `lock` | `id, on` | `update_agent {id, delete_lock}` | the update's reply |
//! | `hide` `show` `min` `max` | `id` | the cell's flags | `{id, place}` |
//! | `terminal_renderer` | `value` | `auto`, `webgl` or `dom` | `{terminal_renderer}` |

use fantastic_kernel::refusal::{BAD_ARG, NOT_FOUND};
use fantastic_kernel::{refusal, AgentId};
use futures_util::FutureExt;
use serde_json::{json, Value};

use super::follow::{self, CANVAS, FRAME};
use super::state::{self, Doc, TERMINAL_RENDERERS};
use super::{text, verbs, By};
use fantastic_host::cps::Done;
use fantastic_host::Host;

/// `id` is a cell of `me` (a live direct child), else the refusal.
fn child(host: &Host, me: &AgentId, verb: &str, id: &str) -> Result<(), Value> {
    if follow::is_child(&host.kernel, me, id) {
        Ok(())
    } else {
        Err(refusal(
            NOT_FOUND,
            text(
                "page.no_cell",
                &[
                    ("verb", verb),
                    ("id", &format!("{id:?}")),
                    ("canvas", &me.0),
                ],
            ),
        ))
    }
}

/// `move {id, x, y, w, h}`: the cell's place, sent as the canvas.
pub(crate) async fn move_cell(
    host: &Host,
    by: &By,
    me: &AgentId,
    a: verbs::Move,
    done: Done<Value>,
) {
    if let Err(r) = child(host, me, "move", &a.id) {
        return done(r).await;
    }
    let p = json!({"type": "update_agent", "id": a.id, "meta": {"x": a.x, "y": a.y, "w": a.w, "h": a.h}});
    by.own(host, "kernel", p, move |out| async move {
        done(out.result).await
    })
    .await;
}

/// `lock {id, on}`: the asker's change of the cell, judged by its lines.
pub(crate) async fn lock(host: &Host, by: &By, me: &AgentId, a: verbs::Lock, done: Done<Value>) {
    if let Err(r) = child(host, me, "lock", &a.id) {
        return done(r).await;
    }
    let lock = if a.on { json!(true) } else { Value::Null };
    let p = json!({"type": "update_agent", "id": a.id, "delete_lock": lock});
    by.asker(host, "kernel", p, move |out| async move {
        done(out.result).await
    })
    .await;
}

/// `hide` / `show` / `min` / `max {id}`.
pub(crate) async fn flag(
    host: &Host,
    by: &By,
    me: &AgentId,
    verb: &'static str,
    id: String,
    done: Done<Value>,
) {
    if let Err(r) = child(host, me, verb, &id) {
        return done(r).await;
    }
    flags(host, by, me, verb, id, done).await;
}

/// `terminal_renderer {value}`.
pub(crate) async fn terminal_renderer(
    host: &Host,
    by: &By,
    me: &AgentId,
    a: verbs::TerminalRenderer,
    done: Done<Value>,
) {
    if !TERMINAL_RENDERERS.contains(&a.value.as_str()) {
        let value = format!("{:?}", a.value);
        return done(refusal(
            BAD_ARG,
            text(
                "page.terminal_renderer",
                &[
                    ("value", &value),
                    ("values", &TERMINAL_RENDERERS.join(", ")),
                ],
            ),
        ))
        .await;
    }
    canvas_level(host, by, me, done, move |doc| {
        doc.terminal_renderer = a.value;
        json!({"terminal_renderer": doc.terminal_renderer})
    })
    .await;
}

/// `state`: the canvas as the page draws it. The document is made to hold exactly the
/// live children first ([`follow::settle`]).
pub(crate) async fn state_of(host: &Host, by: &By, me: &AgentId, done: Done<Value>) {
    let (h, by2, me2) = (host.clone(), by.clone(), me.clone());
    state::with_doc(
        host,
        by,
        me,
        Box::new(move |doc: &mut Doc| {
            let (dropped, placed) = follow::settle(&h.kernel, &me2, doc);
            let cells: Vec<Value> = doc
                .order
                .iter()
                .filter_map(|id| doc.cells.get(id).map(|p| follow::cell(&h.kernel, id, p)))
                .collect();
            let display = h
                .kernel
                .resolve_target(me2.as_str())
                .and_then(|a| {
                    a.record()
                        .meta
                        .get("display_name")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .unwrap_or_else(|| me2.0.clone());
            let reply = json!({
                "canvas": me2.0, "display_name": display, "cells": cells, "order": doc.order,
                "terminal_renderer": doc.terminal_renderer,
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

/// `hide` / `show` / `min` / `max` on cell `id`: `min` and `max`
/// toggle (and each clears the other). The page is told `frame`.
async fn flags(
    host: &Host,
    by: &By,
    me: &AgentId,
    ty: &'static str,
    id: String,
    done: Done<Value>,
) {
    let (h, by2, me2) = (host.clone(), by.clone(), me.clone());
    state::with_doc(
        host,
        by,
        me,
        Box::new(move |doc: &mut Doc| {
            let mut p = doc
                .cells
                .get(&id)
                .cloned()
                .unwrap_or_else(|| doc.place_for(None));
            match ty {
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
                _ => {}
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

/// A canvas-level change (`terminal_renderer`): `change` sets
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
