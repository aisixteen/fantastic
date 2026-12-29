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

/// An MCP agent's stand-in: `boot` is its connect, kept in order in [`connects`]; a server
/// whose url names `down` refuses.
struct Mcp;

fantastic_kernel::stand_in_verbs!(mcp_verbs { Boot "boot" {} });

/// The url of every connect an MCP agent of `kernel` made, in order.
fn connects(kernel: &Kernel) -> Vec<String> {
    kernel
        .extension::<std::sync::Mutex<Vec<String>>>("test.mcp_connects")
        .lock()
        .unwrap()
        .clone()
}

#[async_trait]
impl Handler for Mcp {
    type Call = mcp_verbs::Call;
    fn name(&self) -> &str {
        fantastic_mcp_client::HANDLER_MODULE
    }
    fn man(&self) -> &'static str {
        "A test stand-in for an MCP agent."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        mcp_verbs::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    async fn handle(
        &self,
        id: &AgentId,
        call: Self::Call,
        k: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        if let mcp_verbs::Call::Reflect(_) = call {
            return Ok(Some(json!({"id": id.as_str()})));
        }
        let url = k
            .resolve_target(id.as_str())
            .and_then(|a| a.record().meta.get("url")?.as_str().map(str::to_string))
            .unwrap_or_default();
        k.extension::<std::sync::Mutex<Vec<String>>>("test.mcp_connects")
            .lock()
            .unwrap()
            .push(url.clone());
        Ok(Some(if url.contains("down") {
            json!({"error": "the server is down"})
        } else {
            json!({"connected": true})
        }))
    }
}

const MAIN: &str = "canvas_root";
const OTHER: &str = "canvas_b";

/// root `kernel` (with a guid: the store keys by it) ─ {memory (sqlite), canvas_root,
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
    kernel.bundles.register("painted.tools", Painted);
    kernel.bundles.register("late.tools", Late);
    kernel.bundles.register("plain.tools", Plain);
    kernel
        .bundles
        .register(fantastic_mcp_client::HANDLER_MODULE, Mcp);
    // a starter's agent: the canvas writes its record and never runs its program
    kernel
        .bundles
        .register(fantastic_py_agent::HANDLER_MODULE, Plain);
    // and stand-ins for the two agents it goes through
    kernel.bundles.register("exec_bridge.tools", Plain);
    kernel.bundles.register("file_bridge.tools", Plain);
    // a stand-in under the view group's bundle name: the canvas reads only its `layout`
    kernel.bundles.register("view_group.tools", Plain);
    let kernel = Arc::new(kernel);
    let meta = Map::from_iter([("guid".to_string(), json!("g0"))]);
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
        json!({"parent_id": "kernel", "id": "memory", "handler_module": fantastic_sqlite_store::HANDLER_MODULE, "path": "@state/memory.db"}),
        json!({"parent_id": "kernel", "id": MAIN, "handler_module": HANDLER_MODULE, "main": true, "can": lines(MAIN),
               "memory_store_id": "memory"}),
        json!({"parent_id": "kernel", "id": OTHER, "handler_module": HANDLER_MODULE, "can": lines(OTHER),
               "memory_store_id": "memory"}),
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
async fn hide_min_max_and_the_terminal_renderer_persist_in_memory() {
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
    // a second canvas's state is its own: untouched
    let other = stored(&h, OTHER).await.unwrap_or_default();
    assert!(
        other.cells.is_empty() && other.terminal_renderer == "auto",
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
    assert_eq!(s["terminal_renderer"], "dom", "{s}");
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
        let r = make(&h, "kernel", id, hm, json!({})).await;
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
    web(
        &h,
        MAIN,
        json!({"type": "terminal_renderer", "value": "dom"}),
    )
    .await;
    stored_until(&h, MAIN, "max and the terminal renderer", |d| {
        d.terminal_renderer == "dom" && d.cells.get("s1").is_some_and(|p| p.max)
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
    assert_eq!(s["terminal_renderer"], "dom", "{s}");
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

/// #1325: a deleted canvas takes its document out of the store, so one made again under the
/// same id starts empty; `keep_memory` leaves it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deleted_canvas_takes_its_document_out_of_the_store() {
    let (h, dir) = world("purged").await;
    for (canvas, cell) in [(MAIN, "p1"), (OTHER, "p2")] {
        make(&h, canvas, cell, "plain.tools", json!({})).await;
        stored_until(&h, canvas, "the cell saved", |d| d.cells.contains_key(cell)).await;
    }
    for (canvas, keep) in [(OTHER, true), (MAIN, false)] {
        let r = op(
            &h,
            "kernel",
            json!({"type": "delete_agent", "id": canvas, "keep_memory": keep}),
        )
        .await;
        assert!(r.get("error").is_none(), "{r}");
    }
    let held = |canvas: &'static str| {
        let kernel = Arc::clone(&h.kernel);
        async move {
            fantastic_kernel::test_support::bookkeeping_for_with_body(
                &kernel,
                &AgentId::from("memory"),
                &AgentId::from(canvas),
                json!({"type": "get_bytes", "ref": state::REF}),
                fantastic_kernel::Blob::key("data", Vec::new()),
            )
            .await
            .expect("the store is up")
            .body_bytes()
            .is_some()
        }
    };
    // the purge is its own task: the delete does not wait for it
    let mut left = 500;
    while held(MAIN).await {
        left -= 1;
        assert!(left > 0, "the deleted canvas's document is still stored");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(held(OTHER).await, "`keep_memory` keeps it");
    let _ = std::fs::remove_dir_all(&dir);
}

/// `side`, an agent outside the canvas: it may call `verbs` on the main canvas and holds
/// nothing else.
async fn outsider(h: &Host, verbs: Value) {
    let r = make(h, "kernel", "side", "plain.tools", json!({})).await;
    assert!(r.get("error").is_none(), "{r}");
    fantastic_kernel::test_support::grant(&h.kernel, "side", MAIN, json!({"call": verbs}));
}

/// One call of the main canvas by `side`.
async fn as_side(h: &Host, payload: Value) -> Value {
    fantastic_kernel::test_support::as_agent(
        "side",
        fantastic_kernel::test_support::settled(
            &h.kernel,
            vec![Item::new(AgentId::from(MAIN), payload)],
        ),
    )
    .await
    .remove(0)
    .result
}

/// `r` refused for `reason`, its error starting with `says`.
#[track_caller]
fn refused(r: &Value, reason: &str, says: &str) {
    assert_eq!(r["reason"], reason, "{r}");
    let e = r["error"].as_str().unwrap_or_default();
    assert!(e.starts_with(says), "{says:?}: {r}");
}

/// The ids of `canvas`'s children, sorted.
fn cells(h: &Host, canvas: &str) -> Vec<String> {
    let mut ids = follow::children(&h.kernel, &AgentId::from(canvas));
    ids.sort();
    ids
}

/// `show` undoes `hide` and nothing else: the cell's minimize stays, the page is told, and
/// the stored document says so.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn show_brings_a_hidden_cell_back_as_it_was() {
    let (h, dir) = world("web-show").await;
    make(&h, MAIN, "s1", "plain.tools", json!({})).await;
    let at = until("s1 placed", || place(&h, MAIN, "s1")).await;
    web(&h, MAIN, json!({"type": "min", "id": "s1"})).await;
    let r = web(&h, MAIN, json!({"type": "hide", "id": "s1"})).await;
    assert_eq!(r["place"]["hidden"], true, "{r}");
    stored_until(&h, MAIN, "hidden", |d| {
        d.cells.get("s1").is_some_and(|p| p.hidden)
    })
    .await;
    let mut rx = watcher(&h, MAIN).await;
    let r = web(&h, MAIN, json!({"type": "show", "id": "s1"})).await;
    assert_eq!(r["id"], "s1", "{r}");
    assert_eq!(
        (r["place"]["hidden"].clone(), r["place"]["min"].clone()),
        (json!(false), json!(true)),
        "{r}"
    );
    let ev = next_where(&mut rx, follow::FRAME, |e| {
        e["cell"]["place"]["hidden"] == false
    })
    .await;
    assert_eq!(ev["cell"]["id"], "s1", "{ev}");
    let d = stored_until(&h, MAIN, "shown", |d| {
        d.cells.get("s1").is_some_and(|p| !p.hidden)
    })
    .await;
    assert_eq!(rect(&d.cells["s1"]), rect(&at));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Two changes of one cell at the same moment (`show` and `min`), here of many cells at once: the last thing the page is told of each is the cell as it
/// now is, never the older of its two changes.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn the_last_news_of_a_cell_is_the_cell_as_it_is() {
    const CELLS: usize = 24;
    let (h, dir) = world("web-news").await;
    let ids: Vec<String> = (0..CELLS).map(|i| format!("n{i}")).collect();
    for id in &ids {
        make(&h, MAIN, id, "plain.tools", json!({})).await;
        until("placed", || place(&h, MAIN, id)).await;
    }
    let mut rx = watcher(&h, MAIN).await;
    for round in 1..=40 {
        let mut hides: Vec<&String> = ids.iter().collect();
        for id in &ids {
            web(&h, MAIN, json!({"type": "hide", "id": id})).await;
        }
        while !hides.is_empty() {
            let e = next(&mut rx, follow::FRAME).await;
            hides.retain(|id| e["cell"]["place"]["hidden"] != true || e["cell"]["id"] != **id);
        }
        let mut asked = tokio::task::JoinSet::new();
        for id in &ids {
            for p in ["show", "min"].map(|v| json!({"type": v, "id": id})) {
                let h = h.clone();
                asked.spawn(async move { web(&h, MAIN, p).await });
            }
        }
        // one frame for each change, a cell's two in either order
        let mut last = std::collections::HashMap::new();
        for _ in 0..2 * CELLS {
            let e = next(&mut rx, follow::FRAME).await;
            last.insert(e["cell"]["id"].to_string(), e["cell"]["place"].clone());
        }
        asked.join_all().await;
        for (id, told) in last {
            assert_eq!(
                (told["hidden"].clone(), told["min"].clone()),
                (json!(false), json!(round % 2 == 1)),
                "round {round}, {id}"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A frame control names a cell of THIS canvas: another canvas's cell, or none, is refused
/// and neither document changes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_frame_control_on_a_cell_of_another_canvas_is_refused() {
    let (h, dir) = world("web-foreign").await;
    make(&h, OTHER, "theirs", "plain.tools", json!({})).await;
    until("placed", || place(&h, OTHER, "theirs")).await;
    let docs = || [MAIN, OTHER].map(|c| state::cached(&h.kernel, &AgentId::from(c)).unwrap());
    let before = docs();
    for id in ["theirs", "nobody"] {
        for verb in ["hide", "show", "min", "max", "lock"] {
            let mut p = json!({"type": verb, "id": id});
            if verb == "lock" {
                p["on"] = json!(true);
            }
            let r = web(&h, MAIN, p).await;
            refused(
                &r,
                "not_found",
                &format!("{verb}: no cell {id:?} on `{MAIN}`"),
            );
        }
    }
    assert_eq!(docs(), before);
    assert!(create_tests::record_of(&h, "theirs")
        .get("delete_lock")
        .is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A write the store refuses is the save's answer. The page keeps what it was shown, the
/// stored document stays the last one written, and the next save writes both changes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_save_keeps_the_last_stored_document() {
    let (h, dir) = world("save-refused").await;
    make(&h, MAIN, "k1", "plain.tools", json!({})).await;
    stored_until(&h, MAIN, "k1", |d| d.cells.contains_key("k1")).await;
    let line = |verbs: Value| {
        fantastic_kernel::test_support::grant(&h.kernel, MAIN, "memory", json!({"call": verbs}));
    };
    let save = || {
        fantastic_kernel::test_support::as_agent(MAIN, async {
            let me = AgentId::from(MAIN);
            cps::run(|d| async { state::save(&h, &By::here(), &me, d).await }).await
        })
    };
    line(json!(["get_bytes"]));
    let r = web(&h, MAIN, json!({"type": "hide", "id": "k1"})).await;
    assert_eq!(r["place"]["hidden"], true, "the page is answered: {r}");
    let e = save().await.unwrap_err();
    assert!(e.starts_with("canvas: saving its state: "), "{e}");
    assert!(place(&h, MAIN, "k1").unwrap().hidden);
    assert!(!stored(&h, MAIN).await.expect("a document").cells["k1"].hidden);
    line(json!(["get_bytes", "put_bytes"]));
    assert_eq!(save().await, Ok(()));
    assert!(stored(&h, MAIN).await.expect("a document").cells["k1"].hidden);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The kept dialogs live in the store the canvas's record names. With none named, or one
/// that does not let the canvas read, each of their verbs says which it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dialog_verb_with_no_readable_store_is_refused() {
    let (h, dir) = world("dialogs-unread").await;
    make(&h, "kernel", "canvas_bare", HANDLER_MODULE, json!({})).await;
    make(&h, MAIN, "chat", "plain.tools", json!({})).await;
    fantastic_kernel::test_support::grant(&h.kernel, MAIN, "memory", json!({"call": ["append"]}));
    for (canvas, says) in [
        ("canvas_bare", "`canvas_bare` names no `memory_store_id`"),
        (MAIN, "backend: reading the kept dialogs: "),
    ] {
        for p in [
            json!({"type": "keep", "id": "chat"}),
            json!({"type": "rename", "id": "chat", "name": "n"}),
            json!({"type": "dialogs"}),
            json!({"type": "reopen", "id": "chat"}),
        ] {
            refused(&op(&h, canvas, p).await, "not_found", says);
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A store that takes no row: `keep` and `rename` are refused and what is kept stays as it
/// was. An AI that is not there cannot be kept, and one that was never kept not renamed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dialog_that_cannot_be_recorded_is_refused_and_nothing_changes() {
    let (h, dir) = world("dialogs-unwritten").await;
    for id in ["chat", "chat2"] {
        make(&h, MAIN, id, "plain.tools", json!({})).await;
    }
    let r = op(&h, MAIN, json!({"type": "keep", "id": "ghost"})).await;
    refused(&r, "not_found", "keep: no AI \"ghost\"");
    let r = op(
        &h,
        MAIN,
        json!({"type": "rename", "id": "chat", "name": "n"}),
    )
    .await;
    refused(&r, "not_found", "rename: no kept dialog \"chat\"");
    assert_eq!(r["hint"], "keep it first", "{r}");
    // no name given: the AI's id is its name; kept again, it is the same dialog
    for name in [json!(null), json!("other")] {
        let mut p = json!({"type": "keep", "id": "chat"});
        if name.is_string() {
            p["name"] = name;
        }
        let r = op(&h, MAIN, p).await;
        assert_eq!(r, json!({"kept": "chat", "name": "chat"}));
    }
    fantastic_kernel::test_support::grant(&h.kernel, MAIN, "memory", json!({"call": ["read"]}));
    for p in [
        json!({"type": "keep", "id": "chat2"}),
        json!({"type": "rename", "id": "chat", "name": "n"}),
    ] {
        let r = op(&h, MAIN, p).await;
        refused(&r, "bad_arg", "backend: could not record the dialog: ");
    }
    assert_eq!(
        op(&h, MAIN, json!({"type": "dialogs"})).await,
        json!({"dialogs": [{"id": "chat", "name": "chat", "live": true}]})
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// `create` of an id that is somebody else's and `delete` of an agent that is not under the
/// canvas are refused, and that agent stays as it is; so is a bundle this kernel has not.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn create_and_delete_leave_agents_outside_the_canvas_alone() {
    let (h, dir) = world("outside").await;
    let before = h.kernel.resolve_target("memory").unwrap().record();
    let r = op(
        &h,
        MAIN,
        json!({"type": "create", "record": {"id": "memory", "handler_module": "plain.tools"}}),
    )
    .await;
    refused(&r, "exists", "create: `memory` already exists elsewhere");
    for id in ["memory", MAIN, "nobody"] {
        let r = op(&h, MAIN, json!({"type": "delete", "id": id})).await;
        refused(
            &r,
            "not_found",
            &format!("delete: no {id:?} under `{MAIN}`"),
        );
    }
    let after = h.kernel.resolve_target("memory").unwrap().record();
    assert_eq!(
        (after.handler_module, after.meta),
        (before.handler_module, before.meta)
    );
    assert!(h.kernel.exists(MAIN));
    let r = op(
        &h,
        MAIN,
        json!({"type": "create", "record": {"id": "c1", "handler_module": "absent.tools"}}),
    )
    .await;
    refused(&r, "bad_arg", "create: ");
    assert!(!h.kernel.exists("c1"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// `spawn` writes one cell under the canvas: the starter, a new folder of its own under the
/// state folder, the caller's stamp, and as its children the exec agent that runs the program
/// (its folder, `PATH`, its one line back) and the file agent that serves the folder. A line in the stamp that the canvas does not
/// hold is refused and nothing is made.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn spawn_makes_one_starter_agent_in_a_folder_of_its_own() {
    let (h, dir) = world("spawn").await;
    let r = op(
        &h,
        MAIN,
        json!({"type": "spawn", "bundle": "python_agent", "stamp": {"note": "mine"},
               "meta": {"x": 7, "y": 8, "w": 300, "h": 200}}),
    )
    .await;
    let id = r["id"].as_str().expect("an id").to_string();
    let folder = dir.join(".fantastic").join("programs").join(&id);
    assert_eq!(
        r,
        json!({"id": id, "root": id, "folder": folder.display().to_string(), "kind": "bundle"})
    );
    let hex = id
        .strip_prefix("py_")
        .and_then(|s| s.strip_suffix("_1"))
        .expect("py_<hex>_1");
    assert!(
        hex.len() == 6
            && hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "{id}"
    );
    let rec = h.kernel.resolve_target(&id).expect("made").record();
    assert_eq!(rec.parent_id.as_deref(), Some(MAIN));
    assert_eq!(
        rec.handler_module.as_deref(),
        Some(fantastic_py_agent::HANDLER_MODULE)
    );
    assert_eq!(rec.meta["starter"], "python_agent");
    let (exec, files) = (format!("{id}_exec"), format!("{id}_files"));
    assert_eq!(rec.meta["folder"], id, "under its file agent's root");
    assert_eq!(rec.meta["exec_bridge_id"], exec);
    assert_eq!(rec.meta["file_bridge_id"], files);
    assert!(rec.meta.get("inherit_env").is_none(), "the exec agent's");
    let runner = h
        .kernel
        .resolve_target(&exec)
        .expect("made with it")
        .record();
    assert_eq!(runner.parent_id.as_deref(), Some(id.as_str()));
    assert_eq!(runner.handler_module.as_deref(), Some("exec_bridge.tools"));
    assert_eq!(runner.meta["cwd"], format!("@state/programs/{id}"));
    assert_eq!(runner.meta["inherit_env"], json!(["PATH"]));
    assert_eq!(
        runner.meta["can"],
        json!({id.as_str(): {"call": ["result"]}}),
        "the one line it needs"
    );
    let server = h
        .kernel
        .resolve_target(&files)
        .expect("made with it")
        .record();
    assert_eq!(server.parent_id.as_deref(), Some(id.as_str()));
    assert_eq!(server.meta["root"], "@state/programs");
    assert_eq!(server.meta["allow"], json!([id]));
    assert_eq!(rec.meta["note"], "mine");
    assert!(!folder.exists(), "the agent writes it, not the canvas");
    let p = until("the cell placed", || place(&h, MAIN, &id)).await;
    assert_eq!(rect(&p), (7.0, 8.0, 300.0, 200.0));

    let r = op(
        &h,
        MAIN,
        json!({"type": "spawn", "bundle": "python_agent",
               "stamp": {"can": {OTHER: {"call": ["state"]}}}}),
    )
    .await;
    refused(&r, "bad_arg", "spawn: the python agent `py_");
    assert_eq!(cells(&h, MAIN), [id], "nothing else is made");
    let _ = std::fs::remove_dir_all(&dir);
}

/// THE AGENTS MADE WITH A STARTER are the asker's creates too: a create line that does not
/// name a field of one refuses the whole `spawn`; the exec agent's line on the program agent
/// the same call makes is no line the asker must hold.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_agents_made_with_a_starter_are_checked_as_the_asker() {
    let (h, dir) = world("nested").await;
    let r = make(&h, "kernel", "side", "plain.tools", json!({})).await;
    assert!(r.get("error").is_none(), "{r}");
    let may = |files: Value| {
        let what = json!({
            "py_agent.tools": {"starter": "*", "folder": "*", "exec_bridge_id": "*", "file_bridge_id": "*"},
            "exec_bridge.tools": {"allowed": "*", "cwd": "*", "inherit_env": "*"},
            "file_bridge.tools": files,
        });
        let line = json!({"call": ["spawn"], "create": {"who": ["*"], "what": what}});
        fantastic_kernel::test_support::grant(&h.kernel, "side", MAIN, line);
    };
    let ask = json!({"type": "spawn", "bundle": "python_agent"});
    may(json!({"allow": "*"}));
    let r = as_side(&h, ask.clone()).await;
    assert!(
        r["error"].as_str().unwrap_or_default().contains("root"),
        "{r}"
    );
    assert!(cells(&h, MAIN).is_empty(), "nothing is made");
    may(json!({"allow": "*", "root": "*"}));
    let r = as_side(&h, ask).await;
    let id = r["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{r}"))
        .to_string();
    assert_eq!(cells(&h, MAIN), [id.as_str()], "one cell");
    for with_it in ["exec", "files"] {
        let rec = h
            .kernel
            .resolve_target(&format!("{id}_{with_it}"))
            .expect("made with it")
            .record();
        assert_eq!(rec.parent_id.as_deref(), Some(id.as_str()), "{with_it}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A kernel in memory has no folder for a program: `spawn` says so and makes nothing.
#[tokio::test]
async fn spawn_in_a_kernel_with_no_state_folder_is_refused() {
    let h = Host {
        kernel: Arc::new(Kernel::new()),
        cfg: ClientCfg::here(),
        root: "kernel".to_string(),
    };
    let me = AgentId::from(MAIN);
    let r = cps::run(|d| {
        CanvasBundle::spawn(&h, &By::Operator, &me, "python_agent", Map::new(), None, d)
    })
    .await;
    refused(&r, "not_found", "spawn: the state folder: ");
    assert!(h.kernel.agent_ids().is_empty());
}

/// Two servers at one address are two agents: the id names the host, and its last part is
/// 8 random hex digits. Each holds the url as it was given and no line.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn add_mcp_makes_a_new_agent_each_time_named_by_its_host() {
    let (h, dir) = world("mcp-add").await;
    let url = "https://user@Tools.Example.com:8443/mcp?x=1";
    let mut hexes = Vec::new();
    for _ in 0..2 {
        let r = op(&h, MAIN, json!({"type": "add_mcp", "url": url})).await;
        let id = r["id"].as_str().expect("an id");
        let hex = id
            .strip_prefix("mcp_tools_example_com_8443_")
            .unwrap_or_else(|| panic!("{id}"));
        assert!(
            hex.len() == 8
                && hex
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "{id}"
        );
        hexes.push(hex.to_string());
        let rec = h.kernel.resolve_target(id).expect("made").record();
        assert_eq!(rec.parent_id.as_deref(), Some(MAIN));
        assert_eq!(rec.meta["url"], url);
        assert!(rec
            .meta
            .get("can")
            .is_none_or(|c| c.as_object().is_some_and(Map::is_empty)));
    }
    assert_ne!(hexes[0], hexes[1]);
    // an asker with no create line on the canvas makes none
    let before = cells(&h, MAIN);
    outsider(&h, json!(["add_mcp"])).await;
    let r = as_side(&h, json!({"type": "add_mcp", "url": url})).await;
    refused(&r, "bad_arg", "add_mcp: ");
    assert_eq!(cells(&h, MAIN), before);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `configure_mcp` writes the new url and connects again; with no url it only connects
/// again. The connect's own refusal is told, and the url asked for stays on the record.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn configure_mcp_writes_the_url_and_reconnects() {
    let (h, dir) = world("mcp-set").await;
    let r = op(
        &h,
        MAIN,
        json!({"type": "add_mcp", "url": "https://a.example"}),
    )
    .await;
    let id = r["id"].as_str().expect("an id").to_string();
    let url_of = || create_tests::record_of(&h, &id)["url"].clone();
    let first = connects(&h.kernel).len();

    let r = op(&h, MAIN, json!({"type": "configure_mcp", "id": id})).await;
    assert_eq!(r, json!({"id": id, "url": "https://a.example"}));
    let r = op(
        &h,
        MAIN,
        json!({"type": "configure_mcp", "id": id, "url": "https://b.example"}),
    )
    .await;
    assert_eq!(r, json!({"id": id, "url": "https://b.example"}));
    assert_eq!(url_of(), "https://b.example");
    let r = op(
        &h,
        MAIN,
        json!({"type": "configure_mcp", "id": id, "url": "https://down.example"}),
    )
    .await;
    refused(
        &r,
        "bad_arg",
        "configure_mcp: reconnecting: the server is down",
    );
    assert_eq!(url_of(), "https://down.example");
    assert_eq!(
        connects(&h.kernel)[first..],
        [
            "https://a.example",
            "https://b.example",
            "https://down.example"
        ],
        "each call connects once, to the url it left"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// What `configure_mcp` will not touch: no such agent, an agent of another bundle, one that
/// records no url when none is given, and one the asker may not update. Nothing is written
/// and nothing connects.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn configure_mcp_refuses_what_is_not_the_askers_mcp_agent() {
    let (h, dir) = world("mcp-refused").await;
    const MCP: &str = fantastic_mcp_client::HANDLER_MODULE;
    make(&h, MAIN, "blank", MCP, json!({})).await;
    make(&h, MAIN, "m1", MCP, json!({"url": "https://a.example"})).await;
    let first = connects(&h.kernel);
    for (id, reason, says) in [
        ("nobody", "not_found", "configure_mcp: no agent \"nobody\""),
        (
            "memory",
            "bad_arg",
            "configure_mcp: \"memory\" is not an MCP agent",
        ),
        (
            "blank",
            "bad_arg",
            "configure_mcp: \"blank\" records no url",
        ),
    ] {
        let r = op(&h, MAIN, json!({"type": "configure_mcp", "id": id})).await;
        refused(&r, reason, says);
    }
    outsider(&h, json!(["configure_mcp"])).await;
    let r = as_side(
        &h,
        json!({"type": "configure_mcp", "id": "m1", "url": "https://b.example"}),
    )
    .await;
    refused(&r, "bad_arg", "configure_mcp: ");
    assert_eq!(
        create_tests::record_of(&h, "m1")["url"],
        "https://a.example"
    );
    assert_eq!(connects(&h.kernel), first);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `canvases` lists every canvas, the main one first, then by id: a nested one too, each by
/// its `display_name` or by its id without `canvas_`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn canvases_lists_the_main_one_first_and_nested_ones_by_name() {
    let (h, dir) = world("listed").await;
    let r = op(&h, OTHER, json!({"type": "new_canvas", "name": "notes"})).await;
    assert_eq!(r, json!({"id": "canvas_notes"}));
    let made = h.kernel.resolve_target("canvas_notes").unwrap().record();
    assert_eq!(made.parent_id.as_deref(), Some(OTHER));
    assert_eq!(
        made.meta["memory_store_id"], "memory",
        "its parent's store: {:?}",
        made.meta
    );
    let r = op(
        &h,
        "kernel",
        json!({"type": "update_agent", "id": OTHER, "display_name": "Second"}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
    assert_eq!(
        op(&h, MAIN, json!({"type": "canvases"})).await,
        json!({"canvases": [
            {"id": "canvas_root", "main": true, "name": "root"},
            {"id": "canvas_b", "main": false, "name": "Second"},
            {"id": "canvas_notes", "main": false, "name": "notes"},
        ]})
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A canvas that is not made is told why, and none is left behind: a taken name, an asker
/// with no create line, and a parent whose own lines do not reach the web host it names.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_canvas_that_cannot_be_made_is_refused() {
    let (h, dir) = world("new-refused").await;
    let new = |name: &str| json!({"type": "new_canvas", "name": name});
    let r = op(&h, MAIN, new("b")).await;
    refused(&r, "bad_arg", "a canvas `canvas_b` already exists");
    outsider(&h, json!(["new_canvas"])).await;
    let r = as_side(&h, new("theirs")).await;
    assert_eq!(r["reason"], "bad_arg", "{r}");
    assert!(!h.kernel.exists("canvas_theirs"));
    // the child would hold `reflect` on it, and the parent holds none to hand out
    let r = op(
        &h,
        "kernel",
        json!({"type": "update_agent", "id": MAIN, "web_id": "memory"}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
    let r = op(&h, MAIN, new("w")).await;
    refused(&r, "bad_arg", "could not create `canvas_w`: ");
    assert!(!h.kernel.exists("canvas_w"));
    assert_eq!(tree::canvases(&h), [OTHER, MAIN]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// With no root there is nothing to call through: a verb is refused, and `reflect` still
/// says what the bundle is, with no URL.
#[tokio::test]
async fn a_canvas_in_a_kernel_with_no_root_answers_reflect_only() {
    let k = Arc::new(Kernel::new());
    let me = AgentId::from(MAIN);
    let r = CanvasBundle
        .handle(&me, verbs::Call::Canvases(verbs::Canvases {}), &k)
        .await
        .unwrap()
        .expect("an answer");
    refused(&r, "not_found", "canvas: the kernel has no root");
    let ask = <verbs::Call as fantastic_kernel::verbs::Parse>::parse(
        MAIN,
        &json!({"type": "reflect"}),
        &[],
    )
    .expect("a reflect");
    let r = CanvasBundle
        .handle(&me, ask, &k)
        .await
        .unwrap()
        .expect("an answer");
    assert_eq!(r["handler_module"], HANDLER_MODULE, "{r}");
    assert!(r.get("url").is_none(), "{r}");
}

/// The bundle's resource file loads, and every call names a key it holds with exactly its
/// parameters (#760).
#[test]
fn the_texts_match_their_calls() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let problems = fantastic_kernel::refusal::check::check_sources(&TEXTS, &root);
    assert!(problems.is_empty(), "{problems:#?}");
}
