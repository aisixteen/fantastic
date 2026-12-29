//! THE CANVAS FOLLOWS ITS CHILDREN. The kernel tells a parent of its children's CRUD
//! on the parent's own inbox (`agent_created`, `agent_updated`, `agent_deleted`, each
//! carrying the call's `meta`). From its `boot` on, each canvas reads its own inbox
//! and keeps its state ([`super::state`]) in step, then says what changed on its own
//! inbox for the page (`frame`, `redraw`, `drop`).
//!
//! An event is acted on only for a real child: `agent_created` / `agent_updated` of a
//! live agent whose parent is this canvas, `agent_deleted` of an id the state holds
//! that no longer exists. Anything else on the inbox (calls, the canvas's own events,
//! a forged event) is let go.
//!
//! [`hydrate`] is the boot's check: entries with no live child are dropped, and every
//! child with no entry is placed.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use fantastic_kernel::{AgentId, Kernel};
use futures_util::FutureExt;
use serde_json::{json, Map, Value};

use super::by::to_kernel;
use super::state::{self, Doc, Place};
use super::By;
use fantastic_host::Host;

/// The events a canvas emits on its own inbox (bundle data, read by the page).
pub const FRAME: &str = "frame";
pub const REDRAW: &str = "redraw";
pub const DROP: &str = "drop";
pub const CANVAS: &str = "canvas";

/// THE COMPILED RENDERER each cell was last described with, as a hash, by agent id: a
/// bundle's renderer made from its record (a file view's, from its `path`) changes when
/// such a field does, and an update that changes it redraws the cell like a new
/// `renderer` does.
#[derive(Default)]
pub struct Drawn(Mutex<HashMap<String, u64>>);

fn drawn(kernel: &Kernel) -> Arc<Drawn> {
    kernel.extension::<Drawn>("canvas.drawn")
}

fn hash_of(src: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    src.hash(&mut h);
    h.finish()
}

/// Did `id`'s renderer appear or change since this canvas last read it? Records the new one.
/// A renderer an agent writes late (a py_agent's program, written at its first boot) is one
/// that appears: its cell is drawn again.
fn compiled_changed(kernel: &Kernel, id: &str) -> bool {
    let Some(src) = kernel.renderer_of(id) else {
        return false;
    };
    let now = hash_of(&src);
    let d = drawn(kernel);
    let mut all = d.0.lock().expect("canvas drawn poisoned");
    all.insert(id.to_string(), now) != Some(now)
}

/// Each canvas's follower on this kernel.
#[derive(Default)]
pub struct Follows(Mutex<HashMap<String, tokio::task::AbortHandle>>);

fn follows(kernel: &Kernel) -> Arc<Follows> {
    kernel.extension::<Follows>("canvas.follow")
}

/// The live direct children of `me`, in registration order.
#[must_use]
pub fn children(kernel: &Kernel, me: &AgentId) -> Vec<String> {
    kernel
        .agent_ids()
        .into_iter()
        .filter(|id| {
            kernel
                .resolve_target(id.as_str())
                .is_some_and(|a| a.parent_id.as_ref() == Some(me))
        })
        .map(|id| id.0)
        .collect()
}

/// Whether `id` is a live direct child of `me`.
#[must_use]
pub fn is_child(kernel: &Kernel, me: &AgentId, id: &str) -> bool {
    kernel
        .resolve_target(id)
        .is_some_and(|a| a.parent_id.as_ref() == Some(me))
}

/// THE CELL the page draws for child `id`: its identity, whether its bundle has a
/// renderer, its lock, and its place.
#[must_use]
pub fn cell(kernel: &Kernel, id: &str, place: &Place) -> Value {
    let rec = kernel.resolve_target(id).map(|a| a.record());
    let meta = rec.as_ref().map(|r| r.meta.clone()).unwrap_or_default();
    let hm = rec.as_ref().and_then(|r| r.handler_module.clone());
    // NO FILE IS READ HERE (this runs under the canvas's document lock): a record that
    // names its `renderer` file (a py_agent's, in its `folder`) has one; any other asks its
    // bundle, whose renderer is compiled in. The source itself is read only on
    // the kernel's `renderer` verb, off the runtime.
    let has_renderer = match meta.get("renderer") {
        Some(Value::String(f)) => !f.is_empty(),
        Some(_) => false,
        None => match kernel.renderer_of(id) {
            Some(src) => {
                drawn(kernel)
                    .0
                    .lock()
                    .expect("canvas drawn poisoned")
                    .insert(id.to_string(), hash_of(&src));
                true
            }
            None => false,
        },
    };
    let truthy = |v: Option<&Value>| match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::Null) | None => false,
        Some(_) => true,
    };
    json!({
        "id": id,
        "display_name": meta.get("display_name").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or(id),
        "handler_module": hm,
        "has_renderer": has_renderer,
        "delete_lock": truthy(meta.get("delete_lock")),
        "place": place,
    })
}

/// Emit `payload` on `me`'s own inbox, as `by`.
pub async fn emit(host: &Host, by: &By, me: &AgentId, payload: Value) {
    by.within(host.kernel.emit(me, payload)).await;
}

/// Whose turn it is to tell the page of a canvas's cells, by canvas.
#[derive(Default)]
struct Telling(Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>);

fn telling(kernel: &Kernel, me: &AgentId) -> Arc<tokio::sync::Mutex<()>> {
    let t = kernel.extension::<Telling>("canvas.telling");
    let mut all = t.0.lock().expect("canvas telling poisoned");
    Arc::clone(all.entry(me.0.clone()).or_default())
}

/// TELL THE PAGE THE CELL `id` AS IT IS NOW, one telling at a time: changes are made in the
/// order asked, and what is told of them may come in another, so a telling carries no change of
/// its own but the document's place, and the last one told is the cell as it stands. `asked` is
/// told where no document is loaded (its read failed); a cell gone since is not told.
pub(crate) async fn tell_frame(host: &Host, by: &By, me: &AgentId, id: &str, asked: &Place) {
    let turn = telling(&host.kernel, me);
    let _mine = turn.lock().await;
    let place = match state::place_now(&host.kernel, me, id) {
        Some(Some(p)) => p,
        Some(None) => return,
        None => asked.clone(),
    };
    let c = cell(&host.kernel, id, &place);
    emit(host, by, me, json!({"type": FRAME, "cell": c})).await;
}

/// Tell the page the cell `id` is gone; one made again under the same id since is told after it.
pub(crate) async fn tell_drop(host: &Host, by: &By, me: &AgentId, id: &str) {
    let turn = telling(&host.kernel, me);
    let _mine = turn.lock().await;
    emit(host, by, me, json!({"type": DROP, "id": id})).await;
    if let Some(Some(p)) = state::place_now(&host.kernel, me, id) {
        let c = cell(&host.kernel, id, &p);
        emit(host, by, me, json!({"type": FRAME, "cell": c})).await;
    }
}

/// Tell the page the canvas's own setting as it is now ([`tell_frame`]'s rule); `asked` is told
/// where no document is loaded.
pub(crate) async fn tell_canvas(host: &Host, by: &By, me: &AgentId, asked: &Value) {
    let turn = telling(&host.kernel, me);
    let _mine = turn.lock().await;
    let mut ev = match state::cached(&host.kernel, me) {
        Some(doc) => json!({"terminal_renderer": doc.terminal_renderer}),
        None => asked.clone(),
    };
    ev["type"] = json!(CANVAS);
    emit(host, by, me, ev).await;
}

/// START FOLLOWING `me`'s inbox (its boot). A second start is a no-op. The reader
/// runs as the canvas (the identity of the boot that starts it).
pub fn start(host: &Host, me: &AgentId) {
    let f = follows(&host.kernel);
    let mut all = f.0.lock().expect("canvas follows poisoned");
    if all.contains_key(me.as_str()) {
        return;
    }
    let mut rx = host.kernel.ensure_inbox(me);
    let (h, me2) = (host.clone(), me.clone());
    let task = fantastic_kernel::spawn_inherit(async move {
        let by = By::here();
        while let Some(item) = rx.recv().await {
            react(&h, &by, &me2, (*item.payload).clone()).await;
        }
    });
    all.insert(me.0.clone(), task.abort_handle());
}

/// Stop following (the canvas is deleted, or its kernel stops); its document leaves RAM.
pub fn stop(kernel: &Kernel, me: &AgentId) {
    if let Some(t) = follows(kernel)
        .0
        .lock()
        .expect("canvas follows poisoned")
        .remove(me.as_str())
    {
        t.abort();
    }
    state::forget(kernel, me);
}

/// The bundle of a view group (`fantastic-view-group`): picked by its bundle name.
const VIEW_GROUP: &str = "view_group.tools";

/// Whether `id` is a view group whose `layout` names fewer than two members.
fn lone_group(kernel: &Kernel, id: &str) -> bool {
    let Some(rec) = kernel.resolve_target(id).map(|a| a.record()) else {
        return false;
    };
    if rec.handler_module.as_deref() != Some(VIEW_GROUP) {
        return false;
    }
    fn leaves(node: &Value, n: &mut usize) {
        match node.get("items").and_then(Value::as_array) {
            Some(items) => items.iter().for_each(|i| leaves(i, n)),
            None if node.get("id").and_then(Value::as_str).is_some() => *n += 1,
            None => {}
        }
    }
    let mut n = 0;
    if let Some(layout) = rec.meta.get("layout") {
        leaves(layout, &mut n);
    }
    n < 2
}

/// One item from the canvas's inbox: a child's CRUD acted on, the rest let go.
pub async fn react(host: &Host, by: &By, me: &AgentId, payload: Value) {
    let ty = payload.get("type").and_then(Value::as_str).unwrap_or("");
    let Some(id) = payload
        .get("id")
        .and_then(Value::as_str)
        .map(str::to_string)
    else {
        return;
    };
    let meta = payload.get("meta").and_then(Value::as_object).cloned();
    match ty {
        "agent_created" if is_child(&host.kernel, me, &id) => created(host, by, me, id, meta).await,
        "agent_updated" if is_child(&host.kernel, me, &id) => {
            let changed: Vec<String> = payload
                .get("changed")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|c| c.as_str().map(str::to_string))
                .collect();
            let lone = lone_group(&host.kernel, &id);
            updated(host, by, me, id.clone(), changed, meta).await;
            if lone {
                // a group left with fewer than two members is no group: the canvas, its parent,
                // deletes it (an agent cannot delete itself), and its member's cell comes back
                to_kernel(
                    host,
                    by,
                    json!({"type": "delete_agent", "id": id}),
                    |_| async {},
                )
                .await;
            }
        }
        "agent_deleted" if !host.kernel.exists(&id) => deleted(host, by, me, id).await,
        _ => {}
    }
}

/// A child came: placed where its `meta` says, else in free space at the default size.
async fn created(host: &Host, by: &By, me: &AgentId, id: String, meta: Option<Map<String, Value>>) {
    let (h, by2, me2) = (host.clone(), by.clone(), me.clone());
    state::with_doc(
        host,
        by,
        me,
        Box::new(move |doc: &mut Doc| {
            let place = match (doc.cells.get(&id), meta.as_ref()) {
                // placed already (the boot's check got there first): only a `meta` moves it
                (Some(p), Some(m)) => moved(p, m),
                (Some(p), None) => p.clone(),
                (None, m) => doc.place_for(m),
            };
            doc.put(&id, place.clone());
            async move {
                tell_frame(&h, &by2, &me2, &id, &place).await;
                state::save_quiet(&h, &by2, &me2).await;
            }
            .boxed()
        }),
    )
    .await;
}

/// `p` with the numbers `meta` names for `x`, `y`, `w`, `h`.
fn moved(p: &Place, meta: &Map<String, Value>) -> Place {
    let [x, y, w, h] = state::rect_of(Some(meta));
    Place {
        x: x.unwrap_or(p.x),
        y: y.unwrap_or(p.y),
        w: w.unwrap_or(p.w),
        h: h.unwrap_or(p.h),
        ..p.clone()
    }
}

/// A child changed: a `meta` with a rect moves or resizes it; a new renderer redraws
/// it; a rename or a lock change redraws its frame.
async fn updated(
    host: &Host,
    by: &By,
    me: &AgentId,
    id: String,
    changed: Vec<String>,
    meta: Option<Map<String, Value>>,
) {
    let (h, by2, me2) = (host.clone(), by.clone(), me.clone());
    state::with_doc(
        host,
        by,
        me,
        Box::new(move |doc: &mut Doc| {
            let had = doc.cells.get(&id).cloned();
            let place = match (&had, meta.as_ref()) {
                (Some(p), Some(m)) => moved(p, m),
                (Some(p), None) => p.clone(),
                (None, m) => doc.place_for(m),
            };
            let replaced = had.as_ref() != Some(&place);
            if replaced {
                doc.put(&id, place.clone());
            }
            let frame = replaced
                || changed
                    .iter()
                    .any(|c| c == "display_name" || c == "delete_lock");
            // a renderer named anew, or a compiled one its record's fields changed (a
            // py_agent's renderer is a file: read off the async runtime, and never
            // under the state lock)
            let named = changed.iter().any(|c| c == "renderer");
            let check = !named && !changed.is_empty();
            async move {
                if frame {
                    tell_frame(&h, &by2, &me2, &id, &place).await;
                }
                let redraw = named
                    || (check && {
                        let (k, i) = (Arc::clone(&h.kernel), id.clone());
                        tokio::task::spawn_blocking(move || compiled_changed(&k, &i))
                            .await
                            .unwrap_or(false)
                    });
                if redraw {
                    emit(&h, &by2, &me2, json!({"type": REDRAW, "id": id})).await;
                }
                if replaced {
                    state::save_quiet(&h, &by2, &me2).await;
                }
            }
            .boxed()
        }),
    )
    .await;
}

/// A child is gone: its entry is dropped and the page drops its frame.
async fn deleted(host: &Host, by: &By, me: &AgentId, id: String) {
    let (h, by2, me2) = (host.clone(), by.clone(), me.clone());
    state::with_doc(
        host,
        by,
        me,
        Box::new(move |doc: &mut Doc| {
            let had = doc.drop_cell(&id);
            drawn(&h.kernel)
                .0
                .lock()
                .expect("canvas drawn poisoned")
                .remove(&id);
            async move {
                if had {
                    tell_drop(&h, &by2, &me2, &id).await;
                    state::save_quiet(&h, &by2, &me2).await;
                }
            }
            .boxed()
        }),
    )
    .await;
}

/// THE BOOT'S CHECK (hydrate): entries whose agent is no live child are dropped (the
/// page told `drop`), every child with no entry is placed in free space (the page told
/// `frame`), `order` holds exactly the cells; saved when anything changed.
pub async fn hydrate(host: &Host, by: &By, me: &AgentId) {
    let (h, by2, me2) = (host.clone(), by.clone(), me.clone());
    state::with_doc(
        host,
        by,
        me,
        Box::new(move |doc: &mut Doc| {
            let (dropped, placed) = settle(&h.kernel, &me2, doc);
            async move {
                for id in &dropped {
                    tell_drop(&h, &by2, &me2, id).await;
                }
                for (id, place) in &placed {
                    tell_frame(&h, &by2, &me2, id, place).await;
                }
                if !dropped.is_empty() || !placed.is_empty() {
                    state::save_quiet(&h, &by2, &me2).await;
                }
            }
            .boxed()
        }),
    )
    .await;
}

/// The document made to hold exactly `me`'s live children: the ids dropped, and the
/// children placed (with their place).
pub fn settle(kernel: &Kernel, me: &AgentId, doc: &mut Doc) -> (Vec<String>, Vec<(String, Place)>) {
    let live = children(kernel, me);
    let dropped: Vec<String> = doc
        .cells
        .keys()
        .filter(|id| !live.contains(id))
        .cloned()
        .collect();
    for id in &dropped {
        doc.drop_cell(id);
    }
    doc.order
        .retain(|o| doc.cells.contains_key(o) || live.contains(o));
    let mut placed = Vec::new();
    for id in live {
        if !doc.cells.contains_key(&id) {
            let p = doc.place_for(None);
            doc.put(&id, p.clone());
            placed.push((id, p));
        }
    }
    (dropped, placed)
}
