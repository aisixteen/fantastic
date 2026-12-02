//! ANY AGENT'S PAGE (`ws.rs` module doc): a socket opened on any agent — a canvas, or
//! any agent whose bundle declares a `renderer` — is one more socket on the leg. Its
//! frames run as the leg and reach exactly what the leg's `can` lines give; no host
//! (and no bundle) is special.
//!
//! The tree: `web_<port>` (the port makes the host's id unique, as `SERVERS` is one
//! map per process) with its open leg `web_<port>_ws`, beside the canvas stand-in `c`
//! and its sibling `s`; `c` holds `x`. The leg holds the page's line, `c: {call:
//! [web_call, reflect, watch]}`, and the web host holds the same line (it caps its
//! leg), as `canvas_ws` and `web` do in the blueprint. Every stand-in is `Webby`,
//! whose bundle declares a renderer.

use super::*;
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::Message as TMessage;

/// A canvas stand-in (this crate does not depend on the tui): a bundle like any other.
const CANVASSY: &str = "canvassy.tools";
/// A bundle with a web side.
const WEBBY: &str = "webby.tools";

fantastic_kernel::stand_in_verbs!(webby_verbs {
    WebCall "web_call" { payload: serde_json::Value },
    Poke "poke" {},
});

/// A stand-in with a web side: it declares a renderer, and its `web_call` answers
/// `{web: <payload>, by: <id>}`.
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
    fn renderer(&self, _record: &Map<String, Value>) -> Option<String> {
        Some("export function mount(ctx) {}".to_string())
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
            webby_verbs::Call::Reflect(_) => json!({"sentence": "webby"}),
        }))
    }
}

/// The page's one line, on `c`.
fn page_line() -> Value {
    json!({"c": {"call": ["web_call", "reflect", "watch"]}})
}

/// The leg's lines: the page's line, and its host (its parent).
fn leg_lines() -> Value {
    let mut lines = page_line();
    lines["$parent"] = json!({"call": ["*"]});
    lines
}

/// The kernel of these tests: web, its leg's bundle, and the stand-ins.
fn page_kernel(tmp: &TempDir) -> Arc<Kernel> {
    let mut kernel = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
        state_dir: tmp.path().join(".fantastic"),
        work_dir: tmp.path().to_path_buf(),
    });
    kernel.bundles.register(HANDLER_MODULE, WebBundle);
    kernel.bundles.register("web_ws.tools", fantastic_web_ws::WebWsBundle);
    kernel.bundles.register(CANVASSY, Webby);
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
    let kernel = page_kernel(tmp);
    let web = web_id(port);
    let leg = format!("{web}_ws");
    for (parent, hm, id) in [("kernel", CANVASSY, "c"), ("kernel", WEBBY, "s"), ("c", WEBBY, "x")] {
        let r = make(&kernel, json!({"parent_id": parent, "handler_module": hm, "id": id})).await;
        assert_eq!(r["id"], id, "{r}");
    }
    let w = make(&kernel, json!({"parent_id": "kernel", "handler_module": HANDLER_MODULE, "id": web,
                                  "port": port, "can": page_line()})).await;
    assert_eq!(w["id"], json!(web), "{w}");
    let l = make(&kernel, json!({"parent_id": web, "handler_module": "web_ws.tools", "id": leg,
                                  "ingress_rule": "allow_all_ingress", "can": leg_lines()})).await;
    assert_eq!(l["id"], json!(leg), "{l}");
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

/// A `call` frame to `target`, id `id`, carrying `payload`; its answer (`ws_answer`).
async fn call(ws: &mut TestWs, id: &str, target: &str, payload: Value) -> Value {
    push(ws, json!({"type": "call", "id": id, "target": target, "payload": payload})).await;
    super::ws_answer(ws, &json!(id)).await.0
}

/// A `web_call` frame to `target` asking `inner`; its answer.
async fn web_call(ws: &mut TestWs, id: &str, target: &str, inner: Value) -> Value {
    call(ws, id, target, json!({"type": "web_call", "payload": inner})).await
}

/// The page reaches what the leg's line gives: `web_call` and `reflect` on `c`'s
/// subtree go on (the plain `reflect`, composed by the kernel), a verb the line does
/// not hold is refused by the kernel's gate, and an agent outside the line is the
/// unknown answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_reaches_what_the_legs_line_gives() {
    let tmp = TempDir::new().unwrap();
    let port = free_port();
    let _kernel = stage(&tmp, port).await;
    let mut ws = open(port, "c").await;
    for (id, target) in [("w1", "c"), ("w2", "x")] {
        let ok = web_call(&mut ws, id, target, json!({"type": "hi", "n": 1})).await;
        assert_eq!(ok["type"], "settle", "{ok}");
        assert_eq!(ok["data"], json!({"web": {"type": "hi", "n": 1}, "by": target}), "{ok}");
    }
    let read = call(&mut ws, "r1", "x", json!({"type": "reflect"})).await;
    assert_eq!(read["type"], "settle", "{read}");
    assert_eq!(read["data"]["sentence"], json!("webby"), "{read}");
    assert_eq!(read["data"]["id"], json!("x"), "the plain reflect is composed: {read}");
    let poke = call(&mut ws, "p1", "x", json!({"type": "poke"})).await;
    assert!(fantastic_kernel::refusal::error_text(&poke["data"]).is_some(), "the line holds no poke: {poke}");
    assert_ne!(poke["data"]["poked"], json!("x"), "{poke}");
    let no = web_call(&mut ws, "w3", "s", json!({"type": "hi"})).await;
    assert_eq!(no["data"]["reason"], json!(fantastic_kernel::refusal::UNKNOWN_AGENT), "{no}");
}

/// NO HOST IS SPECIAL: a page opened on any agent whose bundle declares a renderer
/// (the canvas stand-in `c`, the agent `x` under it, the sibling `s`) answers the
/// same calls the same way, as the leg.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_opened_on_any_renderer_agent_is_the_same_socket() {
    let tmp = TempDir::new().unwrap();
    let port = free_port();
    let _kernel = stage(&tmp, port).await;
    assert!(fantastic_kernel::Handler::renderer(&Webby, &Map::new()).is_some());
    for host in ["c", "x", "s"] {
        let mut ws = open(port, host).await;
        let ok = web_call(&mut ws, "w1", "x", json!({"type": "hi"})).await;
        assert_eq!(ok["data"], json!({"web": {"type": "hi"}, "by": "x"}), "{host}: {ok}");
        let no = web_call(&mut ws, "w2", "s", json!({"type": "hi"})).await;
        assert_eq!(no["data"]["reason"], json!(fantastic_kernel::refusal::UNKNOWN_AGENT), "{host}: {no}");
    }
}

/// The connect-time auto-watch of the opened agent runs as the leg: what is emitted
/// on the canvas reaches its page as `{type:"event", src:<canvas>, payload}`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_receives_the_opened_agents_emits() {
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

/// A kernel's `hello {guid, leg}` on a socket makes it a peer, whatever the host; a
/// `hello` without `leg` is refused (a page is no kernel).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_ws_bridge_leg_socket_is_unchanged() {
    let tmp = TempDir::new().unwrap();
    let port = free_port();
    let kernel = stage(&tmp, port).await;
    let mut ws = open(port, &web_id(port)).await;
    // the host is the leg's parent: its `$parent` line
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
