//! The canvas on a real kernel: its state in the memory store (a real sqlite store), its
//! reactions to its children's CRUD, its boot check, and its web side.

use std::path::PathBuf;
use std::time::Duration;

use fantastic_kernel::inbox::InboxReceiver;
use fantastic_kernel::{Agent, Item};

use super::state::{Doc, Place, DEFAULT_H, DEFAULT_W};
use super::*;

/// A bundle whose agents have a renderer.
struct Painted;

/// A bundle whose agents have none.
struct Plain;

fantastic_kernel::stand_in_verbs!(cell_verbs { Ping "ping" {} });

const PAINTED_SOURCE: &str =
    "export function mount(ctx) { ctx.body.textContent = 'hi'; return () => {}; }";

#[async_trait]
impl Handler for Painted {
    type Call = cell_verbs::Call;
    fn name(&self) -> &str {
        "painted.tools"
    }
    fn man(&self) -> &'static str {
        "A test stand-in with a renderer."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        cell_verbs::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    fn renderer(&self, _record: &Map<String, Value>) -> Option<String> {
        Some(PAINTED_SOURCE.to_string())
    }
    async fn handle(
        &self,
        _id: &AgentId,
        _call: Self::Call,
        _k: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        Ok(Some(json!({"pong": true})))
    }
}

/// A bundle whose renderer is the record's `view`, when it has one: an agent that writes
/// its view late.
struct Late;

#[async_trait]
impl Handler for Late {
    type Call = cell_verbs::Call;
    fn name(&self) -> &str {
        "late.tools"
    }
    fn man(&self) -> &'static str {
        "A test agent that writes its view late."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        cell_verbs::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    fn renderer(&self, record: &Map<String, Value>) -> Option<String> {
        record
            .get("view")
            .and_then(Value::as_str)
            .map(str::to_string)
    }
    async fn handle(
        &self,
        _id: &AgentId,
        _call: Self::Call,
        _k: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        Ok(Some(json!({"pong": true})))
    }
}

#[async_trait]
impl Handler for Plain {
    type Call = cell_verbs::Call;
    fn name(&self) -> &str {
        "plain.tools"
    }
    fn man(&self) -> &'static str {
        "A test stand-in with no renderer."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        cell_verbs::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    async fn handle(
        &self,
        _id: &AgentId,
        _call: Self::Call,
        _k: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        Ok(Some(json!({"pong": true})))
    }
}

const MAIN: &str = "canvas_root";
const OTHER: &str = "canvas_b";

/// root `kernel` (with a guid: the store keys by it) ─ user {memory (sqlite), canvas_root,
/// canvas_b}, as the blueprint has them, each canvas holding the lines a canvas holds
/// in the blueprint ([`lines`]).
fn lines(node: &str) -> Value {
    json!({
        node: {"create": {"who": ["*"], "what": "*"}},
        "memory": {"call": ["append", "read", "copy", "put_bytes", "get_bytes"]},
        // an agent outside the canvas that its page may draw (the sidebar's lists, #904)
        "side": {"call": ["reflect"]},
    })
}

async fn world(name: &str) -> (Host, PathBuf) {
    let dir = std::env::temp_dir().join(format!("fc-canvas-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join(".fantastic")).unwrap();
    let mut kernel = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
        state_dir: dir.join(".fantastic"),
        work_dir: dir.clone(),
    });
    kernel.bundles.register(
        fantastic_core::HANDLER_MODULE,
        fantastic_core::KernelStateBundle::default(),
    );
    kernel.bundles.register(HANDLER_MODULE, CanvasBundle);
    kernel.bundles.register(
        fantastic_sqlite_store::HANDLER_MODULE,
        fantastic_sqlite_store::SqliteStoreBundle,
    );
    kernel
        .bundles
        .register(fantastic_user::HANDLER_MODULE, fantastic_user::UserBundle);
    kernel.bundles.register("painted.tools", Painted);
    kernel.bundles.register("late.tools", Late);
    kernel.bundles.register("plain.tools", Plain);
    // a stand-in under the view group's bundle name: the canvas reads only its `layout`
    kernel.bundles.register("view_group.tools", Plain);
    kernel.bundles.register("keyer.tools", Keyer);
    let kernel = Arc::new(kernel);
    // the ids the canvas reads off the root (#1125), as the blueprint seeds them
    let mut meta = fantastic_setup::testing::root_ids();
    meta.insert("guid".into(), json!("g0"));
    let root = Agent::new(
        AgentId::from("kernel"),
        Some(fantastic_core::HANDLER_MODULE.to_string()),
        None,
        meta,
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
        json!({"parent_id": "kernel", "id": fantastic_setup::testing::PERSON, "handler_module": fantastic_user::HANDLER_MODULE}),
        json!({"parent_id": fantastic_setup::testing::PERSON, "id": "memory", "handler_module": fantastic_sqlite_store::HANDLER_MODULE, "path": "@state/memory.db"}),
        json!({"parent_id": fantastic_setup::testing::PERSON, "id": MAIN, "handler_module": HANDLER_MODULE, "main": true, "can": lines(MAIN),
               "memory_store_id": "memory", "person_id": fantastic_setup::testing::PERSON}),
        json!({"parent_id": fantastic_setup::testing::PERSON, "id": OTHER, "handler_module": HANDLER_MODULE, "can": lines(OTHER),
               "memory_store_id": "memory", "person_id": fantastic_setup::testing::PERSON}),
    ] {
        let mut p = spec.as_object().unwrap().clone();
        p.insert("type".into(), json!("create_agent"));
        let out = cps::op(&h, "kernel", Value::Object(p)).await;
        assert!(out.result.get("error").is_none(), "{:?}", out.result);
    }
    // both canvases loaded their (empty) state
    for c in [MAIN, OTHER] {
        until(&format!("{c} loaded"), || {
            state::cached(&h.kernel, &AgentId::from(c))
        })
        .await;
    }
    (h, dir)
}

/// `f` until it answers, polled; a hang guard fails the test.
async fn until<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    for _ in 0..1000 {
        if let Some(v) = f() {
            return v;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("never: {what}");
}

/// The place `id` has in `canvas`'s state in RAM.
fn place(h: &Host, canvas: &str, id: &str) -> Option<Place> {
    state::cached(&h.kernel, &AgentId::from(canvas)).and_then(|d| d.cells.get(id).cloned())
}

/// One call as the operator.
async fn op(h: &Host, target: &str, payload: Value) -> Value {
    cps::op(h, target, payload).await.result
}

/// A child of `canvas` made as the operator, with `extra` fields (and a `meta`).
async fn make(h: &Host, canvas: &str, id: &str, hm: &str, extra: Value) -> Value {
    let mut p =
        json!({"type": "create_agent", "parent_id": canvas, "id": id, "handler_module": hm});
    p.as_object_mut()
        .unwrap()
        .extend(extra.as_object().cloned().unwrap_or_default());
    op(h, "kernel", p).await
}

/// What the page does: a call of the canvas's own verb, sent AS the canvas.
async fn web(h: &Host, canvas: &str, payload: Value) -> Value {
    let item = Item::new(AgentId::from(canvas), payload);
    fantastic_kernel::test_support::as_agent(
        canvas,
        fantastic_kernel::test_support::settled(&h.kernel, vec![item]),
    )
    .await
    .remove(0)
    .result
}

/// A reader of what `canvas` says on its own inbox.
async fn watcher(h: &Host, canvas: &str) -> InboxReceiver {
    let reader = AgentId::from(format!("w_{canvas}"));
    let rx = h.kernel.ensure_inbox(&reader);
    let r =
        fantastic_kernel::send::as_operator(h.kernel.watch(&AgentId::from(canvas), reader)).await;
    assert!(r.is_none(), "{r:?}");
    rx
}

/// The next event of type `ty` (one of the canvas's own) on `rx`.
async fn next(rx: &mut InboxReceiver, ty: &str) -> Value {
    next_where(rx, ty, |_| true).await
}

/// The next event of type `ty` on `rx` that `f` holds of (an earlier one of the same
/// type, still in flight when the reader came, is passed over).
async fn next_where(rx: &mut InboxReceiver, ty: &str, f: impl Fn(&Value) -> bool) -> Value {
    loop {
        let item = tokio::time::timeout(Duration::from_secs(10), rx.recv())
            .await
            .expect("the canvas said it")
            .expect("its inbox is open");
        if item.payload["type"] == ty && f(&item.payload) {
            return (*item.payload).clone();
        }
    }
}

/// The document `canvas` has stored (`get_bytes` as the canvas); `None`: none stored.
async fn stored(h: &Host, canvas: &str) -> Option<Doc> {
    let item = Item::new(
        AgentId::from("memory"),
        json!({"type": "get_bytes", "ref": state::REF}),
    );
    let out = fantastic_kernel::test_support::as_agent(
        canvas,
        fantastic_kernel::test_support::settled(&h.kernel, vec![item]),
    )
    .await
    .remove(0);
    out.body_bytes()
        .filter(|_| out.result.get("error").is_none())
        .map(Doc::parse)
}

/// `stored` until `f` holds of it.
async fn stored_until(h: &Host, canvas: &str, what: &str, f: impl Fn(&Doc) -> bool) -> Doc {
    for _ in 0..500 {
        if let Some(d) = stored(h, canvas).await.filter(|d| f(d)) {
            return d;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("never stored: {what}");
}

fn rect(p: &Place) -> (f64, f64, f64, f64) {
    (p.x, p.y, p.w, p.h)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_child_created_with_meta_is_placed_there() {
    let (h, dir) = world("meta").await;
    let mut rx = watcher(&h, MAIN).await;
    let r = make(
        &h,
        MAIN,
        "p1",
        "plain.tools",
        json!({"meta": {"x": 10, "y": 20, "w": 300, "h": 200}}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
    let p = until("p1 placed", || place(&h, MAIN, "p1")).await;
    assert_eq!(rect(&p), (10.0, 20.0, 300.0, 200.0));
    let ev = next(&mut rx, follow::FRAME).await;
    assert_eq!(ev["cell"]["id"], "p1", "{ev}");
    assert_eq!(ev["cell"]["place"]["x"], json!(10.0), "{ev}");
    assert_eq!(ev["cell"]["has_renderer"], false, "{ev}");
    // `meta` is the parent's to read: never on the record
    assert!(create_tests::record_of(&h, "p1").get("meta").is_none());
    stored_until(&h, MAIN, "p1", |d| d.cells.contains_key("p1")).await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_child_created_without_meta_lands_in_free_space_at_the_default_size() {
    let (h, dir) = world("free").await;
    make(&h, MAIN, "a1", "plain.tools", json!({})).await;
    let a = until("a1 placed", || place(&h, MAIN, "a1")).await;
    assert_eq!(rect(&a), (24.0, 24.0, DEFAULT_W, DEFAULT_H));
    make(&h, MAIN, "a2", "plain.tools", json!({})).await;
    let b = until("a2 placed", || place(&h, MAIN, "a2")).await;
    assert_eq!((b.w, b.h), (DEFAULT_W, DEFAULT_H));
    let overlap = a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;
    assert!(!overlap, "{a:?} / {b:?}");
    assert_eq!(
        state::cached(&h.kernel, &AgentId::from(MAIN))
            .unwrap()
            .order,
        vec!["a1", "a2"]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn update_with_meta_moves_the_entry_and_emits_frame() {
    let (h, dir) = world("move").await;
    make(
        &h,
        MAIN,
        "m1",
        "plain.tools",
        json!({"meta": {"x": 0, "y": 0, "w": 100, "h": 100}}),
    )
    .await;
    until("m1 placed", || place(&h, MAIN, "m1")).await;
    let mut rx = watcher(&h, MAIN).await;
    let r = op(
        &h,
        "kernel",
        json!({"type": "update_agent", "id": "m1", "meta": {"x": 50, "y": 60}}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
    let p = until("m1 moved", || place(&h, MAIN, "m1").filter(|p| p.x == 50.0)).await;
    assert_eq!(
        rect(&p),
        (50.0, 60.0, 100.0, 100.0),
        "a size it did not name is kept"
    );
    let ev = next_where(&mut rx, follow::FRAME, |e| {
        e["cell"]["place"]["x"] == json!(50.0)
    })
    .await;
    assert_eq!(
        (ev["cell"]["id"].clone(), ev["cell"]["place"]["y"].clone()),
        (json!("m1"), json!(60.0)),
        "{ev}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn changed_renderer_emits_redraw() {
    let (h, dir) = world("redraw").await;
    make(&h, MAIN, "r1", "painted.tools", json!({"renderer": "a.js"})).await;
    until("r1 placed", || place(&h, MAIN, "r1")).await;
    let mut rx = watcher(&h, MAIN).await;
    let r = op(
        &h,
        "kernel",
        json!({"type": "update_agent", "id": "r1", "renderer": "b.js"}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
    assert_eq!(
        next(&mut rx, follow::REDRAW).await,
        json!({"type": "redraw", "id": "r1"})
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A renderer that appears after the cell was drawn redraws it, and so does one that changes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_renderer_written_late_redraws_its_cell() {
    let (h, dir) = world("late").await;
    make(&h, MAIN, "l1", "late.tools", json!({})).await;
    until("l1 placed", || place(&h, MAIN, "l1")).await;
    let mut rx = watcher(&h, MAIN).await;
    let r = op(
        &h,
        "kernel",
        json!({"type": "update_agent", "id": "l1", "view": "export function mount(ctx) {}"}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
    assert_eq!(
        next(&mut rx, follow::REDRAW).await,
        json!({"type": "redraw", "id": "l1"}),
        "it appeared"
    );
    let r = op(&h, "kernel", json!({"type": "update_agent", "id": "l1", "view": "export function mount(ctx) { ctx.fit(); }"})).await;
    assert!(r.get("error").is_none(), "{r}");
    assert_eq!(
        next(&mut rx, follow::REDRAW).await,
        json!({"type": "redraw", "id": "l1"}),
        "it changed"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deleted_child_drops_its_entry_and_emits_drop() {
    let (h, dir) = world("delete").await;
    make(&h, MAIN, "d1", "plain.tools", json!({})).await;
    until("d1 placed", || place(&h, MAIN, "d1")).await;
    let mut rx = watcher(&h, MAIN).await;
    let r = op(&h, "kernel", json!({"type": "delete_agent", "id": "d1"})).await;
    assert!(r.get("error").is_none(), "{r}");
    assert_eq!(
        next(&mut rx, follow::DROP).await,
        json!({"type": "drop", "id": "d1"})
    );
    let doc = state::cached(&h.kernel, &AgentId::from(MAIN)).unwrap();
    assert!(
        !doc.cells.contains_key("d1") && !doc.order.contains(&"d1".to_string()),
        "{doc:?}"
    );
    stored_until(&h, MAIN, "d1 dropped", |d| !d.cells.contains_key("d1")).await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn boot_drops_orphans_and_places_the_unplaced() {
    let (h, dir) = world("boot").await;
    let me = AgentId::from(MAIN);
    // the canvas as a restart finds it: nothing in RAM, a stored entry with no agent, and a
    // child that has no entry
    follow::stop(&h.kernel, &me);
    let mut ghosted = Doc::default();
    ghosted.put("ghost", Place::default());
    let put = Item::new(
        AgentId::from("memory"),
        json!({"type": "put_bytes", "ref": state::REF, "media_type": state::MEDIA}),
    )
    .with_binary_key("data", ghosted.bytes());
    let r = fantastic_kernel::test_support::as_agent(
        MAIN,
        fantastic_kernel::test_support::settled(&h.kernel, vec![put]),
    )
    .await
    .remove(0)
    .result;
    assert!(r.get("error").is_none(), "{r}");
    fantastic_kernel::test_support::register(
        &h.kernel,
        Agent::new(
            AgentId::from("kid"),
            Some("plain.tools".into()),
            Some(me.clone()),
            Map::new(),
            dir.join(".fantastic"),
            false,
        ),
    );
    let mut rx = watcher(&h, MAIN).await;
    assert_eq!(
        op(&h, MAIN, json!({"type": "boot"})).await,
        json!({"following": true})
    );
    assert_eq!(
        next(&mut rx, follow::DROP).await,
        json!({"type": "drop", "id": "ghost"})
    );
    let doc = until("kid placed", || {
        state::cached(&h.kernel, &me).filter(|d| d.cells.contains_key("kid"))
    })
    .await;
    assert!(!doc.cells.contains_key("ghost"), "{doc:?}");
    assert_eq!(doc.order, vec!["kid"]);
    stored_until(&h, MAIN, "the check saved", |d| {
        d.cells.contains_key("kid") && !d.cells.contains_key("ghost")
    })
    .await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_forged_agent_created_for_a_non_child_is_ignored() {
    let (h, dir) = world("forged").await;
    // a live agent that is no child of the canvas, and an id that is no agent at all
    make(&h, OTHER, "elsewhere", "plain.tools", json!({})).await;
    let me = AgentId::from(MAIN);
    for id in ["elsewhere", "nobody"] {
        let ev = json!({"type": "agent_created", "id": id, "agent": {"id": id}, "meta": {"x": 1, "y": 1, "w": 1, "h": 1}});
        fantastic_kernel::send::as_operator(h.kernel.emit(&me, ev)).await;
    }
    // a forged update moves nothing either
    fantastic_kernel::send::as_operator(h.kernel.emit(&me, json!({"type": "agent_updated", "id": "elsewhere", "changed": [], "meta": {"x": 9, "y": 9}}))).await;
    // a real child after them: when it is placed, the forged ones were read before it
    make(&h, MAIN, "real", "plain.tools", json!({})).await;
    until("real placed", || place(&h, MAIN, "real")).await;
    let doc = state::cached(&h.kernel, &me).unwrap();
    assert_eq!(
        doc.cells.keys().collect::<Vec<_>>(),
        vec!["real"],
        "{doc:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn move_goes_through_update_agent_meta() {
    let (h, dir) = world("web-move").await;
    make(&h, MAIN, "w1", "plain.tools", json!({})).await;
    until("w1 placed", || place(&h, MAIN, "w1")).await;
    let r = web(
        &h,
        MAIN,
        json!({"type": "move", "id": "w1", "x": 300, "y": 400, "w": 200, "h": 100}),
    )
    .await;
    assert_eq!(r["updated"], true, "{r}");
    let p = until("w1 moved", || {
        place(&h, MAIN, "w1").filter(|p| p.x == 300.0)
    })
    .await;
    assert_eq!(rect(&p), (300.0, 400.0, 200.0, 100.0));
    // the record is not written: the move is the canvas's
    assert!(create_tests::record_of(&h, "w1").get("meta").is_none());
    assert!(create_tests::record_of(&h, "w1").get("x").is_none());
    // only a cell of this canvas
    let r = web(
        &h,
        MAIN,
        json!({"type": "move", "id": OTHER, "x": 0, "y": 0, "w": 1, "h": 1}),
    )
    .await;
    assert_eq!(r["reason"], "not_found", "{r}");
    let r = web(
        &h,
        MAIN,
        json!({"type": "move", "id": "w1", "x": "a", "y": 0, "w": 1, "h": 1}),
    )
    .await;
    assert_eq!(r["reason"], "bad_arg", "{r}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lock_sets_and_clears_delete_lock() {
    let (h, dir) = world("web-lock").await;
    make(&h, MAIN, "l1", "plain.tools", json!({})).await;
    until("l1 placed", || place(&h, MAIN, "l1")).await;
    let mut rx = watcher(&h, MAIN).await;
    let r = web(&h, MAIN, json!({"type": "lock", "id": "l1", "on": true})).await;
    assert!(r.get("error").is_none(), "{r}");
    assert_eq!(
        create_tests::record_of(&h, "l1")["delete_lock"],
        json!(true)
    );
    let ev = next_where(&mut rx, follow::FRAME, |e| e["cell"]["delete_lock"] == true).await;
    assert_eq!(ev["cell"]["id"], "l1", "{ev}");
    // locked: the delete is refused
    let r = web(&h, MAIN, json!({"type": "delete", "id": "l1"})).await;
    assert!(r.get("error").is_some(), "{r}");
    assert!(h.kernel.exists("l1"));
    let r = web(&h, MAIN, json!({"type": "lock", "id": "l1", "on": false})).await;
    assert!(r.get("error").is_none(), "{r}");
    assert!(create_tests::record_of(&h, "l1")
        .get("delete_lock")
        .is_none_or(Value::is_null));
    // unlocked: deleted, and its frame dropped
    let r = web(&h, MAIN, json!({"type": "delete", "id": "l1"})).await;
    assert!(r.get("error").is_none(), "{r}");
    assert!(!h.kernel.exists("l1"));
    assert_eq!(
        next(&mut rx, follow::DROP).await,
        json!({"type": "drop", "id": "l1"})
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hide_min_max_bg_persist_in_memory() {
    let (h, dir) = world("web-flags").await;
    for id in ["f1", "f2"] {
        make(&h, MAIN, id, "plain.tools", json!({})).await;
        until("placed", || place(&h, MAIN, id)).await;
    }
    let r = web(&h, MAIN, json!({"type": "hide", "id": "f1"})).await;
    assert_eq!(r["place"]["hidden"], true, "{r}");
    let r = web(&h, MAIN, json!({"type": "min", "id": "f1"})).await;
    assert_eq!(
        (r["place"]["min"].clone(), r["place"]["max"].clone()),
        (json!(true), json!(false)),
        "{r}"
    );
    // max clears min; max again toggles it off
    let r = web(&h, MAIN, json!({"type": "max", "id": "f1"})).await;
    assert_eq!(
        (r["place"]["min"].clone(), r["place"]["max"].clone()),
        (json!(false), json!(true)),
        "{r}"
    );
    let r = web(&h, MAIN, json!({"type": "bg", "source": "void main() {}"})).await;
    assert_eq!(r, json!({"bg": {"source": "void main() {}"}}));
    let r = web(&h, MAIN, json!({"type": "skin", "name": "paper"})).await;
    assert_eq!(r, json!({"skin": "paper"}));
    let r = web(
        &h,
        MAIN,
        json!({"type": "terminal_renderer", "value": "dom"}),
    )
    .await;
    assert_eq!(r, json!({"terminal_renderer": "dom"}));
    let r = web(
        &h,
        MAIN,
        json!({"type": "terminal_renderer", "value": "canvas"}),
    )
    .await;
    assert_eq!(r["reason"], "bad_arg", "{r}");
    // all of it in the memory store, under this canvas's own key
    let d = stored_until(&h, MAIN, "the flags", |d| d.terminal_renderer == "dom").await;
    let f1 = &d.cells["f1"];
    assert!(f1.hidden && f1.max && !f1.min, "{f1:?}");
    assert_eq!(d.bg.source.as_deref(), Some("void main() {}"));
    assert_eq!(d.skin.as_deref(), Some("paper"));
    // a second canvas's state is its own: untouched
    let other = stored(&h, OTHER).await.unwrap_or_default();
    assert!(
        other.cells.is_empty() && other.bg.source.is_none() && other.terminal_renderer == "auto",
        "{other:?}"
    );
    // the page reads it back
    let s = web(&h, MAIN, json!({"type": "state"})).await;
    assert_eq!(s["canvas"], MAIN, "{s}");
    assert_eq!(s["order"], json!(["f1", "f2"]), "{s}");
    let ids: Vec<&str> = s["cells"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["id"].as_str())
        .collect();
    assert_eq!(ids, vec!["f1", "f2"], "{s}");
    assert_eq!(s["cells"][0]["place"]["hidden"], true, "{s}");
    assert_eq!(
        (
            s["bg"]["source"].clone(),
            s["skin"].clone(),
            s["terminal_renderer"].clone()
        ),
        (json!("void main() {}"), json!("paper"), json!("dom"))
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_verb_is_judged_by_its_own_declaration() {
    let (h, dir) = world("web-unknown").await;
    let r = web(&h, MAIN, json!({"type": "zzz_nope"})).await;
    assert_eq!(r["reason"], "unhandled", "{r}");
    let r = web(&h, MAIN, json!({"type": "keep", "zzz": 1})).await;
    assert_eq!(r["reason"], "bad_arg", "{r}");
    let r = web(&h, MAIN, json!({"type": "create", "record": {"handler_module": "plain.tools", "id": "c1"}, "meta": 3})).await;
    assert_eq!(r["reason"], "bad_arg", "{r}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_kernels_renderer_gives_a_cells_bundle_source_or_null() {
    let (h, dir) = world("web-renderer").await;
    make(&h, MAIN, "pa", "painted.tools", json!({})).await;
    make(&h, MAIN, "pl", "plain.tools", json!({})).await;
    let r = renderer_as(&h, MAIN, "pa").await;
    assert_eq!(
        r,
        json!({"id": "pa", "source": PAINTED_SOURCE, "ratatui": null})
    );
    let r = renderer_as(&h, MAIN, "pl").await;
    assert_eq!(
        r,
        json!({"id": "pl", "source": null, "ratatui": null}),
        "no renderer: the frame shows the name"
    );
    // a canvas on a canvas: its own renderer, a link that opens it in its own page
    make(&h, MAIN, "inner", HANDLER_MODULE, json!({})).await;
    let r = renderer_as(&h, MAIN, "inner").await;
    assert!(
        r["source"]
            .as_str()
            .is_some_and(|s| s.contains("index.html?canvas=")),
        "{r}"
    );
    // OTHER is outside this canvas and the canvas holds no line on it: refused
    let r = renderer_as(&h, MAIN, OTHER).await;
    assert!(
        r.get("error").is_some() && r.get("source").is_none(),
        "an agent the canvas may not reflect is refused: {r}"
    );
    // a create through the page, placed by its meta, and the state says it has a renderer
    let r = web(&h, MAIN, json!({"type": "create", "record": {"handler_module": "painted.tools", "id": "made"}, "meta": {"x": 7, "y": 8}})).await;
    assert_eq!(r.get("error"), None, "{r}");
    let p = until("made placed", || place(&h, MAIN, "made")).await;
    assert_eq!((p.x, p.y), (7.0, 8.0));
    let s = web(&h, MAIN, json!({"type": "state"})).await;
    let made = s["cells"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "made")
        .cloned()
        .unwrap_or_default();
    assert_eq!(made["has_renderer"], true, "{s}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The kernel's `renderer {id}`, asked as `asker`: what the page asks of the root.
async fn renderer_as(h: &Host, asker: &str, id: &str) -> Value {
    let item = Item::new(
        AgentId::from("kernel"),
        json!({"type": "renderer", "id": id}),
    );
    fantastic_kernel::test_support::as_agent(
        asker,
        fantastic_kernel::test_support::settled(&h.kernel, vec![item]),
    )
    .await
    .remove(0)
    .result
}

/// An agent outside the canvas is served when the asker holds a line on it, refused when not (#904).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_kernels_renderer_serves_an_agent_outside_the_canvas_the_asker_holds_a_line_on() {
    let (h, dir) = world("web-renderer-outside").await;
    for (id, hm) in [("side", "painted.tools"), ("hidden", "painted.tools")] {
        let r = make(&h, fantastic_setup::testing::PERSON, id, hm, json!({})).await;
        assert!(r.get("error").is_none(), "{r:?}");
    }
    // MAIN holds `reflect` on `side`: its renderer is served
    let r = renderer_as(&h, MAIN, "side").await;
    assert_eq!(
        r,
        json!({"id": "side", "source": PAINTED_SOURCE, "ratatui": null}),
        "{r}"
    );
    // MAIN holds no line on `hidden`: refused, and no source is given
    let r = renderer_as(&h, MAIN, "hidden").await;
    assert!(r.get("error").is_some() && r.get("source").is_none(), "{r}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_state_survives_a_restart() {
    let (h, dir) = world("restart").await;
    make(
        &h,
        MAIN,
        "s1",
        "plain.tools",
        json!({"meta": {"x": 70, "y": 80, "w": 90, "h": 100}}),
    )
    .await;
    until("s1 placed", || place(&h, MAIN, "s1")).await;
    web(&h, MAIN, json!({"type": "max", "id": "s1"})).await;
    web(&h, MAIN, json!({"type": "bg", "source": "kept"})).await;
    stored_until(&h, MAIN, "max and bg", |d| {
        d.bg.source.as_deref() == Some("kept") && d.cells.get("s1").is_some_and(|p| p.max)
    })
    .await;
    // the canvas stops (its RAM is gone) and boots again: it reads its state back
    let me = AgentId::from(MAIN);
    CanvasBundle.on_shutdown(&me, &h.kernel).await.unwrap();
    assert!(state::cached(&h.kernel, &me).is_none());
    assert_eq!(
        op(&h, MAIN, json!({"type": "boot"})).await,
        json!({"following": true})
    );
    let s = web(&h, MAIN, json!({"type": "state"})).await;
    assert_eq!(s["bg"]["source"], "kept", "{s}");
    let s1 = s["cells"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "s1")
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        s1["place"],
        json!({"x": 70.0, "y": 80.0, "w": 90.0, "h": 100.0, "hidden": false, "min": false, "max": true}),
        "{s}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The page's leg (`canvas_ws`) is judged by its own lines like any asker (#917): with
/// a call line alone its `create` is refused; with a create line naming the bundle the
/// canvas makes the cell; a record carrying a line the leg does not hold is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_page_leg_creates_only_what_its_own_lines_allow() {
    let (h, dir) = world("web-leg-create").await;
    let ws = "canvas_ws";
    let r = op(&h, "kernel", json!({"type": "create_agent", "parent_id": "kernel", "id": ws, "handler_module": "plain.tools"})).await;
    assert!(r.get("error").is_none(), "{r}");
    let ask = |payload: Value| {
        let h = h.clone();
        async move {
            let item = Item::new(AgentId::from(MAIN), payload);
            fantastic_kernel::test_support::as_agent(
                ws,
                fantastic_kernel::test_support::settled(&h.kernel, vec![item]),
            )
            .await
            .remove(0)
            .result
        }
    };
    fantastic_kernel::test_support::grant(&h.kernel, ws, MAIN, json!({"call": ["*"]}));
    let r = ask(
        json!({"type": "create", "record": {"handler_module": "painted.tools", "id": "by_leg"}}),
    )
    .await;
    assert!(
        r.get("error").is_some() && !h.kernel.exists("by_leg"),
        "a call line alone makes no child: {r}"
    );
    fantastic_kernel::test_support::grant(
        &h.kernel,
        ws,
        MAIN,
        json!({"call": ["*"], "create": {"who": ["*"], "what": {"painted.tools": {"*": "*"}}}}),
    );
    let r = ask(json!({"type": "create", "record": {"handler_module": "painted.tools", "id": "by_leg"}, "meta": {"x": 3, "y": 4}})).await;
    assert_eq!(r.get("error"), None, "{r}");
    let p = until("by_leg placed", || place(&h, MAIN, "by_leg")).await;
    assert_eq!((p.x, p.y), (3.0, 4.0));
    // a line the leg does not hold is not handed out through the canvas
    let r = ask(json!({"type": "create", "record": {"handler_module": "painted.tools", "id": "keyed", "can": {"credentials": {"call": ["get"]}}}})).await;
    assert!(r.get("error").is_some() && !h.kernel.exists("keyed"), "{r}");
    // a bundle its line does not name is refused
    let r = ask(
        json!({"type": "create", "record": {"handler_module": "plain.tools", "id": "unnamed"}}),
    )
    .await;
    assert!(
        r.get("error").is_some() && !h.kernel.exists("unnamed"),
        "{r}"
    );
    // a frame control reaches every page as the canvas's own `frame` event
    let mut rx = watcher(&h, MAIN).await;
    let r = ask(json!({"type": "min", "id": "by_leg"})).await;
    assert_eq!(r["place"]["min"], true, "{r}");
    let f = next_where(&mut rx, follow::FRAME, |e| {
        e["cell"]["id"] == "by_leg" && e["cell"]["place"]["min"] == true
    })
    .await;
    assert_eq!(f["cell"]["place"]["min"], true, "{f}");
    // the delete is the leg's own, by its create line
    let r = ask(json!({"type": "delete", "id": "by_leg"})).await;
    assert_eq!(r["deleted"], true, "{r}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Another holder of `create` on the canvas is NOT the page's leg: what it asks is
/// judged as itself (the asker checks), never as the canvas's own work.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_create_holder_is_judged_as_itself() {
    let (h, dir) = world("web-other-create").await;
    let r = op(&h, "kernel", json!({"type": "create_agent", "parent_id": "kernel", "id": "other", "handler_module": "plain.tools"})).await;
    assert!(r.get("error").is_none(), "{r}");
    fantastic_kernel::test_support::grant(&h.kernel, "other", MAIN, json!({"call": ["create"]}));
    let item = Item::new(
        AgentId::from(MAIN),
        json!({"type": "create", "record": {"handler_module": "painted.tools", "id": "by_other"}}),
    );
    let r = fantastic_kernel::test_support::as_agent(
        "other",
        fantastic_kernel::test_support::settled(&h.kernel, vec![item]),
    )
    .await
    .remove(0)
    .result;
    assert!(r.get("error").is_some(), "its own lines make no child: {r}");
    assert!(!h.kernel.exists("by_other"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A test agent that stands in for a canvas flow: on `ping` it sends the key's call to
/// `creds` through [`By::asker_secret`], for the asker of its own dispatch.
struct Keyer;

#[async_trait]
impl Handler for Keyer {
    type Call = cell_verbs::Call;
    fn name(&self) -> &str {
        "keyer.tools"
    }
    fn man(&self) -> &'static str {
        "A test agent that stores a key as its asker."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        cell_verbs::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    async fn handle(
        &self,
        _id: &AgentId,
        _call: Self::Call,
        k: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        let h = Host {
            kernel: Arc::clone(k),
            cfg: ClientCfg::here(),
            root: "kernel".to_string(),
        };
        let by = By::here();
        let (tx, rx) = tokio::sync::oneshot::channel();
        by.asker_secret(
            &h,
            "creds",
            json!({"type": "ping"}),
            &[],
            move |out| async move {
                let _ = tx.send(out.result);
            },
        )
        .await;
        Ok(Some(rx.await.unwrap_or_default()))
    }
}

/// A key a page verb was given is written by a call checked as the asker (#917): the page
/// leg's call on the store reaches the store only when the leg holds the line.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_key_is_set_only_when_the_leg_holds_the_store_line() {
    let (h, dir) = world("web-leg-key").await;
    let ws = "canvas_ws";
    for (id, module) in [
        (ws, "plain.tools"),
        ("creds", "plain.tools"),
        ("keyer", "keyer.tools"),
    ] {
        let r = op(&h, "kernel", json!({"type": "create_agent", "parent_id": "kernel", "id": id, "handler_module": module})).await;
        assert!(r.get("error").is_none(), "{r}");
    }
    fantastic_kernel::test_support::grant(&h.kernel, ws, "keyer", json!({"call": ["ping"]}));
    let ask = || {
        let h = h.clone();
        async move {
            let item = Item::new(AgentId::from("keyer"), json!({"type": "ping"}));
            fantastic_kernel::test_support::as_agent(
                ws,
                fantastic_kernel::test_support::settled(&h.kernel, vec![item]),
            )
            .await
            .remove(0)
            .result
        }
    };
    let r = ask().await;
    assert!(
        r.get("error").is_some() && r.get("pong").is_none(),
        "no line, no call: {r}"
    );
    fantastic_kernel::test_support::grant(&h.kernel, ws, "creds", json!({"call": ["ping"]}));
    // the keyer holds no line of its own on `creds`: the call is the page leg's
    let r = ask().await;
    assert_eq!(
        r["pong"], true,
        "the line lets the call reach the store: {r}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_view_group_left_with_one_member_is_deleted_by_its_canvas() {
    let (h, dir) = world("lonegroup").await;
    let two = json!({"type": "tabs", "active": 0, "items": [{"id": "a"}, {"id": "b"}]});
    make(&h, MAIN, "g1", "view_group.tools", json!({"layout": two})).await;
    until("g1 placed", || place(&h, MAIN, "g1")).await;
    // two members: an update keeps the group
    let r = op(
        &h,
        "kernel",
        json!({"type": "update_agent", "id": "g1", "layout": two}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(h.kernel.exists("g1"), "a group of two stays");
    // one member left: its canvas deletes it
    let r = op(
        &h,
        "kernel",
        json!({"type": "update_agent", "id": "g1", "layout": {"id": "a"}}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
    until("g1 deleted", || (!h.kernel.exists("g1")).then_some(())).await;
    let _ = std::fs::remove_dir_all(&dir);
}
