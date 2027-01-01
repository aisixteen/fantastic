//! ANY AGENT'S PAGE (`ws.rs` module doc): a socket opened on any agent — a canvas, or
//! any agent whose bundle declares a `renderer` — is one more socket on the leg. Its
//! frames run as the leg and reach exactly what the leg's `can` lines give; no host
//! (and no bundle) is special.
//!
//! The tree: `web_<port>` (the port makes the host's id unique) with its open leg `web_<port>_ws`, beside the canvas stand-in `c`
//! and its sibling `s`; `c` holds `x`. The leg holds the page's line, `c: {call:
//! [hi, reflect, watch]}` (the verbs pages may call, `hi` among them, `poke` not), and
//! the web host holds the same line (it caps its leg), as `canvas_ws` and `web` do in
//! the blueprint. Every stand-in is `Webby`, whose bundle declares a renderer.

use super::*;
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::Message as TMessage;

/// A canvas stand-in (this crate does not depend on the tui): a bundle like any other.
const CANVASSY: &str = "canvassy.tools";
/// A bundle with a web side.
const WEBBY: &str = "webby.tools";

fantastic_kernel::stand_in_verbs!(webby_verbs {
    Hi "hi" { n: Option<i64> },
    Poke "poke" {},
});

/// A stand-in with a web side: it declares a renderer, and its `hi` answers
/// `{hi: <n>, by: <id>}`.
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
            webby_verbs::Call::Hi(a) => json!({"hi": a.n, "by": id.as_str()}),
            webby_verbs::Call::Poke(_) => json!({"poked": id.as_str()}),
            webby_verbs::Call::Reflect(_) => json!({"sentence": "webby"}),
        }))
    }
}

/// An agent that takes a person's answer.
const ASKY: &str = "asky.tools";

fantastic_kernel::stand_in_verbs!(asky_verbs {
    Answer "answer_inquiry" {},
    Other "other" {},
});

/// A stand-in that holds a question: each verb answers `{page}`, the agent whose page the
/// kernel says made the call.
struct Asky;

#[async_trait::async_trait]
impl fantastic_kernel::Handler for Asky {
    type Call = asky_verbs::Call;
    fn name(&self) -> &str {
        "asky"
    }
    fn man(&self) -> &'static str {
        "A test stand-in that takes a person's answer."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        asky_verbs::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    async fn handle(
        &self,
        _id: &AgentId,
        _call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<fantastic_kernel::bundle::Reply, fantastic_kernel::bundle::BundleError> {
        let page = fantastic_kernel::inquiry::answering_page(kernel).await;
        Ok(Some(json!({"page": page.map(|p| p.0)})))
    }
}

/// The page's one line, on `c`.
fn page_line() -> Value {
    json!({"c": {"call": ["hi", "reflect", "watch"]}})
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
    kernel
        .bundles
        .register("web_ws.tools", fantastic_web_ws::WebWsBundle);
    kernel.bundles.register(CANVASSY, Webby);
    kernel.bundles.register(WEBBY, Webby);
    kernel.bundles.register(ASKY, Asky);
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
    fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(AgentId::from("kernel"), payload)],
    )
    .await
    .remove(0)
    .result
}

/// A web host id no other test of this process holds (the servers are process-wide).
fn web_id() -> String {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    format!(
        "web_page_{}",
        N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}

/// Stage the tree (module doc) and boot a web host on the port the OS gives it: the kernel,
/// that port and the host's id.
async fn stage(tmp: &TempDir) -> (Arc<Kernel>, u16, String) {
    let kernel = page_kernel(tmp);
    let web = web_id();
    let leg = format!("{web}_ws");
    for (parent, hm, id) in [
        ("kernel", CANVASSY, "c"),
        ("kernel", WEBBY, "s"),
        ("c", WEBBY, "x"),
    ] {
        let r = make(
            &kernel,
            json!({"parent_id": parent, "handler_module": hm, "id": id}),
        )
        .await;
        assert_eq!(r["id"], id, "{r}");
    }
    let w = make(
        &kernel,
        json!({"parent_id": "kernel", "handler_module": HANDLER_MODULE, "id": web,
                                  "port": ANY_PORT, "can": page_line()}),
    )
    .await;
    assert_eq!(w["id"], json!(web), "{w}");
    let l = make(
        &kernel,
        json!({"parent_id": web, "handler_module": "web_ws.tools", "id": leg,
                                  "can": leg_lines()}),
    )
    .await;
    assert_eq!(l["id"], json!(leg), "{l}");
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from(web.as_str()),
            json!({"type": "boot"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["running"], true, "boot: {r}");
    let port = bound(&kernel, &web).await;
    (kernel, port, web)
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
    ws.send(TMessage::Text(frame.to_string()))
        .await
        .expect("send");
}

/// A `call` frame to `target`, id `id`, carrying `payload`; its answer (`ws_answer`).
async fn call(ws: &mut TestWs, id: &str, target: &str, payload: Value) -> Value {
    push(
        ws,
        json!({"type": "call", "id": id, "target": target, "payload": payload}),
    )
    .await;
    super::ws_answer(ws, &json!(id)).await.0
}

/// A `hi` frame to `target`, the agent's own verb as the page calls it; its answer.
async fn hi(ws: &mut TestWs, id: &str, target: &str, n: Option<i64>) -> Value {
    call(ws, id, target, json!({"type": "hi", "n": n})).await
}

/// The page reaches what the leg's line gives: a listed verb (`hi`) and `reflect` on
/// `c`'s subtree go on (the plain `reflect`, composed by the kernel), a verb the line
/// does not list (`poke`) is refused by the kernel's gate, and an agent outside the
/// line is the unknown answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_reaches_what_the_legs_line_gives() {
    let tmp = TempDir::new().unwrap();
    let (_kernel, port, _) = stage(&tmp).await;
    let mut ws = open(port, "c").await;
    for (id, target) in [("w1", "c"), ("w2", "x")] {
        let ok = hi(&mut ws, id, target, Some(1)).await;
        assert_eq!(ok["type"], "settle", "{ok}");
        assert_eq!(ok["data"], json!({"hi": 1, "by": target}), "{ok}");
    }
    let read = call(&mut ws, "r1", "x", json!({"type": "reflect"})).await;
    assert_eq!(read["type"], "settle", "{read}");
    assert_eq!(read["data"]["sentence"], json!("webby"), "{read}");
    assert_eq!(
        read["data"]["id"],
        json!("x"),
        "the plain reflect is composed: {read}"
    );
    let poke = call(&mut ws, "p1", "x", json!({"type": "poke"})).await;
    assert!(
        fantastic_kernel::refusal::error_text(&poke["data"]).is_some(),
        "the line holds no poke: {poke}"
    );
    assert_ne!(poke["data"]["poked"], json!("x"), "{poke}");
    let no = hi(&mut ws, "w3", "s", None).await;
    assert_eq!(
        no["data"]["reason"],
        json!(fantastic_kernel::refusal::UNKNOWN_AGENT),
        "{no}"
    );
}

/// An answer is two frames (the ack, then the answer): the second one waited for the page's
/// receipt of the first, 40 ms a call (#1509). The fastest of ten says it, whatever else runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_leaves_without_waiting_for_the_pages_receipt() {
    let tmp = TempDir::new().unwrap();
    let (_kernel, port, host) = stage(&tmp).await;
    let mut ws = open(port, &host).await;
    // the first calls of a connection are acknowledged at once
    for n in 0..20 {
        hi(&mut ws, &format!("w{n}"), "c", None).await;
    }
    let mut fastest = Duration::MAX;
    for n in 0..10 {
        let asked = std::time::Instant::now();
        hi(&mut ws, &format!("h{n}"), "c", None).await;
        fastest = fastest.min(asked.elapsed());
    }
    assert!(fastest < Duration::from_millis(30), "{fastest:?}");
}

/// NO HOST IS SPECIAL: a page opened on any agent whose bundle declares a renderer
/// (the canvas stand-in `c`, the agent `x` under it, the sibling `s`) answers the
/// same calls the same way, as the leg.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_opened_on_any_renderer_agent_is_the_same_socket() {
    let tmp = TempDir::new().unwrap();
    let (_kernel, port, _) = stage(&tmp).await;
    assert!(fantastic_kernel::Handler::renderer(&Webby, &Map::new()).is_some());
    for host in ["c", "x", "s"] {
        let mut ws = open(port, host).await;
        let ok = hi(&mut ws, "w1", "x", None).await;
        assert_eq!(ok["data"], json!({"hi": null, "by": "x"}), "{host}: {ok}");
        let no = hi(&mut ws, "w2", "s", None).await;
        assert_eq!(
            no["data"]["reason"],
            json!(fantastic_kernel::refusal::UNKNOWN_AGENT),
            "{host}: {no}"
        );
    }
}

/// The connect-time auto-watch of the opened agent runs as the leg: what is emitted
/// on the canvas reaches its page as `{type:"event", src:<canvas>, payload}`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_receives_the_opened_agents_emits() {
    let tmp = TempDir::new().unwrap();
    let (kernel, port, _) = stage(&tmp).await;
    let mut ws = open(port, "c").await;
    // the auto-watch is the connection's first step: live once a later call answers
    let ok = hi(&mut ws, "w1", "x", None).await;
    assert_eq!(ok["type"], "settle", "{ok}");
    fantastic_kernel::send::as_operator(
        kernel.emit(&AgentId::from("c"), json!({"type": "frame", "id": "x"})),
    )
    .await;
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
    let ev = tokio::time::timeout(Duration::from_secs(10), read)
        .await
        .expect("the canvas's emit in time");
    assert_eq!(ev["payload"], json!({"type": "frame", "id": "x"}), "{ev}");
}

/// A kernel's `hello {guid, leg}` on a socket makes it a peer, whatever the host; a
/// `hello` without `leg` is refused (a page is no kernel).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_ws_bridge_leg_socket_is_unchanged() {
    let tmp = TempDir::new().unwrap();
    let (kernel, port, web) = stage(&tmp).await;
    let mut ws = open(port, &web).await;
    // the host is the leg's parent: its `$parent` line
    push(
        &mut ws,
        json!({"type": "call", "id": "r1", "target": web, "payload": {"type": "reflect"}}),
    )
    .await;
    let (r, _, _) = super::ws_answer(&mut ws, &json!("r1")).await;
    assert_eq!(r["type"], "settle", "{r}");
    assert_eq!(r["data"]["id"], json!(web), "{r}");
    push(
        &mut ws,
        json!({"type": "hello", "guid": "g-page", "id": "h0"}),
    )
    .await;
    let (bad, _, _) = super::ws_answer(&mut ws, &json!("h0")).await;
    assert_eq!(bad["type"], "error", "{bad}");
    assert_eq!(bad["arg"], json!("leg"), "{bad}");
    push(
        &mut ws,
        json!({"type": "hello", "guid": "g-far", "leg": "far_leg"}),
    )
    .await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !kernel.peer_rows().to_string().contains("g-far") {
        assert!(
            tokio::time::Instant::now() < deadline,
            "no peer: {}",
            kernel.peer_rows()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// WHOSE PAGE ANSWERED (#697): an `answer_inquiry` on a page's socket is known to its
/// holder as made on the page of the agent the socket was opened on, whichever that is;
/// the page's other calls are not noted, and neither is an answer on a socket that said a
/// kernel's `hello`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_is_known_by_the_page_it_was_given_on() {
    let tmp = TempDir::new().unwrap();
    let (kernel, port, web) = stage(&tmp).await;
    let made = make(
        &kernel,
        json!({"parent_id": "kernel", "handler_module": ASKY, "id": "q"}),
    )
    .await;
    assert_eq!(made["id"], json!("q"), "{made}");
    // the web host caps its leg: both hold the line
    for holder in [web.clone(), format!("{web}_ws")] {
        fantastic_kernel::test_support::grant(&kernel, &holder, "q", json!({"call": ["*"]}));
    }
    let answer = json!({"type": "answer_inquiry"});
    for host in ["q", "c"] {
        let mut ws = open(port, host).await;
        let r = call(&mut ws, "a1", "q", answer.clone()).await;
        assert_eq!(r["data"], json!({"page": host}), "{r}");
        let r = call(&mut ws, "o1", "q", json!({"type": "other"})).await;
        assert_eq!(r["data"], json!({"page": null}), "{host}: {r}");
    }
    // the same socket address, dialed by a kernel: its frames are read in order, so the
    // hello is in before the answer
    let mut ws = open(port, "q").await;
    push(
        &mut ws,
        json!({"type": "hello", "guid": "g-answers", "leg": "far_leg"}),
    )
    .await;
    let r = call(&mut ws, "a1", "q", answer).await;
    assert_eq!(r["data"], json!({"page": null}), "{r}");
}
