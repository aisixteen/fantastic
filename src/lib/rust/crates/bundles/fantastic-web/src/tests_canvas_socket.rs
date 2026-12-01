//! THE CANVAS SOCKET (`ws.rs` module doc): a socket whose host is a canvas
//! (`canvas.tools`) is that canvas's page. Its `call` frames carry only
//! `web_call`, sent AS THE CANVAS; its watches (the connect-time auto-watch
//! included) are judged as the canvas; `emit`, `state_subscribe` and `hello` are
//! dropped. Any other socket keeps the leg's rules.
//!
//! The tree: `web_<port>` (its open leg `web_<port>_ws`, whose one line is its host;
//! the port makes the host's id unique, as `SERVERS` is one map per process) beside the
//! canvas `c` and its sibling `s`; `c` holds the agent `x` and the nested canvas
//! `c2`, which holds `y`. The canvases are a stand-in registered as
//! `canvas.tools` (this crate does not depend on the tui).

use super::*;
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::Message as TMessage;

/// The canvas bundle's key, as the tui registers it.
const CANVAS: &str = "canvas.tools";
/// A bundle with a web side.
const WEBBY: &str = "webby.tools";

fantastic_kernel::stand_in_verbs!(webby_verbs {
    WebCall "web_call" { payload: serde_json::Value },
    Poke "poke" {},
});

/// A stand-in with a web side: its `web_call` answers `{web: <payload>, by: <id>}`.
struct Webby;

#[async_trait::async_trait]
impl fantastic_kernel::Handler for Webby {
    type Call = webby_verbs::Call;
    fn name(&self) -> &str {
        "webby"
    }
    fn man(&self) -> &'static str {
        "A test stand-in with a web side."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        webby_verbs::VERBS
    }
    fn dynamic_verbs(&self, agent: &fantastic_kernel::Agent) -> Vec<fantastic_kernel::DynVerb> {
        webby_verbs::dynamic_verbs(agent)
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    async fn handle(
        &self,
        id: &AgentId,
        call: Self::Call,
        _kernel: &Arc<Kernel>,
    ) -> Result<fantastic_kernel::bundle::Reply, fantastic_kernel::bundle::BundleError> {
        Ok(Some(match call {
            webby_verbs::Call::WebCall(a) => json!({"web": a.payload, "by": id.as_str()}),
            webby_verbs::Call::Poke(_) => json!({"poked": id.as_str()}),
            webby_verbs::Call::Reflect(_) => json!({"id": id.as_str(), "sentence": "webby"}),
        }))
    }
}

/// The kernel of these tests: web, its leg, the file bridge `mk_kernel` keeps, and
/// the two stand-ins.
fn canvas_kernel(tmp: &TempDir) -> Arc<Kernel> {
    let mut kernel = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
        state_dir: tmp.path().join(".fantastic"),
        work_dir: tmp.path().to_path_buf(),
    });
    kernel.bundles.register(HANDLER_MODULE, WebBundle);
    kernel.bundles.register("web_ws.tools", fantastic_web_ws::WebWsBundle);
    kernel.bundles.register(CANVAS, Webby);
    kernel.bundles.register(WEBBY, Webby);
    let kernel = Arc::new(kernel);
    let root = Agent::new(
        AgentId::from("kernel_state"),
        None,
        None,
        Map::new(),
        tmp.path().join(".fantastic"),
        false,
    );
    fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
    kernel.set_root(Arc::clone(&root));
    kernel
}

/// One operator `create_agent`; its reply.
async fn make(kernel: &Arc<Kernel>, rec: Value) -> Value {
    let mut payload = json!({"type": "create_agent"});
    if let (Some(p), Some(r)) = (payload.as_object_mut(), rec.as_object()) {
        for (k, v) in r {
            p.insert(k.clone(), v.clone());
        }
    }
    fantastic_kernel::test_support::send_settled(kernel, vec![Item::new(AgentId::from("kernel"), payload)])
        .await
        .remove(0)
        .result
}

/// The web host of the tree on `port`.
fn web_id(port: u16) -> String {
    format!("web_{port}")
}

/// Stage the tree (module doc) and boot `web_<port>` on `port`.
async fn stage(tmp: &TempDir, port: u16) -> Arc<Kernel> {
    let kernel = canvas_kernel(tmp);
    let web = web_id(port);
    let leg = format!("{web}_ws");
    let w = make(&kernel, json!({"parent_id": "kernel", "handler_module": HANDLER_MODULE, "id": web, "port": port})).await;
    assert_eq!(w["id"], json!(web), "{w}");
    // AN OPEN LEG WITH NO LINE INTO A CANVAS: whatever reaches a canvas's subtree went as the canvas
    let l = make(&kernel, json!({"parent_id": web, "handler_module": "web_ws.tools", "id": leg,
                                  "ingress_rule": "allow_all_ingress",
                                  "can": {"$parent": {"call": ["*"]}}})).await;
    assert_eq!(l["id"], json!(leg), "{l}");
    for (parent, hm, id) in [
        ("kernel", CANVAS, "c"),
        ("kernel", WEBBY, "s"),
        ("c", WEBBY, "x"),
        ("c", CANVAS, "c2"),
        ("c2", WEBBY, "y"),
    ] {
        let r = make(&kernel, json!({"parent_id": parent, "handler_module": hm, "id": id})).await;
        assert_eq!(r["id"], id, "{r}");
    }
    let r = fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(AgentId::from(web.as_str()), json!({"type": "boot"}))])
        .await
        .remove(0)
        .result;
    assert_eq!(r["running"], true, "boot: {r}");
    wait_until_port_accepts(port).await;
    kernel
}

/// A socket on `ws://…/<host>/ws`.
async fn open(port: u16, host: &str) -> TestWs {
    tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/{host}/ws"))
        .await
        .expect("ws connect")
        .0
}

/// Send one frame.
async fn push(ws: &mut TestWs, frame: Value) {
    ws.send(TMessage::Text(frame.to_string())).await.expect("send");
}

/// A `web_call` frame to `target`, id `id`, asking `inner`; its answer (`ws_answer`).
async fn web_call(ws: &mut TestWs, id: &str, target: &str, inner: Value) -> Value {
    push(ws, json!({"type": "call", "id": id, "target": target,
                    "payload": {"type": "web_call", "payload": inner}})).await;
    super::ws_answer(ws, &json!(id)).await.0
}

/// The canvas page calls only `web_call`: any other verb is refused at once, on
/// any target (the canvas itself included); a `web_call` goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_canvas_socket_refuses_every_call_but_web_call() {
    let tmp = TempDir::new().unwrap();
    let port = free_port();
    let _kernel = stage(&tmp, port).await;
    let mut ws = open(port, "c").await;
    for (id, target, verb) in [("r1", "x", "poke"), ("r2", "c", "reflect"), ("r3", "x", "reflect")] {
        push(&mut ws, json!({"type": "call", "id": id, "target": target, "payload": {"type": verb}})).await;
        let (answer, _, _) = super::ws_answer(&mut ws, &json!(id)).await;
        assert_eq!(answer["type"], "reply", "{answer}");
        assert_eq!(answer["data"]["reason"], json!("not_allowed"), "{answer}");
        assert_eq!(answer["data"]["hint"], json!("the page calls only web_call"), "{answer}");
    }
    let ok = web_call(&mut ws, "w1", "c", json!({"type": "state"})).await;
    assert_eq!(ok["type"], "settle", "{ok}");
    assert_eq!(ok["data"], json!({"web": {"type": "state"}, "by": "c"}), "{ok}");
}

/// A `web_call` goes AS THE CANVAS: its own child answers (the leg holds no line
/// there), a sibling of the canvas is the unknown answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_canvas_socket_web_call_is_judged_as_the_canvas() {
    let tmp = TempDir::new().unwrap();
    let port = free_port();
    let _kernel = stage(&tmp, port).await;
    let mut ws = open(port, "c").await;
    let ok = web_call(&mut ws, "w1", "x", json!({"type": "hi", "n": 1})).await;
    assert_eq!(ok["type"], "settle", "{ok}");
    assert_eq!(ok["data"], json!({"web": {"type": "hi", "n": 1}, "by": "x"}), "{ok}");
    let no = web_call(&mut ws, "w2", "s", json!({"type": "hi"})).await;
    assert_eq!(no["data"]["reason"], json!(fantastic_kernel::refusal::UNKNOWN_AGENT), "{no}");
    // the same through the leg's own socket: the leg holds nothing on `x`
    let mut leg = open(port, &web_id(port)).await;
    let via_leg = web_call(&mut leg, "l1", "x", json!({"type": "hi"})).await;
    assert!(via_leg["data"].get("error").is_some(), "the leg is not the canvas: {via_leg}");
}

/// An opened nested canvas reaches its own subtree only: never its parent canvas,
/// never what sits beside it there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_nested_canvas_socket_does_not_reach_its_parent() {
    let tmp = TempDir::new().unwrap();
    let port = free_port();
    let _kernel = stage(&tmp, port).await;
    let mut ws = open(port, "c2").await;
    let ok = web_call(&mut ws, "w1", "y", json!({"type": "hi"})).await;
    assert_eq!(ok["data"]["by"], json!("y"), "{ok}");
    for (id, target) in [("w2", "c"), ("w3", "x"), ("w4", "s")] {
        let no = web_call(&mut ws, id, target, json!({"type": "hi"})).await;
        assert!(
            fantastic_kernel::refusal::error_text(&no["data"]).is_some(),
            "{target} is above or beside c2: {no}"
        );
        assert_ne!(no["data"]["by"], json!(target), "{no}");
    }
}

/// The connect-time auto-watch of the canvas runs as the canvas: what is emitted
/// on the canvas reaches its page as `{type:"event", src:<canvas>, payload}`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_canvas_socket_receives_the_canvas_emits() {
    let tmp = TempDir::new().unwrap();
    let port = free_port();
    let kernel = stage(&tmp, port).await;
    let mut ws = open(port, "c").await;
    // the auto-watch is the connection's first step: live once a later call answers
    let ok = web_call(&mut ws, "w1", "x", json!({"type": "hi"})).await;
    assert_eq!(ok["type"], "settle", "{ok}");
    fantastic_kernel::send::as_operator(kernel.emit(&AgentId::from("c"), json!({"type": "frame", "id": "x"}))).await;
    let read = async {
        loop {
            let t = match ws.next().await {
                Some(Ok(TMessage::Text(t))) => t,
                Some(Ok(_)) => continue,
                other => panic!("the socket ended: {other:?}"),
            };
            let f: Value = serde_json::from_str(&t).expect("json frame");
            if f["type"] == "event" && f["src"] == "c" && f["payload"]["type"] == "frame" {
                return f;
            }
        }
    };
    let ev = tokio::time::timeout(Duration::from_secs(10), read).await.expect("the canvas's emit in time");
    assert_eq!(ev["payload"], json!({"type": "frame", "id": "x"}), "{ev}");
}

/// A canvas page emits nothing and is no peer: `emit` and `hello` are dropped, and
/// the socket goes on answering.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_canvas_socket_drops_emit_and_hello() {
    let tmp = TempDir::new().unwrap();
    let port = free_port();
    let kernel = stage(&tmp, port).await;
    let reader = AgentId::from("x_reader");
    let mut rx = kernel.ensure_inbox(&reader);
    let w = fantastic_kernel::send::as_operator(kernel.watch(&AgentId::from("x"), reader.clone())).await;
    assert!(w.is_none(), "{w:?}");
    let mut ws = open(port, "c").await;
    push(&mut ws, json!({"type": "emit", "target": "x", "payload": {"type": "poke"}})).await;
    push(&mut ws, json!({"type": "hello", "guid": "g-canvas", "leg": "l"})).await;
    push(&mut ws, json!({"type": "state_subscribe", "src": "c"})).await;
    let ok = web_call(&mut ws, "w1", "x", json!({"type": "hi"})).await;
    assert_eq!(ok["type"], "settle", "the socket still answers: {ok}");
    let (frames, _) = super::drain_frames(&mut ws, 300).await;
    assert!(
        frames.iter().all(|f| f["type"] != "state_snapshot" && f["type"] != "error"),
        "nothing answered the dropped frames: {frames:?}"
    );
    let mut seen = Vec::new();
    while let Some(it) = rx.try_recv() {
        seen.push(it.payload["type"].clone());
    }
    assert!(!seen.contains(&json!("poke")), "the emit was dropped: {seen:?}");
    assert!(seen.contains(&json!("web_call")), "the web_call reached x: {seen:?}");
    assert!(
        !kernel.peer_rows().to_string().contains("g-canvas"),
        "the hello made no peer: {}",
        kernel.peer_rows()
    );
}

/// A socket on a host that is no canvas keeps the leg's rules: any verb the leg
/// may call goes on as the leg, and a kernel's `hello {guid, leg}` makes it a
/// peer; a `hello` without `leg` is refused (a page is no kernel).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_ws_bridge_leg_socket_is_unchanged() {
    let tmp = TempDir::new().unwrap();
    let port = free_port();
    let kernel = stage(&tmp, port).await;
    let mut ws = open(port, &web_id(port)).await;
    // the host is the leg's parent: no line needed for it
    push(&mut ws, json!({"type": "call", "id": "r1", "target": web_id(port), "payload": {"type": "reflect"}})).await;
    let (r, _, _) = super::ws_answer(&mut ws, &json!("r1")).await;
    assert_eq!(r["type"], "settle", "{r}");
    assert_eq!(r["data"]["id"], json!(web_id(port)), "{r}");
    push(&mut ws, json!({"type": "hello", "guid": "g-page", "id": "h0"})).await;
    let (bad, _, _) = super::ws_answer(&mut ws, &json!("h0")).await;
    assert_eq!(bad["type"], "error", "{bad}");
    assert_eq!(bad["arg"], json!("leg"), "{bad}");
    push(&mut ws, json!({"type": "hello", "guid": "g-far", "leg": "far_leg"})).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !kernel.peer_rows().to_string().contains("g-far") {
        assert!(tokio::time::Instant::now() < deadline, "no peer: {}", kernel.peer_rows());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}
