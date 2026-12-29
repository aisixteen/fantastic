//! THE CANVAS'S STATE: one document per canvas in the project's memory store
//! (the blueprint's `memory`), under `ref: "canvas"`. The store keys
//! every row by its caller, and each canvas writes as itself, so `ref: "canvas"` is
//! ONE key PER CANVAS.
//!
//! ```json
//! {"v": 1,
//!  "cells": {"<id>": {"x", "y", "w", "h", "hidden", "min", "max"}},
//!  "order": ["<id>"],
//!  "terminal_renderer": "auto"}
//! ```
//!
//! The document is held in RAM per canvas once loaded ([`with_doc`]): every change
//! goes through it, in the order asked, and is written back with [`save`]
//! (`put_bytes`, the JSON as the body). The first change of a canvas loads it
//! (`get_bytes`; a missing ref is an empty canvas) and the changes asked meanwhile
//! wait for that load, in order.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use fantastic_kernel::{AgentId, Item, Kernel};
use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::By;
use fantastic_host::Host;

/// The ref the canvas's document is stored under (one per canvas: the store keys by caller).
pub const REF: &str = "canvas";
/// The document's media type.
pub const MEDIA: &str = "application/json";
/// The size a cell gets when its create names none.
pub const DEFAULT_W: f64 = 480.0;
pub const DEFAULT_H: f64 = 320.0;
/// The grid [`free_spot`] scans, from (PITCH, PITCH).
const PITCH: f64 = 24.0;
/// A row of [`free_spot`]'s scan wraps past this x.
const ROW_END: f64 = 2400.0;
/// THE BOUNDS OF A RECT: a coordinate is clamped to ±[`MAX_COORD`], a size to
/// [`MIN_SIZE`]..=[`MAX_SIZE`]; a value that is not a finite number is none at all.
/// Every rect read from a `meta`, a `move` or the stored document goes through them,
/// so [`free_spot`] always ends.
pub const MAX_COORD: f64 = 1_000_000.0;
pub const MAX_SIZE: f64 = 100_000.0;
pub const MIN_SIZE: f64 = 1.0;
/// The terminal renderers the page knows.
pub const TERMINAL_RENDERERS: [&str; 3] = ["auto", "webgl", "dom"];

/// One cell's place on the canvas, and its frame flags.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Place {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub hidden: bool,
    pub min: bool,
    pub max: bool,
}

impl Default for Place {
    fn default() -> Self {
        Place {
            x: 0.0,
            y: 0.0,
            w: DEFAULT_W,
            h: DEFAULT_H,
            hidden: false,
            min: false,
            max: false,
        }
    }
}

/// `v` as a coordinate ([`MAX_COORD`]); `None` when not finite.
fn coord(v: f64) -> Option<f64> {
    v.is_finite().then(|| v.clamp(-MAX_COORD, MAX_COORD))
}

/// `v` as a size ([`MIN_SIZE`]..=[`MAX_SIZE`]); `None` when not finite.
fn size(v: f64) -> Option<f64> {
    v.is_finite().then(|| v.clamp(MIN_SIZE, MAX_SIZE))
}

impl Place {
    /// This place within the bounds ([`MAX_COORD`]): a value that is not finite
    /// falls back to the default's.
    #[must_use]
    pub fn bounded(mut self) -> Place {
        self.x = coord(self.x).unwrap_or(0.0);
        self.y = coord(self.y).unwrap_or(0.0);
        self.w = size(self.w).unwrap_or(DEFAULT_W);
        self.h = size(self.h).unwrap_or(DEFAULT_H);
        self
    }

    /// Whether this rect and `(x, y, w, h)` overlap (touching edges do not).
    fn hits(&self, x: f64, y: f64, w: f64, h: f64) -> bool {
        self.x < x + w && x < self.x + self.w && self.y < y + h && y < self.y + self.h
    }
}

/// THE DOCUMENT.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Doc {
    pub v: u32,
    pub cells: BTreeMap<String, Place>,
    pub order: Vec<String>,
    pub terminal_renderer: String,
}

impl Default for Doc {
    fn default() -> Self {
        Doc {
            v: 1,
            cells: BTreeMap::new(),
            order: Vec::new(),
            terminal_renderer: "auto".into(),
        }
    }
}

impl Doc {
    /// The document from its stored bytes; bytes that are not one are an empty canvas.
    #[must_use]
    pub fn parse(bytes: &[u8]) -> Doc {
        let mut doc: Doc = serde_json::from_slice(bytes).unwrap_or_default();
        for p in doc.cells.values_mut() {
            *p = p.clone().bounded();
        }
        doc
    }

    /// The bytes [`save`] stores.
    #[must_use]
    pub fn bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).unwrap_or_default()
    }

    /// `id` placed (an entry, at the end of `order` when new).
    pub fn put(&mut self, id: &str, place: Place) {
        self.cells.insert(id.to_string(), place);
        if !self.order.iter().any(|o| o == id) {
            self.order.push(id.to_string());
        }
    }

    /// `id`'s entry dropped, and from `order`. Whether it had one.
    pub fn drop_cell(&mut self, id: &str) -> bool {
        self.order.retain(|o| o != id);
        self.cells.remove(id).is_some()
    }

    /// A new cell's place from a create's `meta`: its numeric `x`, `y`, `w`, `h`; a
    /// missing size is the default, a missing position the first free spot.
    #[must_use]
    pub fn place_for(&self, meta: Option<&serde_json::Map<String, Value>>) -> Place {
        let [x, y, w, h] = rect_of(meta);
        let (w, h) = (w.unwrap_or(DEFAULT_W), h.unwrap_or(DEFAULT_H));
        let (x, y) = match (x, y) {
            (Some(x), Some(y)) => (x, y),
            _ => free_spot(self, w, h),
        };
        Place {
            x,
            y,
            w,
            h,
            ..Place::default()
        }
    }
}

/// What a cell's `meta` says of its place: `x`, `y`, `w`, `h`, each a number. The canvas's
/// own verbs declare it; the kernel's `create_agent` and `update_agent` leave a `meta` free,
/// so it is read here by the same declaration ([`rect_of`]).
#[must_use]
pub fn place_schema() -> &'static Value {
    static SCHEMA: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
    SCHEMA.get_or_init(|| {
        serde_json::to_value(schemars::schema_for!(CellRect)).expect("a place schema")
    })
}

/// Where a cell sits, as a `meta` says it; its other keys are the caller's own.
#[derive(schemars::JsonSchema)]
#[allow(dead_code)]
pub struct CellRect {
    x: Option<f64>,
    y: Option<f64>,
    w: Option<f64>,
    h: Option<f64>,
}

/// The `x`, `y`, `w`, `h` a `meta` names (only those that are finite numbers),
/// within the bounds ([`MAX_COORD`]).
#[must_use]
pub fn rect_of(meta: Option<&serde_json::Map<String, Value>>) -> [Option<f64>; 4] {
    let meta = meta.map(|m| fantastic_kernel::typing::read_map(place_schema(), m));
    let n = |k: &str| meta.as_ref().and_then(|m| m.get(k)).and_then(Value::as_f64);
    [
        n("x").and_then(coord),
        n("y").and_then(coord),
        n("w").and_then(size),
        n("h").and_then(size),
    ]
}

/// THE FIRST FREE SPOT for a `w`×`h` rect: rows of [`PITCH`] from (PITCH, PITCH), a
/// row wrapping past x [`ROW_END`]; the first rect that overlaps no cell of `doc`
/// (hidden ones included). A full row moves down to the first grid row at or past the
/// nearest bottom of the cells across it (no spot frees before one of them ends), so
/// the scan takes at most one row per cell; past [`MAX_COORD`] it takes the first
/// column there.
#[must_use]
pub fn free_spot(doc: &Doc, w: f64, h: f64) -> (f64, f64) {
    let (w, h) = (size(w).unwrap_or(DEFAULT_W), size(h).unwrap_or(DEFAULT_H));
    let mut y = PITCH;
    while y <= MAX_COORD {
        // only the cells across this row's band can be hit
        let band: Vec<&Place> = doc
            .cells
            .values()
            .filter(|p| p.y < y + h && y < p.y + p.h)
            .collect();
        let mut x = PITCH;
        while x <= ROW_END {
            match band.iter().find(|p| p.hits(x, y, w, h)) {
                None => return (x, y),
                // past the cell it hit, on the grid
                Some(p) => x = ((p.x + p.w) / PITCH).ceil().max(x / PITCH + 1.0) * PITCH,
            }
        }
        let bottom = band.iter().map(|p| p.y + p.h).fold(f64::INFINITY, f64::min);
        y = (bottom / PITCH).ceil().max(y / PITCH + 1.0) * PITCH;
    }
    (PITCH, MAX_COORD)
}

/// A change of one canvas's document: the sync part runs on the document, and the
/// future it returns (emits, the save, the answer) runs after.
pub type Edit = Box<dyn FnOnce(&mut Doc) -> BoxFuture<'static, ()> + Send>;

/// One canvas's document in RAM: loading (the changes asked meanwhile, in order), or
/// loaded.
enum Slot {
    Loading(Vec<Edit>),
    Ready(Doc),
}

/// Every canvas's document on this kernel.
#[derive(Default)]
pub struct Docs(Mutex<HashMap<String, Slot>>);

fn docs(kernel: &Kernel) -> Arc<Docs> {
    kernel.extension::<Docs>("canvas.state")
}

/// The document of `me` as it is in RAM now (`None`: not loaded).
#[must_use]
pub fn cached(kernel: &Kernel, me: &AgentId) -> Option<Doc> {
    match docs(kernel)
        .0
        .lock()
        .expect("canvas docs poisoned")
        .get(me.as_str())
    {
        Some(Slot::Ready(d)) => Some(d.clone()),
        _ => None,
    }
}

/// Where `id` is on `me`'s canvas now: `None` when its document is not loaded, `Some(None)` when
/// the document holds no such cell.
pub(crate) fn place_now(kernel: &Kernel, me: &AgentId, id: &str) -> Option<Option<Place>> {
    match docs(kernel)
        .0
        .lock()
        .expect("canvas docs poisoned")
        .get(me.as_str())
    {
        Some(Slot::Ready(d)) => Some(d.cells.get(id).cloned()),
        _ => None,
    }
}

/// `me` is being deleted: everything it keeps in its memory store goes (this document, the
/// kept dialogs), unless the delete asked to `keep_memory`. A chat's purge is the same one:
/// the kernel's bookkeeping for the deleted agent, its own task.
pub fn purge(host: &Host, me: &AgentId) {
    if fantastic_kernel::lifecycle::keep_memory(&host.kernel, me) {
        return;
    }
    let Ok(store) = super::by::store_of(host, me) else {
        return;
    };
    let (k, me) = (Arc::clone(&host.kernel), me.clone());
    let all = json!({"type": "prune", "before_id": k.mint_id()});
    tokio::spawn(async move {
        let Some(out) = k
            .bookkeeping_for(&AgentId::from(store.as_str()), &me, all)
            .await
        else {
            return;
        };
        if let Some(e) = out.result.get("error") {
            tracing::warn!(canvas = %me, "canvas: purging its memory: {e}");
        }
    });
}

/// Drop `me`'s document from RAM (the canvas is gone or its kernel stops); the next
/// change loads it again.
pub fn forget(kernel: &Kernel, me: &AgentId) {
    docs(kernel)
        .0
        .lock()
        .expect("canvas docs poisoned")
        .remove(me.as_str());
}

/// RUN `edit` ON `me`'s DOCUMENT, after every change asked before it. Loaded: now.
/// Not yet: the load starts (or is under way) and `edit` runs when it settled.
pub async fn with_doc(host: &Host, by: &By, me: &AgentId, edit: Edit) {
    let ready = {
        let d = docs(&host.kernel);
        let mut all = d.0.lock().expect("canvas docs poisoned");
        match all.get_mut(me.as_str()) {
            Some(Slot::Ready(doc)) => Some(edit(doc)),
            Some(Slot::Loading(waiting)) => {
                waiting.push(edit);
                return;
            }
            None => {
                all.insert(me.0.clone(), Slot::Loading(vec![edit]));
                None
            }
        }
    };
    if let Some(after) = ready {
        return after.await;
    }
    let (k, me2) = (Arc::clone(&host.kernel), me.clone());
    load(
        host,
        by,
        me,
        fantastic_host::cps::done(move |loaded: Result<Doc, String>| async move {
            let afters: Vec<BoxFuture<'static, ()>> = {
                let d = docs(&k);
                let mut all = d.0.lock().expect("canvas docs poisoned");
                let waiting = match all.remove(me2.as_str()) {
                    Some(Slot::Loading(w)) => w,
                    _ => Vec::new(),
                };
                match loaded {
                    Ok(mut doc) => {
                        let afters = waiting.into_iter().map(|e| e(&mut doc)).collect();
                        all.insert(me2.0.clone(), Slot::Ready(doc));
                        afters
                    }
                    // A FAILED READ IS NOT AN EMPTY CANVAS: the changes asked meanwhile
                    // run on a scratch document (each answers), the slot stays unloaded,
                    // so no save writes over the stored row ([`save`] writes only a
                    // loaded one) and the next change reads it again.
                    Err(e) => {
                        tracing::warn!(canvas = %me2, "canvas: reading its state: {e}");
                        let mut scratch = Doc::default();
                        waiting.into_iter().map(|e| e(&mut scratch)).collect()
                    }
                }
            };
            for a in afters {
                a.await;
            }
        }),
    )
    .await;
}

/// READ `me`'s stored document (`get_bytes {ref: "canvas"}` on the memory store, as
/// `by`): no store, no row (`not_found`) or bytes that are no document is an empty
/// canvas. Any other refusal (the store not up yet, a timeout, a refused line) is the
/// error: never an empty canvas, which a save would write over the stored one.
pub async fn load(
    host: &Host,
    by: &By,
    me: &AgentId,
    done: fantastic_host::cps::Done<Result<Doc, String>>,
) {
    let Ok(store) = super::by::store_of(host, me) else {
        return done(Ok(Doc::default())).await;
    };
    let item = Item::new(
        AgentId::from(store.as_str()),
        json!({"type": "get_bytes", "ref": REF}),
    );
    by.own_item(host, item, move |out| async move {
        done(read_doc(&out.result, out.body_bytes())).await;
    })
    .await;
}

/// The document a `get_bytes` answered (`result`, its body `bytes`): see [`load`].
fn read_doc(result: &Value, bytes: Option<&[u8]>) -> Result<Doc, String> {
    match (result.get("error"), bytes) {
        (None, Some(b)) => Ok(Doc::parse(b)),
        (None, None) => Ok(Doc::default()),
        (Some(_), _)
            if result.get("reason").and_then(Value::as_str)
                == Some(fantastic_kernel::refusal::NOT_FOUND) =>
        {
            Ok(Doc::default())
        }
        (Some(e), _) => Err(e.as_str().map_or_else(|| e.to_string(), str::to_string)),
    }
}

/// WRITE `me`'s document as it is in RAM now (`put_bytes {ref: "canvas", media_type}`,
/// the JSON as the body, as `by`). Nothing loaded, or no store: nothing is written.
/// `done` gets the store's refusal, if any.
pub async fn save(
    host: &Host,
    by: &By,
    me: &AgentId,
    done: fantastic_host::cps::Done<Result<(), String>>,
) {
    if cached(&host.kernel, me).is_none() || super::by::store_of(host, me).is_err() {
        return done(Ok(())).await;
    }
    {
        let s = saves(&host.kernel);
        let mut all = s.0.lock().expect("canvas saves poisoned");
        if let Some(next) = all.get_mut(me.as_str()) {
            // a write is in flight: this one goes after it, with the document as it is then
            next.push(done);
            return;
        }
        all.insert(me.0.clone(), Vec::new());
    }
    write(host.clone(), by.clone(), me.clone(), vec![done]).await;
}

/// The saves of each canvas on this kernel: while a write is in flight, the saves asked
/// meanwhile (answered by the next write). One write at a time per canvas, so the store
/// ends at the document in RAM, never at an older one that landed late.
#[derive(Default)]
pub struct Saves(Mutex<HashMap<String, Vec<Saved>>>);

/// What a save answers when its write lands: the store's refusal, if any.
type Saved = fantastic_host::cps::Done<Result<(), String>>;

fn saves(kernel: &Kernel) -> Arc<Saves> {
    kernel.extension::<Saves>("canvas.saves")
}

/// ONE WRITE of `me`'s document as it is in RAM now; `dones` get its answer. Then the
/// saves asked meanwhile, if any, are the next write.
fn write(host: Host, by: By, me: AgentId, dones: Vec<Saved>) -> BoxFuture<'static, ()> {
    use futures_util::FutureExt;
    async move {
        let (Some(doc), Ok(store)) = (cached(&host.kernel, &me), super::by::store_of(&host, &me))
        else {
            let _ = saves(&host.kernel)
                .0
                .lock()
                .expect("canvas saves poisoned")
                .remove(me.as_str());
            for d in dones {
                d(Ok(())).await;
            }
            return;
        };
        let item = Item::new(
            AgentId::from(store.as_str()),
            json!({"type": "put_bytes", "ref": REF, "media_type": MEDIA}),
        )
        .with_binary_key("data", doc.bytes());
        let (h2, by2, me2) = (host.clone(), by.clone(), me.clone());
        by.own_item(&host, item, move |out| async move {
            let r = match out.result.get("error").and_then(Value::as_str) {
                Some(e) => Err(format!("canvas: saving its state: {e}")),
                None => Ok(()),
            };
            let next = {
                let s = saves(&h2.kernel);
                let mut all = s.0.lock().expect("canvas saves poisoned");
                match all.get_mut(me2.as_str()) {
                    Some(waiting) if !waiting.is_empty() => Some(std::mem::take(waiting)),
                    _ => {
                        all.remove(me2.as_str());
                        None
                    }
                }
            };
            if let Some(waiting) = next {
                write(h2, by2, me2, waiting).await;
            }
            for d in dones {
                d(r.clone()).await;
            }
        })
        .await;
    }
    .boxed()
}

/// [`save`], its answer let go (the document in RAM stays what the canvas shows).
pub async fn save_quiet(host: &Host, by: &By, me: &AgentId) {
    save(
        host,
        by,
        me,
        fantastic_host::cps::done(|_r: Result<(), String>| async {}),
    )
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f64, y: f64, w: f64, h: f64) -> Place {
        Place {
            x,
            y,
            w,
            h,
            ..Place::default()
        }
    }

    #[test]
    fn free_spot_never_overlaps() {
        let mut doc = Doc::default();
        // the first spot of an empty canvas
        assert_eq!(free_spot(&doc, DEFAULT_W, DEFAULT_H), (PITCH, PITCH));
        // 40 cells placed one after the other, each in a free spot: no two overlap
        for i in 0..40 {
            let (w, h) = if i % 3 == 0 {
                (DEFAULT_W, DEFAULT_H)
            } else {
                (200.0 + f64::from(i), 150.0)
            };
            let (x, y) = free_spot(&doc, w, h);
            assert!(x >= PITCH && y >= PITCH && x <= ROW_END, "{i}: ({x}, {y})");
            let p = at(x, y, w, h);
            for (id, q) in &doc.cells {
                assert!(
                    !q.hits(p.x, p.y, p.w, p.h),
                    "{i} overlaps {id}: {p:?} / {q:?}"
                );
            }
            doc.put(&format!("c{i}"), p);
        }
        // a hidden cell holds its spot too
        let mut doc = Doc::default();
        doc.put(
            "h",
            Place {
                hidden: true,
                ..at(PITCH, PITCH, 100.0, 100.0)
            },
        );
        let (x, y) = free_spot(&doc, 100.0, 100.0);
        assert!(!doc.cells["h"].hits(x, y, 100.0, 100.0), "({x}, {y})");
        // a row full to its end wraps to the next
        let mut doc = Doc::default();
        doc.put("wide", at(0.0, 0.0, ROW_END + 1000.0, 100.0));
        let (_, y) = free_spot(&doc, 50.0, 50.0);
        assert!(y >= 100.0, "{y}");
        // a cell as large as a meta can make it: the scan ends at once, below it or past the bounds
        let mut doc = Doc::default();
        let huge = doc.place_for(json!({"x": 0, "y": 0, "w": 1e300, "h": 1e300}).as_object());
        assert_eq!((huge.w, huge.h), (MAX_SIZE, MAX_SIZE));
        doc.put("huge", huge);
        let (x, y) = free_spot(&doc, DEFAULT_W, DEFAULT_H);
        assert!(
            !doc.cells["huge"].hits(x, y, DEFAULT_W, DEFAULT_H),
            "({x}, {y})"
        );
        // a meta coordinate past the bounds is clamped; a size under the minimum is the minimum
        assert_eq!(
            rect_of(json!({"x": f64::MAX, "w": 0, "h": -5}).as_object()),
            [Some(MAX_COORD), None, Some(MIN_SIZE), Some(MIN_SIZE)]
        );
    }

    #[test]
    fn only_a_missing_row_reads_as_an_empty_canvas() {
        assert_eq!(
            read_doc(&json!({"error": "no bytes", "reason": "not_found"}), None),
            Ok(Doc::default())
        );
        let mut doc = Doc::default();
        doc.put("a", at(1.0, 2.0, 3.0, 4.0));
        assert_eq!(
            read_doc(&json!({"ref": "canvas"}), Some(&doc.bytes())),
            Ok(doc)
        );
        for r in [
            json!({"error": "timed out", "reason": "timeout"}),
            json!({"error": "no line", "reason": "not_allowed"}),
        ] {
            assert!(read_doc(&r, None).is_err(), "{r}");
        }
    }

    #[test]
    fn the_document_round_trips_and_defaults_what_it_lacks() {
        let mut doc = Doc::default();
        doc.put("a", at(1.0, 2.0, 3.0, 4.0));
        doc.terminal_renderer = "dom".into();
        let back = Doc::parse(&doc.bytes());
        assert_eq!(back, doc);
        let v: Value = serde_json::from_slice(&Doc::default().bytes()).unwrap();
        assert_eq!(
            v,
            json!({"v": 1, "cells": {}, "order": [], "terminal_renderer": "auto"})
        );
        assert_eq!(Doc::parse(b"not json"), Doc::default());
        // a stored rect out of bounds comes back within them
        let big = Doc::parse(br#"{"cells": {"a": {"x": 1e300, "y": -1e300, "w": 1e300, "h": 0}}}"#)
            .cells["a"]
            .clone();
        assert_eq!(
            (big.x, big.y, big.w, big.h),
            (MAX_COORD, -MAX_COORD, MAX_SIZE, MIN_SIZE)
        );
        assert_eq!(
            Doc::parse(br#"{"cells": {"a": {"x": 5}}}"#).cells["a"],
            Place {
                x: 5.0,
                ..Place::default()
            }
        );
    }

    #[test]
    fn a_create_meta_places_the_cell_and_a_partial_one_fills_in() {
        let doc = Doc::default();
        let m = |v: Value| v.as_object().cloned();
        assert_eq!(
            doc.place_for(m(json!({"x": 10, "y": 20, "w": 30, "h": 40})).as_ref()),
            at(10.0, 20.0, 30.0, 40.0)
        );
        assert_eq!(
            doc.place_for(m(json!({"x": 10, "y": 20})).as_ref()),
            at(10.0, 20.0, DEFAULT_W, DEFAULT_H)
        );
        assert_eq!(doc.place_for(None), at(PITCH, PITCH, DEFAULT_W, DEFAULT_H));
        // a non-number is no position
        assert_eq!(
            doc.place_for(m(json!({"x": "a", "y": 1, "w": 100})).as_ref()),
            at(PITCH, PITCH, 100.0, DEFAULT_H)
        );
    }
}
