//! Unit tests for this bundle crate.

use super::*;
use fantastic_kernel::Agent;
use fantastic_kernel::Item;
use serde_json::Map;
use std::time::Duration;
use tempfile::TempDir;

/// A web host's record asks for port 0 (#1071): the OS picks the port at the web's own bind,
/// so no parallel test or process can take it between a pick and the bind. The port it got is
/// read back from its `reflect` with [`bound`].
const ANY_PORT: u16 = 0;

/// The port web `web_id` bound at boot (its `reflect`), once it accepts connections.
async fn bound(kernel: &Arc<Kernel>, web_id: &str) -> u16 {
    let r = fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(AgentId::from(web_id), json!({"type": "reflect"}))],
    )
    .await
    .remove(0)
    .result;
    let port = r["port"]
        .as_u64()
        .and_then(|p| u16::try_from(p).ok())
        .filter(|p| *p != 0);
    let port = port.unwrap_or_else(|| panic!("{web_id} reflects no bound port: {r}"));
    wait_until_port_accepts(port).await;
    port
}

/// Build a kernel with web (+ optionally child surface bundles)
/// registered, with a root agent set as `kernel_state`.
fn mk_kernel(tmp: &TempDir, register_ws: bool, register_rest: bool) -> Arc<Kernel> {
    let mut kernel = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
        state_dir: tmp.path().join(".fantastic"),
        work_dir: tmp.path().to_path_buf(),
    });
    kernel.bundles.register(HANDLER_MODULE, WebBundle);
    if register_ws {
        kernel
            .bundles
            .register("web_ws.tools", fantastic_web_ws::WebWsBundle);
    }
    if register_rest {
        kernel
            .bundles
            .register("web_rest.tools", fantastic_web_rest::WebRestBundle);
    }
    // The file proxy and the stream verbs need a real SOURCE to talk to.
    kernel
        .bundles
        .register("file_bridge.tools", fantastic_file::FileBundle::default());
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

/// THE CAP (rule 6): a leg's line on a target outside the host's tree works only
/// as far as the host's own lines give there, and a line the operator writes over
/// the host's cap is trimmed. So the host takes each line of `can` (`$parent` names
/// the host itself, which needs none) BEFORE its leg is given it.
pub(super) fn host_holds(kernel: &Arc<Kernel>, web_id: &str, can: Value) {
    for (target, line) in can.as_object().cloned().unwrap_or_default() {
        if target != "$parent" {
            fantastic_kernel::test_support::grant(kernel, web_id, &target, line);
        }
    }
}

/// The host's copy of its legs' lines, written after them (a line the host did not
/// hold when the leg was made was trimmed: use [`host_holds`] first for those).
pub(super) fn host_holds_legs_lines(kernel: &Arc<Kernel>, web_id: &str) {
    let Some(web) = kernel.resolve_target(web_id) else {
        return;
    };
    for leg in web.child_ids() {
        let Some(a) = kernel.resolve_target(leg.as_str()) else {
            continue;
        };
        let rec = a.record();
        let Some(lines) = rec.meta.get("can").and_then(Value::as_object) else {
            continue;
        };
        for (target, line) in lines {
            if target != "$parent" {
                fantastic_kernel::test_support::grant(kernel, web_id, target, line.clone());
            }
        }
    }
}

/// Wait briefly for the bound listener to start accepting. Reduces
/// flake on slow CI machines without padding fast runs.
async fn wait_until_port_accepts(port: u16) {
    use tokio::net::TcpStream;
    for _ in 0..50 {
        if TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// `web` alone (no web_ws child) must NOT expose `/<id>/ws`. The
/// dynamic-mount step is a no-op when there are no children to query,
/// so the surface-less router 404s on the WS path.
#[tokio::test]
async fn web_alone_has_no_ws_endpoint() {
    let tmp = TempDir::new().unwrap();
    let kernel = mk_kernel(&tmp, false, false);
    let web_id = "web_alone";

    // create + boot web
    let create_reply = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({
                "type": "create_agent", "parent_id": "kernel",
                "handler_module": HANDLER_MODULE,
                "id": web_id,
                "port": ANY_PORT,
            }),
        )],
    )
    .await
    .remove(0)
    .result;
    assert!(
        create_reply.get("error").is_none(),
        "create: {create_reply}"
    );
    host_holds_legs_lines(&kernel, web_id);
    let boot_reply = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from(web_id), json!({"type": "boot"}))],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(boot_reply["running"], true, "boot: {boot_reply}");
    let port = bound(&kernel, web_id).await;

    // HTTP GET on /<id>/ws should NOT 101-upgrade; should 404.
    let url = format!("http://127.0.0.1:{port}/{web_id}/ws");
    let resp = reqwest::Client::new()
        .get(&url)
        .send()
        .await
        .expect("http get");
    assert_eq!(
        resp.status().as_u16(),
        404,
        "expected 404 on bare web's /ws"
    );

    // cleanup
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from(web_id), json!({"type": "stop"}))],
    )
    .await
    .remove(0)
    .result;
}

/// `web` + `web_ws` child: WS endpoint live at `/<web_id>/ws` after boot.
#[tokio::test]
async fn web_with_ws_child_serves_ws() {
    use futures_util::SinkExt;
    use tokio_tungstenite::tungstenite::Message as TMessage;

    let tmp = TempDir::new().unwrap();
    let kernel = mk_kernel(&tmp, true, false);
    let web_id = "web_with_ws";

    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({
                "type": "create_agent", "parent_id": "kernel",
                "handler_module": HANDLER_MODULE,
                "id": web_id,
                "port": ANY_PORT,
            }),
        )],
    )
    .await
    .remove(0)
    .result;
    host_holds(&kernel, web_id, json!({"kernel_state": {"call": ["*"]}}));
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel"),
            json!({
                "type": "create_agent", "parent_id": web_id,
                "handler_module": "web_ws.tools",
                "id": "wws_child",
                // A line's target is a LITERAL id or `$parent` — `"*"` is
                // never a target, only a verb wildcard.
                "can": {"$parent": {"call": ["watch"]}, "kernel_state": {"call": ["*"]}},
            }),
        )],
    )
    .await
    .remove(0)
    .result;
    host_holds_legs_lines(&kernel, web_id);
    let boot_reply = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from(web_id), json!({"type": "boot"}))],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(boot_reply["running"], true, "boot: {boot_reply}");
    let port = bound(&kernel, web_id).await;

    // Open a WS to /<web_id>/ws and round-trip a `call` frame.
    let url = format!("ws://127.0.0.1:{port}/{web_id}/ws");
    let (mut ws, _resp) = tokio_tungstenite::connect_async(&url)
        .await
        .expect("ws connect");
    let frame = json!({"type": "call", "target": "kernel", "payload": {"type": "reflect", "tree": "ids"}, "id": "x1"});
    ws.send(TMessage::Text(frame.to_string()))
        .await
        .expect("ws send");
    // the ack, then the settle (#795)
    let (v, _, _) = ws_answer(&mut ws, &json!("x1")).await;
    assert_eq!(v["type"], "settle", "{v}");
    assert_eq!(v["id"], "x1");
    assert!(v["data"]["tree"].is_array(), "{v}");

    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from(web_id), json!({"type": "stop"}))],
    )
    .await
    .remove(0)
    .result;
}

/// `web` + `web_rest` child: POST endpoint live at `/<rest_id>/<target>`.
#[tokio::test]
async fn web_with_rest_child_serves_rest() {
    let tmp = TempDir::new().unwrap();
    let kernel = mk_kernel(&tmp, false, true);
    let web_id = "web_with_rest";
    let rest_id = "wr_child";

    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({
                "type": "create_agent", "parent_id": "kernel",
                "handler_module": HANDLER_MODULE,
                "id": web_id,
                "port": ANY_PORT,
            }),
        )],
    )
    .await
    .remove(0)
    .result;
    host_holds(&kernel, web_id, json!({"kernel_state": {"call": ["*"]}}));
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel"),
            json!({
                "type": "create_agent",
                "parent_id": web_id,
                "handler_module": "web_rest.tools",
                "id": rest_id,
                // Deny-all: an inbound relay dispatches browser calls into the
                // kernel AS ITSELF — its `can` says WHERE into the kernel it
                // lands. This test POSTs to `kernel_state`.
                "can": {"kernel_state": {"call": ["*"]}},
            }),
        )],
    )
    .await
    .remove(0)
    .result;
    host_holds_legs_lines(&kernel, web_id);
    let boot_reply = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from(web_id), json!({"type": "boot"}))],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(boot_reply["running"], true, "boot: {boot_reply}");
    let port = bound(&kernel, web_id).await;

    // A WATCHER OF THE LEG, before the POST: the settle is told there (#795)
    let reader = AgentId::from("rest_settle_reader");
    let mut inbox = kernel.ensure_inbox(&reader);
    let w =
        fantastic_kernel::send::as_operator(kernel.watch(&AgentId::from(rest_id), reader.clone()))
            .await;
    assert!(w.is_none(), "watch the leg: {w:?}");

    let url = format!("http://127.0.0.1:{port}/{rest_id}/kernel_state");
    let resp = reqwest::Client::new()
        .post(&url)
        .header("Content-Type", "application/json")
        .body(r#"{"type": "reflect", "tree": "ids"}"#)
        .send()
        .await
        .expect("http post");
    assert!(resp.status().is_success(), "status: {}", resp.status());
    // THE POST ANSWERS ITS ACK only
    let ack: Value = resp.json().await.expect("body json");
    assert_eq!(
        ack["status"], "accepted",
        "the POST's body is the ack: {ack}"
    );
    let pid = ack["pid"]
        .as_i64()
        .unwrap_or_else(|| panic!("the ack names its pid: {ack}"));
    assert!(ack.get("tree").is_none(), "no result in the ack: {ack}");
    // THE SETTLE rides the leg's own stream, naming the pid
    let settle = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let it = inbox.recv().await.expect("the reader is open");
            if it.payload["type"] == "settle" {
                return it.payload;
            }
        }
    })
    .await
    .expect("the settle in time (hang guard)");
    assert_eq!(settle["re"], json!(pid), "{settle}");
    assert_eq!(settle["status"], "completed", "{settle}");
    assert!(settle["data"]["tree"].is_array(), "the result: {settle}");
    assert_eq!(
        settle.as_object().unwrap().keys().collect::<Vec<_>>(),
        ["type", "re", "status", "data"],
        "the settle's shape"
    );

    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from(web_id), json!({"type": "stop"}))],
    )
    .await
    .remove(0)
    .result;
}

// ── The WS frame loop ──────────────────────────────────────────────
//
// One wire shape for both directions:
//
//     text   : the JSON envelope
//     binary : [4B BE hdr_len][header JSON + `_binary_path`][raw blob]
//
// There is NO chunked-upload protocol any more, and
// the `upload_id`/`chunk_index`/`total_chunks` frames were a
// second, incompatible dialect nothing else on the wire spoke. A big upload is
// a big binary frame, or a `write_stream` per offset.

/// Stage a web + web_ws on `port`. `open_leg` gives the web_ws child its own
/// lines — WITHOUT them every frame it is handed is refused by the kernel, which
/// is what a bare leg means everywhere else in this kernel.
async fn stage_web_with_ws_leg(tmp: &TempDir, web_id: &str, open_leg: bool) -> (Arc<Kernel>, u16) {
    let kernel = mk_kernel(tmp, true, false);
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({
                "type": "create_agent", "parent_id": "kernel",
                "handler_module": HANDLER_MODULE,
                "id": web_id,
                "port": ANY_PORT,
            }),
        )],
    )
    .await
    .remove(0)
    .result;
    let mut ws_rec = json!({
        "type": "create_agent",
        "parent_id": web_id,
        "handler_module": "web_ws.tools", "can": {"$parent": {"call": ["watch"]}},
        "id": format!("{web_id}_ws"),
    });
    if open_leg {
        // The leg is the SENDER of every frame now, so it needs its own lines,
        // wired by an operator. A line's target is a LITERAL id, never `"*"`.
        ws_rec["can"] = json!({"kernel_state": {"call": ["*"]}, "$parent": {"call": ["*"]}});
        host_holds(&kernel, web_id, ws_rec["can"].clone());
    }
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from("kernel"), ws_rec)],
    )
    .await
    .remove(0)
    .result;
    host_holds_legs_lines(&kernel, web_id);
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from(web_id), json!({"type": "boot"}))],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["running"], true, "boot: {r}");
    let port = bound(&kernel, web_id).await;
    (kernel, port)
}

/// The common case: an OPEN leg.
pub(crate) async fn stage_web_with_ws(tmp: &TempDir, web_id: &str) -> (Arc<Kernel>, u16) {
    stage_web_with_ws_leg(tmp, web_id, true).await
}

/// Build a binary WS frame: 4B big-endian header_len + JSON header + blob.
fn build_binary_frame(header: &Value, blob: &[u8]) -> Vec<u8> {
    let hdr_bytes = serde_json::to_vec(header).expect("serialize header");
    let mut out = Vec::with_capacity(4 + hdr_bytes.len() + blob.len());
    out.extend_from_slice(&(hdr_bytes.len() as u32).to_be_bytes());
    out.extend_from_slice(&hdr_bytes);
    out.extend_from_slice(blob);
    out
}

/// A binary frame's header AS IT CROSSED the wire — `_binary_path` still in it,
/// the key order kept.
fn wire_head(wire: &[u8]) -> Value {
    let h = u32::from_be_bytes([wire[0], wire[1], wire[2], wire[3]]) as usize;
    serde_json::from_slice(&wire[4..4 + h]).expect("a JSON header")
}

type TestWs =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Collect every frame the server emits during a short window, text and binary.
async fn drain_frames(ws: &mut TestWs, window_ms: u64) -> (Vec<Value>, Vec<Vec<u8>>) {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::Message as TMessage;
    let (mut text, mut binary) = (Vec::new(), Vec::new());
    let deadline = tokio::time::Instant::now() + Duration::from_millis(window_ms);
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_millis(100), ws.next()).await {
            Ok(Some(Ok(TMessage::Text(t)))) => {
                if let Ok(v) = serde_json::from_str::<Value>(&t) {
                    text.push(v);
                }
            }
            Ok(Some(Ok(TMessage::Binary(b)))) => binary.push(b),
            Ok(Some(_)) | Err(_) => {}
            Ok(None) => break,
        }
    }
    (text, binary)
}

/// A WS CALL'S ANSWER (#795): frames read until the one that answers the call `id` —
/// its `settle` event (`{type: "event", payload: {type: "settle", re: <id>, …}}`), whose
/// `reply` (the ACK) must have come first, or a `reply`/`error` that is not an ack (a
/// refusal at launch answers alone). Returns that frame RE-ROOTED as `{type:
/// "settle"|"reply"|"error", id, status?, data, secret?}`, the body of a binary settle
/// with its path from `data`, and every other frame read before it (text heads). The
/// bound is a hang guard: it fails.
pub(crate) async fn ws_answer(
    ws: &mut TestWs,
    id: &Value,
) -> (Value, Option<fantastic_kernel::Blob>, Vec<Value>) {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::Message as TMessage;
    let mut before = Vec::new();
    let mut acked = false;
    let read = async {
        loop {
            let (head, body) = match ws.next().await {
                Some(Ok(TMessage::Text(t))) => {
                    (serde_json::from_str::<Value>(&t).expect("json frame"), None)
                }
                Some(Ok(TMessage::Binary(b))) => {
                    let f = fantastic_io_bridge::codec::decode_binary_frame(&b)
                        .expect("a binary frame");
                    (
                        f.head,
                        f.path.map(|p| fantastic_kernel::Blob::new(p, f.body)),
                    )
                }
                Some(Ok(_)) => continue,
                other => panic!("the socket ended before the answer: {other:?} after {before:?}"),
            };
            let p = &head["payload"];
            if head["type"] == "event"
                && head.get("src").is_none()
                && p["type"] == "settle"
                && &p["re"] == id
            {
                assert!(
                    acked,
                    "the settle came before its ack: {head} after {before:?}"
                );
                let mut out =
                    json!({"type": "settle", "id": id, "status": p["status"], "data": p["data"]});
                if let Some(m) = p.get("secret") {
                    out["secret"] = m.clone();
                }
                let body = body
                    .and_then(|b| b.under("payload"))
                    .and_then(|b| b.under("data"));
                return (out, body, before);
            }
            if matches!(head["type"].as_str(), Some("reply" | "error")) && &head["id"] == id {
                if head["type"] == "reply"
                    && head
                        .get("data")
                        .is_some_and(fantastic_io_bridge::inbound::is_ack)
                {
                    acked = true;
                    continue;
                }
                let body = body.and_then(|b| b.under("data"));
                return (head, body, before);
            }
            before.push(head);
        }
    };
    tokio::time::timeout(Duration::from_secs(30), read)
        .await
        .expect("the call's answer in time (hang guard)")
}

/// The raw BINARY settle frame of the WS call `id`, as it crossed the wire (its ack
/// read first). The bound is a hang guard: it fails.
pub(crate) async fn ws_binary_settle(ws: &mut TestWs, id: &Value) -> Vec<u8> {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::Message as TMessage;
    let read = async {
        let mut acked = false;
        loop {
            match ws.next().await {
                Some(Ok(TMessage::Text(t))) => {
                    let f: Value = serde_json::from_str(&t).expect("json");
                    if f["type"] == "reply" && &f["id"] == id {
                        assert!(
                            f.get("data")
                                .is_some_and(fantastic_io_bridge::inbound::is_ack),
                            "not an ack: {f}"
                        );
                        acked = true;
                    }
                }
                Some(Ok(TMessage::Binary(b))) => {
                    let h = wire_head(&b);
                    if h["payload"]["type"] == "settle" && &h["payload"]["re"] == id {
                        assert!(acked, "the settle came before its ack");
                        return b;
                    }
                }
                Some(Ok(_)) => {}
                other => panic!("the socket ended: {other:?}"),
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(30), read)
        .await
        .expect("the binary settle in time (hang guard)")
}

/// THE REST LEG'S SETTLES, watched in process (#795): a POST answers its ACK, and
/// the leg tells the call's result on its own watch stream as `{type: "settle", re:
/// <pid>, status, data}` (a reply body rides with it, at its slot of `data`). Made
/// BEFORE the POST, so no settle is missed.
pub(crate) struct RestSettles {
    inbox: fantastic_kernel::inbox::InboxReceiver,
}

impl RestSettles {
    pub(crate) async fn new(kernel: &Arc<Kernel>, leg: &str) -> Self {
        let reader = AgentId::from(format!("rest_settles_{leg}").as_str());
        let inbox = kernel.ensure_inbox(&reader);
        let w =
            fantastic_kernel::send::as_operator(kernel.watch(&AgentId::from(leg), reader)).await;
        assert!(w.is_none(), "watch the REST leg {leg}: {w:?}");
        Self { inbox }
    }

    /// The settle of the call `ack` acked (a POST's body): `(data, body at its slot
    /// of data)`. A refusal at launch (no pid) is its own answer. The bound is a hang
    /// guard: it fails.
    pub(crate) async fn of(&mut self, ack: &Value) -> (Value, Option<fantastic_kernel::Blob>) {
        if !fantastic_io_bridge::inbound::is_ack(ack) {
            return (ack.clone(), None);
        }
        let pid = ack["pid"].clone();
        let read = async {
            loop {
                let it = self.inbox.recv().await.expect("the reader is open");
                if it.payload["type"] == "settle" && it.payload["re"] == pid {
                    let body = it.body.and_then(|b| b.under("data"));
                    return (it.payload["data"].clone(), body);
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(30), read)
            .await
            .expect("the settle in time (hang guard)")
    }
}

/// Send a raw WS message and drain what comes back.
async fn round_trip(
    ws: &mut TestWs,
    msg: tokio_tungstenite::tungstenite::Message,
) -> (Vec<Value>, Vec<Vec<u8>>) {
    use futures_util::SinkExt;
    ws.send(msg).await.expect("send");
    drain_frames(ws, 800).await
}

/// Create a file_bridge child of the root, open for reads and writes, and give
/// the WS leg its line on it — the leg is the sender of every frame now, so its
/// own line is what makes a browser fetch reach disk at all.
async fn make_file_bridge(kernel: &Arc<Kernel>, id: &str, root: &std::path::Path, leg: &str) {
    let r = fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(
            AgentId::from("kernel"),
            json!({
                "type": "create_agent",
                "parent_id": "kernel",
                "handler_module": "file_bridge.tools", "allow": ["."],
                "id": id,
                "root": root.to_string_lossy(),
            }),
        )],
    )
    .await
    .remove(0)
    .result;
    assert!(r.get("error").is_none(), "create file_bridge: {r}");
    let lines = json!({"kernel_state": {"call": ["*"]}, id: {"call": ["*"]}});
    // its host first, which caps it
    if let Some(host) = kernel.resolve_target(leg).and_then(|a| a.parent_id.clone()) {
        host_holds(kernel, host.as_str(), lines.clone());
    }
    let g = fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(
            AgentId::from("kernel"),
            json!({"type": "update_agent", "id": leg, "can": lines}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert!(g.get("error").is_none(), "grant the leg: {g}");
}

/// A binary frame is an ordinary envelope plus a body at
/// A TEXT `call` carrying `write_stream` rides the binary channel for the reply
/// shape, but its `bytes` key is the CLIENT'S JSON value — it is only
/// overwritten with `payload[field] = body` on a binary frame. So a string
/// there is `missing_arg` and an absent key is an empty chunk. Rust stripped the
/// key on both, so `{"bytes": "xyz"}` wrote 0 bytes and answered success.
#[tokio::test]
async fn a_text_write_stream_keeps_the_clients_bytes_value() {
    use tokio_tungstenite::tungstenite::Message as TMessage;
    let tmp = TempDir::new().unwrap();
    let web_id = "web_ws_text_bytes";
    let (kernel, port) = stage_web_with_ws(&tmp, web_id).await;
    let files = tmp.path().join("files");
    std::fs::create_dir_all(&files).unwrap();
    make_file_bridge(&kernel, "fb_txt", &files, "web_ws_text_bytes_ws").await;

    let url = format!("ws://127.0.0.1:{port}/{web_id}/ws");
    let (mut ws, _) = tokio_tungstenite::connect_async(&url)
        .await
        .expect("ws connect");

    // A JSON STRING where raw bytes belong — refused, nothing written.
    let frame = json!({
        "type": "call", "target": "fb_txt", "id": "s1",
        "payload": {"type": "write_stream", "path": "t.txt", "offset": 0, "bytes": "xyz"},
    });
    {
        use futures_util::SinkExt;
        ws.send(TMessage::Text(frame.to_string()))
            .await
            .expect("send");
    }
    let (reply, _, _) = ws_answer(&mut ws, &json!("s1")).await;
    assert_eq!(
        reply["data"]["error"], "write_stream: unknown argument 'bytes'",
        "{reply}"
    );
    assert_eq!(reply["data"]["reason"], "bad_arg", "{reply}");
    assert_eq!(reply["data"]["arg"], "bytes", "{reply}");
    assert!(!files.join("t.txt").exists(), "the refusal still wrote");

    // NO key at all: an empty chunk.
    let frame = json!({
        "type": "call", "target": "fb_txt", "id": "s2",
        "payload": {"type": "write_stream", "path": "t2.txt", "offset": 0},
    });
    {
        use futures_util::SinkExt;
        ws.send(TMessage::Text(frame.to_string()))
            .await
            .expect("send");
    }
    let (reply, _, _) = ws_answer(&mut ws, &json!("s2")).await;
    assert_eq!(reply["data"]["written"], 0, "{reply}");
    assert_eq!(reply["data"]["size"], 0, "{reply}");

    stop(&kernel, web_id).await;
}

/// `_binary_path` — routed by `type` exactly like a text frame, with the frame
/// `id` naming the execution and the blob reaching the target's binary
/// channel.
#[tokio::test]
async fn binary_ws_frame_routes_like_a_text_call() {
    use tokio_tungstenite::tungstenite::Message as TMessage;
    let tmp = TempDir::new().unwrap();
    let web_id = "web_bin_route";
    let (kernel, port) = stage_web_with_ws(&tmp, web_id).await;
    let files = tmp.path().join("files");
    std::fs::create_dir_all(&files).unwrap();
    make_file_bridge(&kernel, "fb_bin", &files, "web_bin_route_ws").await;

    let url = format!("ws://127.0.0.1:{port}/{web_id}/ws");
    let (mut ws, _) = tokio_tungstenite::connect_async(&url)
        .await
        .expect("ws connect");

    let blob = vec![7u8; 10_240];
    let header = json!({
        "type": "call", "target": "fb_bin", "id": "w1",
        "payload": {"type": "write_stream", "path": "x.bin", "truncate": true},
        "_binary_path": ["payload", "bytes"],
    });
    {
        use futures_util::SinkExt;
        ws.send(TMessage::Binary(build_binary_frame(&header, &blob)))
            .await
            .expect("send");
    }
    let (reply, _, _) = ws_answer(&mut ws, &json!("w1")).await;
    assert_eq!(reply["type"], "settle", "{reply}");
    assert_eq!(reply["data"]["written"], 10_240, "{reply}");
    assert_eq!(
        std::fs::read(files.join("x.bin")).expect("the blob landed"),
        blob
    );

    // A TEXT `read_stream` call answers a BINARY frame whose head keeps
    // `bytes: null` in its fixed position and names it last.
    let frame = json!({
        "type": "call", "target": "fb_bin", "id": "r1",
        "payload": {"type": "read_stream", "path": "x.bin", "offset": 0, "length": 4096},
    });
    {
        use futures_util::SinkExt;
        ws.send(TMessage::Text(frame.to_string()))
            .await
            .expect("send");
    }
    // its SETTLE is the binary frame (#795), the body at `["payload", "data", "bytes"]`
    let wire = ws_binary_settle(&mut ws, &json!("r1")).await;
    let wire = &wire;
    let head = wire_head(wire);
    assert_eq!(head["type"], "event");
    assert_eq!(head["payload"]["re"], "r1");
    assert_eq!(head["_binary_path"], json!(["payload", "data", "bytes"]));
    assert_eq!(head["payload"]["data"]["bytes"], Value::Null);
    let body = fantastic_io_bridge::codec::decode_binary_frame(wire)
        .expect("well-formed")
        .body;
    let keys: Vec<&str> = head["payload"]["data"]
        .as_object()
        .expect("data is an object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        vec![
            "path",
            "offset",
            "bytes",
            "next_offset",
            "eof",
            "size",
            "origin"
        ],
        "the key order, `bytes` nulled IN PLACE"
    );
    assert_eq!(body, vec![7u8; 4096]);

    stop(&kernel, web_id).await;
}

/// Every undecodable frame gets the ONE frame error and the socket
/// SURVIVES — a 3-byte binary frame, a header length past the end, JSON that is
/// not an object, a `_binary_path` that cannot be placed, and the old
/// dotted-string spelling of one (not a list of steps).
#[tokio::test]
async fn malformed_frames_answer_the_frame_error_and_keep_the_socket() {
    use tokio_tungstenite::tungstenite::Message as TMessage;
    let tmp = TempDir::new().unwrap();
    let web_id = "web_bad_frames";
    let (kernel, port) = stage_web_with_ws(&tmp, web_id).await;
    let url = format!("ws://127.0.0.1:{port}/{web_id}/ws");
    let (mut ws, _) = tokio_tungstenite::connect_async(&url)
        .await
        .expect("ws connect");

    let expect_error = |frames: &[Value], what: &str| {
        let f = frames
            .iter()
            .find(|f| f["type"] == "error")
            .unwrap_or_else(|| panic!("{what}: no error frame in {frames:?}"));
        assert_eq!(
            *f,
            json!({
                "type": "error",
                "error": "frame: frame must be a well-formed call/emit/watch envelope",
                "reason": "bad_arg",
                "arg": "frame",
            }),
            "{what}"
        );
    };

    let (t, _) = round_trip(&mut ws, TMessage::Text(String::new())).await;
    expect_error(&t, "empty text");
    let (t, _) = round_trip(&mut ws, TMessage::Text("[1]".into())).await;
    expect_error(&t, "a JSON array");
    let (t, _) = round_trip(&mut ws, TMessage::Text("\"call\"".into())).await;
    expect_error(&t, "a JSON string");
    let (t, _) = round_trip(&mut ws, TMessage::Binary(vec![0, 1, 2])).await;
    expect_error(&t, "a 3-byte binary frame");
    let (t, _) = round_trip(&mut ws, TMessage::Binary(vec![0xFF, 0xFF, 0xFF, 0xFF, 1])).await;
    expect_error(&t, "a header length past the end");
    let bad_path = json!({
        "type": "call", "target": "kernel", "id": "bp",
        "payload": {}, "_binary_path": ["payload", "nope", "deep"],
    });
    let (t, _) = round_trip(
        &mut ws,
        TMessage::Binary(build_binary_frame(&bad_path, b"x")),
    )
    .await;
    expect_error(&t, "an unplaceable _binary_path");
    let dotted = json!({
        "type": "call", "target": "kernel", "id": "bd",
        "payload": {"bytes": null}, "_binary_path": "payload.bytes",
    });
    let (t, _) = round_trip(&mut ws, TMessage::Binary(build_binary_frame(&dotted, b"x"))).await;
    expect_error(&t, "the old dotted _binary_path");

    // THE SOCKET SURVIVED all seven: an ordinary call still answers.
    let good =
        json!({"type": "call", "target": "kernel", "id": "ok", "payload": {"type": "reflect"}});
    let (t, _) = round_trip(&mut ws, TMessage::Text(good.to_string())).await;
    assert!(
        t.iter().any(|f| f["id"] == "ok" && f["type"] == "reply"),
        "the socket died on a bad frame: {t:?}"
    );

    stop(&kernel, web_id).await;
}

/// An open leg DOES auto-watch the host, and every frame runs as the LEG,
/// not as the operator — so an agent that does not accept the leg is refused
/// over the socket.
#[tokio::test]
async fn open_leg_autowatches_and_calls_run_as_the_leg() {
    use tokio_tungstenite::tungstenite::Message as TMessage;
    let tmp = TempDir::new().unwrap();
    let web_id = "web_open_ws";
    let (kernel, port) = stage_web_with_ws(&tmp, web_id).await;
    // The leg holds its host only: a line on the root would reach every agent of
    // the tree, the private one included.
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel"),
            json!({"type": "update_agent", "id": format!("{web_id}_ws"),
                   "can": {"$parent": {"call": ["*"]}}}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert!(r.get("error").is_none(), "{r}");
    // A private agent: nothing may call it.
    let r = fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(
            AgentId::from("kernel"),
            json!({
                "type": "create_agent", "parent_id": "kernel",
                "handler_module": "web_ws.tools", "can": {"$parent": {"call": ["watch"]}}, "id": "private_one",
            }),
        )])
        .await
        .remove(0)
        .result;
    assert!(r.get("error").is_none(), "{r}");

    let url = format!("ws://127.0.0.1:{port}/{web_id}/ws");
    let (mut ws, _) = tokio_tungstenite::connect_async(&url)
        .await
        .expect("ws connect");
    tokio::time::sleep(Duration::from_millis(150)).await;

    fantastic_kernel::send::as_operator(kernel.emit(
        &AgentId::from(web_id),
        json!({"type": "output", "data": "hi"}),
    ))
    .await;
    let (t, _) = drain_frames(&mut ws, 600).await;
    assert!(
        t.iter().any(|f| f["type"] == "event"),
        "an open leg must auto-watch the host: {t:?}"
    );
    // Every mirrored event names the agent it came from — the name the socket
    // watched — so a bridge on the other end re-emits only what it subscribed to.
    let ev = t.iter().find(|f| f["type"] == "event").unwrap();
    assert_eq!(ev["src"], json!(web_id), "{ev}");
    assert_eq!(
        ev.as_object().unwrap().keys().collect::<Vec<_>>(),
        ["type", "src", "payload"]
    );

    let frame = json!({"type": "call", "target": "private_one", "id": "p1", "payload": {"type": "reflect"}});
    {
        use futures_util::SinkExt;
        ws.send(TMessage::Text(frame.to_string()))
            .await
            .expect("send");
    }
    let (reply, _, _) = ws_answer(&mut ws, &json!("p1")).await;
    // a denial is the unknown answer
    assert_eq!(
        reply["data"]["reason"], "unknown_agent",
        "a WS call ran with more authority than the leg: {reply}"
    );

    stop(&kernel, web_id).await;
}

/// `target` defaults to `""` (never the URL host), `payload` to
/// `{}`, and the frame `id` is echoed RAW — an int id comes back an int.
#[tokio::test]
async fn call_frame_without_id_or_payload_replies_exactly() {
    use tokio_tungstenite::tungstenite::Message as TMessage;
    let tmp = TempDir::new().unwrap();
    let web_id = "web_frame_defaults";
    let (kernel, port) = stage_web_with_ws(&tmp, web_id).await;
    let url = format!("ws://127.0.0.1:{port}/{web_id}/ws");
    let (mut ws, _) = tokio_tungstenite::connect_async(&url)
        .await
        .expect("ws connect");

    // No target at all: `""` is sent, which the kernel refuses — the URL
    // host is NEVER substituted.
    {
        use futures_util::SinkExt;
        ws.send(TMessage::Text(json!({"type": "call"}).to_string()))
            .await
            .expect("send");
    }
    // the ack echoes the absent id as `""`, and the leg's refusal is the settle
    let (reply, _, _) = ws_answer(&mut ws, &json!("")).await;
    assert_eq!(reply["id"], "", "an absent id echoes as the empty string");
    assert!(
        reply["data"]["error"]
            .as_str()
            .is_some_and(|e| e.contains("item.target")),
        "{reply}"
    );

    // A non-string id is echoed VERBATIM and names no execution.
    let frame =
        json!({"type": "call", "target": "kernel", "id": 7, "payload": {"type": "reflect"}});
    {
        use futures_util::SinkExt;
        ws.send(TMessage::Text(frame.to_string()))
            .await
            .expect("send");
    }
    // the ack echoes the raw id, and the settle names it as its `re`
    let (reply, _, _) = ws_answer(&mut ws, &json!(7)).await;
    assert_eq!(reply["type"], "settle", "{reply}");
    assert!(
        reply["data"]["id"].is_string(),
        "a non-string id must still dispatch: {reply}"
    );

    stop(&kernel, web_id).await;
}

/// A CALL FRAME IS ASYNC (#795): its `reply` carries the ACK `{pid, status:
/// "accepted"}`, and its result follows as `{type: "event", payload: {type: "settle",
/// re: <frame id>, status, data}}` on this connection — never before the ack.
#[tokio::test]
async fn a_call_frame_answers_its_ack_then_its_settle_event() {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message as TMessage;
    let tmp = TempDir::new().unwrap();
    let web_id = "web_ack_settle";
    let (kernel, port) = stage_web_with_ws(&tmp, web_id).await;
    let url = format!("ws://127.0.0.1:{port}/{web_id}/ws");
    let (mut ws, _) = tokio_tungstenite::connect_async(&url)
        .await
        .expect("ws connect");
    let frame = json!({"type": "call", "target": "kernel", "id": "as-1", "payload": {"type": "reflect", "tree": "ids"}});
    ws.send(TMessage::Text(frame.to_string()))
        .await
        .expect("send");
    let mut seen: Vec<Value> = Vec::new();
    let settle = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let Some(Ok(TMessage::Text(t))) = ws.next().await else {
                continue;
            };
            let f: Value = serde_json::from_str(&t).expect("json");
            seen.push(f.clone());
            if f["type"] == "event"
                && f["payload"]["type"] == "settle"
                && f["payload"]["re"] == "as-1"
            {
                return f;
            }
        }
    })
    .await
    .expect("the settle in time (hang guard)");
    let ack_at = seen
        .iter()
        .position(|f| f["type"] == "reply" && f["id"] == "as-1")
        .unwrap_or_else(|| panic!("no ack: {seen:?}"));
    assert!(
        ack_at < seen.len() - 1,
        "the ack comes before the settle: {seen:?}"
    );
    let ack = &seen[ack_at]["data"];
    assert_eq!(ack["status"], "accepted", "{ack}");
    assert!(ack["pid"].is_i64(), "{ack}");
    let p = &settle["payload"];
    assert_eq!(p["status"], "completed", "{settle}");
    assert!(
        p["data"]["tree"].is_array(),
        "the result rides the settle: {settle}"
    );
    assert!(
        settle.get("src").is_none(),
        "a settle is told to the connection, not an agent's event: {settle}"
    );
    // THE FRAME ID NAMES NOTHING: a named execution keeps its whole result in the
    // ledger, and a page's reads are re-sent on every redraw
    let rows = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel"),
            json!({"type": "ledger"}),
        )],
    )
    .await
    .remove(0)
    .result["executions"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let row = rows
        .iter()
        .find(|r| r["id"] == ack["pid"])
        .unwrap_or_else(|| panic!("the call has a ledger row: {rows:?}"));
    assert_eq!(row["named"], json!(false), "{row}");
    stop(&kernel, web_id).await;
}

// ── /_assets/* — vendored third-party web deps ─────────────────────
//
// Three.js + xterm + addon-fit are bundled and served at top-level
// URLs so canvas/terminal WebView surfaces don't need CDN access.
// These tests boot the HTTP layer + hit each asset URL with reqwest
// and verify content-type + non-empty body + immutable cache header.

/// The BINARY leg of the REST surface (octet-stream body).
/// An octet POST of a file_bridge `edit` carries
/// the patch in the raw body and the envelope on `X-Fantastic-Payload`; the
/// reply is JSON `{edited:true}`. A `read_stream` returns an OCTET reply whose
/// body is the raw file bytes and whose `X-Fantastic-Payload` header carries the
/// rest of the envelope. Never base64.
#[tokio::test]
async fn web_rest_octet_leg_edit_and_read_stream() {
    // Kernel with web + web_rest + file_bridge registered.
    let tmp = TempDir::new().unwrap();
    let mut kernel = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
        state_dir: tmp.path().join(".fantastic"),
        work_dir: tmp.path().to_path_buf(),
    });
    kernel.bundles.register(HANDLER_MODULE, WebBundle);
    kernel
        .bundles
        .register("web_rest.tools", fantastic_web_rest::WebRestBundle);
    kernel
        .bundles
        .register("file_bridge.tools", fantastic_file::FileBundle::default());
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

    // The file_bridge clamps its root under the kernel's running dir, which the
    // bundle derives from the root agent's `.fantastic` parent = `tmp`. Seed a
    // text file at `tmp/served/greeting.txt`.
    let served = tmp.path().join("served");
    std::fs::create_dir_all(&served).unwrap();
    std::fs::write(served.join("greeting.txt"), "hello world\n").unwrap();

    let web_id = "web_octet";
    let rest_id = "wr_octet";
    let fb_id = "fb_octet";

    // web host.
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({
                "type": "create_agent", "parent_id": "kernel",
                "handler_module": HANDLER_MODULE, "id": web_id, "port": ANY_PORT,
            }),
        )],
    )
    .await
    .remove(0)
    .result;
    // file_bridge — OPEN (its own io-bridge gate) + accept the REST surface as a
    // caller (two-sided call gate: ingress side).
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({
                "type": "create_agent", "parent_id": "kernel_state",
                "handler_module": "file_bridge.tools", "allow": ["."], "id": fb_id,
                "root": "served",
            }),
        )],
    )
    .await
    .remove(0)
    .result;
    // web_rest child — may reach the file_bridge (egress side).
    host_holds(&kernel, web_id, json!({fb_id: {"call": ["*"]}}));
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel"),
            json!({
                "type": "create_agent", "parent_id": web_id,
                "handler_module": "web_rest.tools", "id": rest_id,
                "can": {fb_id: {"call": ["*"]}},
            }),
        )],
    )
    .await
    .remove(0)
    .result;
    host_holds_legs_lines(&kernel, web_id);
    let boot_reply = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from(web_id), json!({"type": "boot"}))],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(boot_reply["running"], true, "boot: {boot_reply}");
    let port = bound(&kernel, web_id).await;

    let url = format!("http://127.0.0.1:{port}/{rest_id}/{fb_id}");
    let client = reqwest::Client::new();
    let mut settles = RestSettles::new(&kernel, rest_id).await;

    // ── edit: the patch rides the raw octet body ─────────────────────────
    let patch = "<<<<<<< SEARCH\nhello world\n=======\ngoodbye world\n>>>>>>> REPLACE\n";
    let resp = client
        .post(&url)
        .header("Content-Type", "application/octet-stream")
        .header(
            "X-Fantastic-Payload",
            r#"{"type":"edit","edits":[{"path":"greeting.txt","hunks":1}]}"#,
        )
        .body(patch)
        .send()
        .await
        .expect("octet patch post");
    assert!(
        resp.status().is_success(),
        "patch status: {}",
        resp.status()
    );
    // The POST answers its ACK as JSON; the result is the leg's settle (#795).
    let ct = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    assert!(ct.starts_with("application/json"), "patch reply ct: {ct}");
    let ack: Value = resp.json().await.expect("patch ack json");
    let (pbody, none) = settles.of(&ack).await;
    assert!(none.is_none(), "an edit answers no bytes");
    assert_eq!(pbody["edited"], true, "patch reply: {pbody}");
    assert_eq!(pbody["edits"][0]["hunks"], 1, "patch reply: {pbody}");

    // ── read_stream: its settle carries the raw (patched) file bytes ──────
    let resp = client
        .post(&url)
        .header("Content-Type", "application/octet-stream")
        .header(
            "X-Fantastic-Payload",
            r#"{"type":"read_stream","path":"greeting.txt"}"#,
        )
        .body(Vec::<u8>::new())
        .send()
        .await
        .expect("octet read_stream post");
    assert!(resp.status().is_success(), "read status: {}", resp.status());
    let ack: Value = resp.json().await.expect("read ack json");
    let (env, body) = settles.of(&ack).await;
    // the envelope is the settle's data; the ONE bytes field rides beside it, raw
    let body = body.expect("the settle carries the read's bytes");
    assert_eq!(
        body.path,
        vec![fantastic_kernel::Step::from("bytes")],
        "the bytes field"
    );
    assert_eq!(env["path"], "greeting.txt", "reply envelope: {env}");
    assert_eq!(env["bytes"], Value::Null, "the slot holds no copy: {env}");
    // The body is the raw file bytes — reflects the applied patch, never base64.
    assert_eq!(&body.bytes[..], b"goodbye world\n", "read_stream body");

    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from(web_id), json!({"type": "stop"}))],
    )
    .await
    .remove(0)
    .result;
}

/// A host whose record asks for port `0` binds the port the OS gives and reports it on
/// `reflect`, so nobody probes for a free port first.
#[tokio::test]
async fn a_host_asked_for_port_zero_reports_the_port_it_bound() {
    let tmp = TempDir::new().unwrap();
    let kernel = mk_kernel(&tmp, false, false);
    let web_id = "web_port_zero";
    let made = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "create_agent", "parent_id": "kernel",
                   "handler_module": HANDLER_MODULE, "id": web_id, "port": 0}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(made["id"], web_id, "{made}");
    let mut bound = 0;
    for _ in 0..100 {
        let r = fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(AgentId::from(web_id), json!({"type": "reflect"}))],
        )
        .await
        .remove(0)
        .result;
        bound = r["port"].as_u64().unwrap_or(0);
        if bound > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        bound > 0,
        "reflect must report the bound port, not the 0 asked for"
    );
    wait_until_port_accepts(bound as u16).await;
    // the host writes the port it got to its own record, from the bind
    let mut held = 0;
    for _ in 0..100 {
        held = read_port(&AgentId::from(web_id), &kernel).map_or(0, u64::from);
        if held == bound {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(held, bound, "the record's port is the bound one");
    stop(&kernel, web_id).await;
}

/// A port already taken: the boot settles with the bind's refusal, says no "listening" and no
/// `running: true`, and `reflect` says it is not running.
#[tokio::test]
async fn a_boot_on_a_taken_port_settles_with_the_binds_refusal() {
    let taken = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("a port");
    let port = taken.local_addr().expect("its address").port();
    let tmp = TempDir::new().unwrap();
    let kernel = mk_kernel(&tmp, false, false);
    let web_id = "web_taken_port";
    fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "create_agent", "parent_id": "kernel",
                   "handler_module": HANDLER_MODULE, "id": web_id, "port": port}),
        )],
    )
    .await;
    let booted = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from(web_id), json!({"type": "boot"}))],
    )
    .await
    .remove(0);
    assert_eq!(
        booted.status,
        fantastic_kernel::Status::Failed,
        "{}",
        booted.result
    );
    let error = booted.result["error"].as_str().unwrap_or_default();
    assert!(
        error.contains(&format!("cannot listen on 127.0.0.1:{port}")),
        "{}",
        booted.result
    );
    assert_ne!(booted.result["running"], json!(true));
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from(web_id), json!({"type": "reflect"}))],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["running"], json!(false), "{r}");
    drop(taken);
}

/// A REST leg with its lines dispatches, reflect routes included.
#[tokio::test]
async fn open_rest_leg_dispatches_including_the_reflect_routes() {
    let tmp = TempDir::new().unwrap();
    let kernel = mk_kernel(&tmp, false, true);
    let web_id = "web_open_rest";
    let rest_id = "wr_open";

    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "create_agent", "parent_id": "kernel",
                   "handler_module": HANDLER_MODULE, "id": web_id, "port": ANY_PORT}),
        )],
    )
    .await
    .remove(0)
    .result;
    host_holds(
        &kernel,
        web_id,
        json!({"kernel_state": {"call": ["*"]}, "kernel": {"call": ["*"]}}),
    );
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel"),
            json!({"type": "create_agent", "parent_id": web_id,
                   "handler_module": "web_rest.tools", "id": rest_id,
                   "can": {"kernel_state": {"call": ["*"]}, "kernel": {"call": ["*"]}}}),
        )],
    )
    .await
    .remove(0)
    .result;
    host_holds_legs_lines(&kernel, web_id);
    let boot_reply = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from(web_id), json!({"type": "boot"}))],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(boot_reply["running"], true, "boot: {boot_reply}");
    let port = bound(&kernel, web_id).await;

    let client = reqwest::Client::new();
    let resp = client
        .get(format!("http://127.0.0.1:{port}/{rest_id}/_reflect"))
        .send()
        .await
        .expect("http get");
    assert_eq!(
        resp.status().as_u16(),
        200,
        "an open leg must serve reflect"
    );
    let body: Value = resp.json().await.expect("body json");
    assert_eq!(body["id"], "kernel_state", "reflect body: {body}");

    let resp = client
        .get(format!(
            "http://127.0.0.1:{port}/{rest_id}/_reflect/kernel_state"
        ))
        .send()
        .await
        .expect("http get");
    assert_eq!(resp.status().as_u16(), 200);

    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from(web_id), json!({"type": "stop"}))],
    )
    .await
    .remove(0)
    .result;
}

/// Finished call handles are pruned, so a long-lived socket cannot grow the
/// pending vector without bound (#135). The handles still running are kept —
/// they are exactly what `teardown` has to abort on disconnect.
#[tokio::test]
async fn finished_call_handles_are_pruned_before_the_next_push() {
    // THE TABLE IS THE LIVENESS TRUTH now: a frame handler is a registered task,
    // so pruning asks the kernel what is still running rather than polling a
    // JoinHandle. The bound is the same one this test always pinned — a
    // dashboard polling `status` once a second must not accumulate a handle per
    // call for the life of the socket.
    let kernel = std::sync::Arc::new(fantastic_kernel::Kernel::new());
    let agent = AgentId::from("web_track");
    let pending: std::sync::Mutex<Vec<fantastic_kernel::TaskId>> =
        std::sync::Mutex::new(Vec::new());

    for _ in 0..50 {
        let t = kernel.spawn_task(&agent, "ws_call", async {});
        // Let it finish, then push: the NEXT push must prune it.
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        crate::ws::track_call(&kernel, &pending, t);
        tokio::task::yield_now().await;
    }
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    let live = kernel.spawn_task(&agent, "ws_call", std::future::pending::<()>());
    crate::ws::track_call(&kernel, &pending, live);
    let held = pending.lock().unwrap().len();
    assert!(held <= 2, "pending grew unbounded: {held} ids held");

    // The one still running is KEPT — pruning must not drop what a disconnect
    // has to cancel.
    assert_eq!(held, 1, "the in-flight id was pruned away");
    assert!(kernel.tasks.contains(&live));
    kernel.cancel_task(&live).await;
}

// ═══ batch 6 ═══════════════════════════════════

/// Stage one `web` host with an OPEN `web_rest` child and an OPEN
/// `file_bridge` rooted at `<tmp>/served`, booted and accepting. The shape
/// every HTTP-envelope twin below needs.
pub(crate) async fn stage_host(tmp: &TempDir, web_id: &str, rest_id: &str, fb_id: &str) -> (Arc<Kernel>, u16) {
    let mut kernel = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
        state_dir: tmp.path().join(".fantastic"),
        work_dir: tmp.path().to_path_buf(),
    });
    kernel.bundles.register(HANDLER_MODULE, WebBundle);
    kernel
        .bundles
        .register("web_rest.tools", fantastic_web_rest::WebRestBundle);
    kernel
        .bundles
        .register("web_ws.tools", fantastic_web_ws::WebWsBundle);
    kernel
        .bundles
        .register("file_bridge.tools", fantastic_file::FileBundle::default());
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

    let served = tmp.path().join("served");
    std::fs::create_dir_all(&served).unwrap();
    std::fs::write(served.join("hello.txt"), "hello world\n").unwrap();
    std::fs::write(served.join("empty.txt"), "").unwrap();
    std::fs::write(served.join("doc.pdf"), b"%PDF-1.4\n").unwrap();
    std::fs::write(served.join("na\u{ef}ve.txt"), "naive!\n").unwrap();

    for item in [
        json!({"type": "create_agent", "parent_id": "kernel",
               "handler_module": HANDLER_MODULE, "id": web_id, "port": ANY_PORT}),
        json!({"type": "create_agent", "parent_id": "kernel_state",
               "handler_module": "file_bridge.tools", "allow": ["."], "id": fb_id, "root": "served"}),
        json!({"type": "update_agent", "id": web_id, "can": {"$parent": {"call": ["*"]},
               "kernel_state": {"call": ["*"]}, "kernel": {"call": ["*"]}, fb_id: {"call": ["*"]}}}),
        json!({"type": "create_agent", "parent_id": web_id,
               "handler_module": "web_rest.tools", "id": rest_id,
               "can": {"kernel_state": {"call": ["*"]}, "kernel": {"call": ["*"]}, fb_id: {"call": ["*"]}}}),
    ] {
        let reply = fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(AgentId::from("kernel_state"), item)],
        )
        .await
        .remove(0)
        .result;
        assert!(reply.get("error").is_none(), "stage: {reply}");
    }
    host_holds_legs_lines(&kernel, web_id);
    let boot = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from(web_id), json!({"type": "boot"}))],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(boot["running"], true, "boot: {boot}");
    let port = bound(&kernel, web_id).await;
    (kernel, port)
}

/// The file proxy types through the `mimetypes` table, with
/// `; charset=utf-8` added on `text/*` and octet-stream for a miss.
#[test]
fn file_proxy_content_type_follows_the_mimetypes_table() {
    assert_eq!(mimetypes::content_type("doc.pdf"), "application/pdf");
    assert_eq!(
        mimetypes::content_type("a/b/note.txt"),
        "text/plain; charset=utf-8"
    );
    assert_eq!(
        mimetypes::content_type("page.HTML"),
        "text/html; charset=utf-8"
    );
    assert_eq!(
        mimetypes::content_type("style.css"),
        "text/css; charset=utf-8"
    );
    assert_eq!(mimetypes::content_type("data.json"), "application/json");
    assert_eq!(mimetypes::content_type("logo.png"), "image/png");
    assert_eq!(mimetypes::content_type("logo.svg"), "image/svg+xml");
    assert_eq!(mimetypes::content_type("halftone.webp"), "image/webp");
    // an ENCODING suffix names the compression, not the type
    assert_eq!(mimetypes::content_type("dump.tar.gz"), "application/x-tar");
    // a compound suffix rewrites first
    assert_eq!(mimetypes::content_type("pack.tgz"), "application/x-tar");
    // unknown and extension-less both fall back
    assert_eq!(
        mimetypes::content_type("blob.zzz"),
        "application/octet-stream"
    );
    assert_eq!(
        mimetypes::content_type("README"),
        "application/octet-stream"
    );
}

/// Every server→client text frame is JSON with
/// `, `/`: ` separators and ASCII escaping,
/// so `·` and `↑` leave escaped, not as raw UTF-8.
#[test]
fn event_frame_bytes_use_spaced_separators_and_ascii_escapes() {
    let frame =
        json!({"type": "event", "payload": {"text": "[reply to 128 · files reflect · ↑126]"}});
    assert_eq!(
        fantastic_io_bridge::codec::encode_frame(&frame),
        "{\"type\": \"event\", \"payload\": {\"text\": \"[reply to 128 \\u00b7 files reflect \\u00b7 \\u2191126]\"}}"
    );
}

/// Freeze the clock: from here on only `tokio::time::advance` moves it. The task that
/// always yields keeps the runtime from idling, which would advance it by itself.
pub(crate) fn hold_clock() {
    tokio::time::pause();
    tokio::spawn(async {
        loop {
            tokio::task::yield_now().await;
        }
    });
}

/// Move the held clock on by `by` and let the server react to it.
pub(crate) async fn pass_time(by: Duration) {
    tokio::time::advance(by).await;
    for _ in 0..2000 {
        tokio::task::yield_now().await;
    }
}

/// The next item of `ty` on `rx` while the clock is held, within 5 s of real time.
pub(crate) async fn next_held(rx: &mut fantastic_kernel::inbox::InboxReceiver, ty: &str) -> Value {
    let end = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        while let Some(item) = rx.try_recv() {
            if item.payload["type"] == json!(ty) {
                return item.into_payload();
            }
        }
        assert!(std::time::Instant::now() < end, "no `{ty}` in time");
        tokio::task::yield_now().await;
    }
}

/// A ping with no pong by the next tick closes the socket `1011 keepalive ping
/// timeout`, also when that tick runs less late than the ping's own did (#1329).
#[tokio::test]
async fn server_pings_and_closes_1011_without_pong() {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::Message as TMessage;
    let tmp = TempDir::new().unwrap();
    let web_id = "web_keepalive";
    let (kernel, port) = stage_web_with_ws(&tmp, web_id).await;
    let leg = AgentId::from(format!("{web_id}_ws").as_str());
    let watcher = AgentId::from("leg_watcher");
    let mut rx = kernel.ensure_inbox(&watcher);
    fantastic_kernel::send::as_operator(kernel.watch(&leg, watcher.clone())).await;
    hold_clock();
    // never read before the close: a read would answer the ping
    let (mut ws, _) =
        tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/{web_id}/ws"))
            .await
            .expect("ws connect");
    next_held(&mut rx, "socket_open").await;
    // the interval's first tick, at once: a timer fires in whole milliseconds
    pass_time(Duration::from_millis(2)).await;

    // the ping goes out 4 ms late, the next tick runs 2 ms late
    pass_time(Duration::from_millis(20_002)).await;
    pass_time(Duration::from_millis(19_998)).await;
    next_held(&mut rx, "socket_closed").await;
    let mut pings = 0;
    let close = loop {
        match ws.next().await.expect("a close frame").expect("a frame") {
            TMessage::Ping(_) => pings += 1,
            TMessage::Close(f) => break f.expect("a code"),
            _ => {}
        }
    };
    assert_eq!(pings, 1);
    assert_eq!(u16::from(close.code), 1011);
    assert_eq!(close.reason, "keepalive ping timeout");
}

/// The route table is the baked routes (no `/`).
/// There is no `/<id>/` server-side render, no `/transport.js`, no
/// `/_assets/*` vendored JS, no `/favicon.ico`.
#[tokio::test]
async fn render_route_is_absent() {
    let tmp = TempDir::new().unwrap();
    let (kernel, port) = stage_host(&tmp, "web_d11", "wr_d11", "fb_d11").await;
    let client = reqwest::Client::new();
    for gone in [
        "/",
        "/web_d11/",
        "/transport.js",
        "/favicon.ico",
        "/favicon.png",
        "/_assets/three.module.js",
        "/_assets/xterm.min.js",
    ] {
        let resp = client
            .get(format!("http://127.0.0.1:{port}{gone}"))
            .send()
            .await
            .expect("get");
        assert_eq!(resp.status().as_u16(), 404, "{gone} must not be a route");
    }
    // The baked routes that remain DO serve — `/` is not one of them: the host
    // renders nothing of its own.
    for kept in ["/_assets/favicon.png"] {
        let resp = client
            .get(format!("http://127.0.0.1:{port}{kept}"))
            .send()
            .await
            .expect("get");
        assert_eq!(resp.status().as_u16(), 200, "{kept} must serve");
    }
    let resp = client
        .get(format!("http://127.0.0.1:{port}/fb_d11/file/hello.txt"))
        .send()
        .await
        .expect("get");
    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(
        resp.headers()["content-type"],
        "text/plain; charset=utf-8",
        "A11.10: the mimetypes table types the proxy"
    );
    assert_eq!(resp.text().await.unwrap(), "hello world\n");
    stop(&kernel, "web_d11").await;
}

/// An unmatched path is FastAPI's `{"detail":"Not Found"}`, a
/// path that matches under another method is `405` with that route's `Allow`
/// and FastAPI's `{"detail":"Method Not Allowed"}`, and a trailing slash that
/// would match after toggling is a `307` carrying the `Host`.
#[tokio::test]
async fn unmatched_paths_and_methods_answer_fastapi_json() {
    let tmp = TempDir::new().unwrap();
    let (kernel, port) = stage_host(&tmp, "web_404", "rest", "fb_404").await;
    let client = reqwest::Client::new();

    let resp = client
        .get(format!("http://127.0.0.1:{port}/nope"))
        .send()
        .await
        .expect("get");
    assert_eq!(resp.status().as_u16(), 404);
    assert_eq!(resp.headers()["content-type"], "application/json");
    let body = resp.text().await.unwrap();
    assert_eq!(body, r#"{"detail":"Not Found"}"#);
    assert_eq!(body.len(), 22, "the body is 22 bytes");

    // `/rest/files` is mounted POST-only: every other method is 405 allow: POST.
    for method in [
        reqwest::Method::GET,
        reqwest::Method::PUT,
        reqwest::Method::HEAD,
        reqwest::Method::OPTIONS,
    ] {
        let resp = client
            .request(
                method.clone(),
                format!("http://127.0.0.1:{port}/rest/kernel_state"),
            )
            .send()
            .await
            .expect("req");
        assert_eq!(resp.status().as_u16(), 405, "{method} on a POST route");
        assert_eq!(resp.headers()["allow"], "POST");
        assert_eq!(resp.headers()["content-type"], "application/json");
        assert_eq!(resp.headers()["content-length"], "31");
        if method != reqwest::Method::HEAD {
            assert_eq!(
                resp.text().await.unwrap(),
                r#"{"detail":"Method Not Allowed"}"#
            );
        }
    }
    // HEAD on a GET route is 405 too — FastAPI's APIRoute adds no implicit HEAD.
    let resp = client
        .request(
            reqwest::Method::HEAD,
            format!("http://127.0.0.1:{port}/rest/_reflect/kernel_state"),
        )
        .send()
        .await
        .expect("head");
    assert_eq!(resp.status().as_u16(), 405);
    assert_eq!(resp.headers()["allow"], "GET");

    // `/rest/` toggles to `/rest`, which matches nothing → 404.
    let resp = client
        .get(format!("http://127.0.0.1:{port}/rest/"))
        .send()
        .await
        .expect("get");
    assert_eq!(resp.status().as_u16(), 404);
    assert_eq!(resp.text().await.unwrap(), r#"{"detail":"Not Found"}"#);
    stop(&kernel, "web_404").await;
}

/// An ordered walk: `POST /rest/_reflect` hits the POST
/// route's `{target_id}` (the literal `_reflect` GET route is a different
/// method, so it cannot shadow it), and a trailing slash redirects `307`.
#[tokio::test]
async fn post_to_reflect_literal_dispatches_to_that_target() {
    let tmp = TempDir::new().unwrap();
    let (kernel, port) = stage_host(&tmp, "web_ord", "rest", "fb_ord").await;
    let client = reqwest::Client::new();
    let mut settles = RestSettles::new(&kernel, "rest").await;

    let resp = client
        .post(format!("http://127.0.0.1:{port}/rest/_reflect"))
        .header("content-type", "application/json")
        .body(r#"{"type":"reflect"}"#)
        .send()
        .await
        .expect("post");
    assert_eq!(
        resp.status().as_u16(),
        200,
        "a reflect dispatches to target `_reflect`"
    );
    let ack: Value = resp.json().await.expect("json");
    let (body, _) = settles.of(&ack).await;
    assert_eq!(
        body["reason"], "unknown_agent",
        "the target named `_reflect` does not exist: {body}"
    );
    stop(&kernel, "web_ord").await;
}

/// `GET /rest/_reflect/kernel_state/` toggles to a matching route, so the host
/// answers `307` with an absolute `location` built from the `Host` header and
/// the query string carried through. `content-length: 0`.
#[tokio::test]
async fn trailing_slash_answers_307_with_location() {
    let tmp = TempDir::new().unwrap();
    let (kernel, port) = stage_host(&tmp, "web_307", "rest", "fb_307").await;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let resp = client
        .get(format!(
            "http://127.0.0.1:{port}/rest/_reflect/kernel_state/?tree=none"
        ))
        .send()
        .await
        .expect("get");
    assert_eq!(resp.status().as_u16(), 307);
    assert_eq!(
        resp.headers()["location"],
        format!("http://127.0.0.1:{port}/rest/_reflect/kernel_state?tree=none")
    );
    assert_eq!(resp.headers()["content-length"], "0");
    stop(&kernel, "web_307").await;
}

/// No request-body limit: axum's 2 MiB `DefaultBodyLimit` refused a
/// 3 MB write that must answer `written: 3000000`.
#[tokio::test]
async fn rest_post_accepts_bodies_over_2mb() {
    let tmp = TempDir::new().unwrap();
    let (kernel, port) = stage_host(&tmp, "web_big", "rest", "fb_big").await;
    let mut settles = RestSettles::new(&kernel, "rest").await;
    let blob = vec![b'x'; 3_000_000];
    let resp = reqwest::Client::new()
        .post(format!("http://127.0.0.1:{port}/rest/fb_big"))
        .header("content-type", "application/octet-stream")
        .header(
            "x-fantastic-payload",
            r#"{"type":"write_stream","path":"big.bin","truncate":true}"#,
        )
        .body(blob)
        .send()
        .await
        .expect("post");
    assert_eq!(resp.status().as_u16(), 200);
    let ack: Value = resp.json().await.expect("json");
    let (body, _) = settles.of(&ack).await;
    assert_eq!(body["written"], 3_000_000, "body: {body}");
    stop(&kernel, "web_big").await;
}

/// Shared teardown.
pub(crate) async fn stop(kernel: &Arc<Kernel>, web_id: &str) {
    let _ = fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(AgentId::from(web_id), json!({"type": "stop"}))],
    )
    .await
    .remove(0)
    .result;
}

/// The response header BLOCK, in a fixed order: `date`,
/// then `server`, then the handler's own headers, then
/// `content-length`, then `content-type`. Read off the raw socket, because that
/// is where order lives.
#[tokio::test]
async fn rest_response_header_order_is_fixed() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let tmp = TempDir::new().unwrap();
    let (kernel, port) = stage_host(&tmp, "web_hdr", "rest", "fb_hdr").await;

    async fn header_names(port: u16, request: &str) -> (String, Vec<String>) {
        let mut sock = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .expect("connect");
        sock.write_all(request.as_bytes()).await.expect("write");
        let mut buf = Vec::new();
        loop {
            let mut chunk = [0u8; 1024];
            let n = sock.read(&mut chunk).await.expect("read");
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
            if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                break;
            }
        }
        let text = String::from_utf8_lossy(&buf).into_owned();
        let head = text.split("\r\n\r\n").next().unwrap_or("").to_string();
        let mut lines = head.split("\r\n");
        let status = lines.next().unwrap_or("").to_string();
        let names = lines
            .filter(|l| !l.is_empty())
            .map(|l| l.split(':').next().unwrap_or("").to_ascii_lowercase())
            .collect();
        (status, names)
    }

    // JSON reply: date, server, content-length, content-type.
    let (status, names) = header_names(
        port,
        &format!(
            "POST /rest/kernel_state HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\ncontent-type: application/json\r\ncontent-length: 22\r\n\r\n{{\"type\":\"list_agents\"}}"
        ),
    )
    .await;
    assert!(status.starts_with("HTTP/1.1 200"), "{status}");
    assert_eq!(names, ["date", "server", "content-length", "content-type"]);

    // 405: date, server, allow, content-length, content-type.
    let (status, names) = header_names(
        port,
        &format!("GET /rest/kernel_state HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"),
    )
    .await;
    assert!(status.starts_with("HTTP/1.1 405"), "{status}");
    assert_eq!(
        names,
        ["date", "server", "allow", "content-length", "content-type"]
    );

    // an octet REQUEST is answered with its JSON ack too (#795: a reply's bytes ride
    // the settle on the leg's stream): date, server, content-length, content-type.
    let (status, names) = header_names(
        port,
        &format!(
            "POST /rest/fb_hdr HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\ncontent-type: application/octet-stream\r\nx-fantastic-payload: {{\"type\":\"read_stream\",\"path\":\"hello.txt\"}}\r\ncontent-length: 0\r\n\r\n"
        ),
    )
    .await;
    assert!(status.starts_with("HTTP/1.1 200"), "{status}");
    assert_eq!(names, ["date", "server", "content-length", "content-type"]);
    stop(&kernel, "web_hdr").await;
}

/// A reply that is null (a handler with no answer) is `204`: the header block is
/// `date`, `server` only, with no `content-length` and no `content-type`.
#[test]
fn a_null_reply_is_204_with_date_and_server_only() {
    let resp = crate::handlers::json_reply(Value::Null);
    assert_eq!(resp.status(), axum::http::StatusCode::NO_CONTENT);
    let names: Vec<&str> = resp.headers().keys().map(|k| k.as_str()).collect();
    assert_eq!(names.len(), 2, "{names:?}");
    assert!(
        resp.headers().contains_key("date") && resp.headers().contains_key("server"),
        "{names:?}"
    );
    assert!(
        resp.headers().get("content-length").is_none()
            && resp.headers().get("content-type").is_none(),
        "{names:?}"
    );
}

/// The octet leg's header contract.
#[tokio::test]
async fn octet_leg_header_contract_is_exact() {
    let tmp = TempDir::new().unwrap();
    let (kernel, port) = stage_host(&tmp, "web_oct", "rest", "fb_oct").await;
    let client = reqwest::Client::new();
    let mut settles = RestSettles::new(&kernel, "rest").await;
    let url = format!("http://127.0.0.1:{port}/rest/fb_oct");

    // An octet read: the POST answers its ack; the settle carries the envelope as
    // `data` and the chunk raw beside it, at `bytes` (#795).
    let resp = client
        .post(&url)
        .header("content-type", "application/octet-stream")
        .header(
            "x-fantastic-payload",
            r#"{"type":"read_stream","path":"na\u00efve.txt"}"#,
        )
        .send()
        .await
        .expect("post");
    assert_eq!(resp.status().as_u16(), 200);
    let ack: Value = resp.json().await.expect("json");
    let (env, chunk) = settles.of(&ack).await;
    assert_eq!(env["path"], "na\u{ef}ve.txt", "{env}");
    assert_eq!(
        (
            env["offset"].clone(),
            env["next_offset"].clone(),
            env["eof"].clone(),
            env["size"].clone()
        ),
        (json!(0), json!(7), json!(true), json!(7)),
        "{env}"
    );
    let chunk = chunk.expect("the chunk rides the settle");
    assert_eq!(chunk.path, vec![fantastic_kernel::Step::from("bytes")]);
    assert_eq!(chunk.bytes, &b"naive!\n"[..]);

    // An EMPTY payload header parses as `{}` (`headers.get(...) or "{}"`),
    // so the dispatch is a typeless send, not a 400.
    let resp = client
        .post(&url)
        .header("content-type", "application/octet-stream")
        .header("x-fantastic-payload", "")
        .send()
        .await
        .expect("post");
    assert_eq!(
        resp.status().as_u16(),
        200,
        "an empty header is an empty envelope"
    );
    let ack: Value = resp.json().await.expect("json");
    let (body, _) = settles.of(&ack).await;
    // The envelope reached the target as `{}` — a 400 would mean the leg had
    // treated the empty value as a parse failure. (the refusal TEXT here
    // is `send: payload.type required`.)
    assert!(body.get("error").is_some(), "body: {body}");

    // Request header values decode byte-for-byte as latin-1, so a raw
    // UTF-8 path arrives mojibaked exactly as the server hands it on.
    let mut raw = reqwest::header::HeaderValue::from_bytes(
        "{\"type\":\"read_stream\",\"path\":\"na\u{ef}ve.txt\"}".as_bytes(),
    )
    .expect("header");
    raw.set_sensitive(false);
    let resp = client
        .post(&url)
        .header("content-type", "application/octet-stream")
        .header("x-fantastic-payload", raw)
        .send()
        .await
        .expect("post");
    assert_eq!(resp.status().as_u16(), 200);
    let ack: Value = resp.json().await.expect("json");
    let (body, _) = settles.of(&ack).await;
    assert_eq!(
        body["reason"], "not_found",
        "latin-1 mangles the path: {body}"
    );
    assert!(
        body["error"]
            .as_str()
            .unwrap_or("")
            .contains("na\u{c3}\u{af}ve.txt"),
        "the path is the latin-1 reading of the raw bytes: {body}"
    );

    // `x-fantastic-bytes-field` names the field the body lands under.
    // The default name binds the body as the chunk...
    let resp = client
        .post(&url)
        .header("content-type", "application/octet-stream")
        .header(
            "x-fantastic-payload",
            r#"{"type":"write_stream","path":"bf1.bin","truncate":true}"#,
        )
        .header("x-fantastic-bytes-field", "bytes")
        .body("abcdef")
        .send()
        .await
        .expect("post");
    let ack: Value = resp.json().await.expect("json");
    let (body, _) = settles.of(&ack).await;
    assert_eq!(body["written"], 6, "body: {body}");
    // ...any OTHER name leaves the target with no chunk at all (`written: 0`)...
    let resp = client
        .post(&url)
        .header("content-type", "application/octet-stream")
        .header(
            "x-fantastic-payload",
            r#"{"type":"write_stream","path":"bf2.bin","truncate":true}"#,
        )
        .header("x-fantastic-bytes-field", "data")
        .body("abcdef")
        .send()
        .await
        .expect("post");
    let ack: Value = resp.json().await.expect("json");
    let (body, _) = settles.of(&ack).await;
    assert_eq!(
        body["written"], 0,
        "a foreign field name writes nothing: {body}"
    );
    assert_eq!(
        std::fs::read(tmp.path().join("served/bf2.bin")).unwrap(),
        b""
    );
    // ...and a header `bytes` key is a JSON value where raw bytes belong.
    let resp = client
        .post(&url)
        .header("content-type", "application/octet-stream")
        .header(
            "x-fantastic-payload",
            r#"{"type":"write_stream","path":"bf3.bin","bytes":"abc"}"#,
        )
        .header("x-fantastic-bytes-field", "data")
        .body("abcdef")
        .send()
        .await
        .expect("post");
    let ack: Value = resp.json().await.expect("json");
    let (body, _) = settles.of(&ack).await;
    assert_eq!(body["reason"], "bad_arg", "body: {body}");
    assert_eq!(body["error"], "write_stream: unknown argument 'bytes'");
    assert!(!tmp.path().join("served/bf3.bin").exists());
    stop(&kernel, "web_oct").await;
}

/// The GET `_reflect` shortcuts send their `tree` and `bundles` flags as given
/// (the target's entry refuses a value it does not list), nothing else (a flag
/// `reflect` does not take is never sent), and a null reply is a bare 404.
#[tokio::test]
async fn get_reflect_query_flags_are_exact() {
    assert_eq!(routes::reflect_payload(""), json!({"type": "reflect"}));
    assert_eq!(
        routes::reflect_payload("readme=true"),
        json!({"type": "reflect"}),
        "`readme` is no flag of reflect"
    );
    assert_eq!(
        routes::reflect_payload("tree=ids&bundles=all"),
        json!({"type": "reflect", "tree": "ids", "bundles": "all"})
    );
    assert_eq!(
        routes::reflect_payload("tree=none&bundles=none"),
        json!({"type": "reflect", "tree": "none", "bundles": "none"}),
        "values are sent as given: the target's entry judges them"
    );
    assert_eq!(
        routes::reflect_payload("tree=deep"),
        json!({"type": "reflect", "tree": "deep"})
    );

    // ...and over the wire: a flag `reflect` does not take is dropped, not refused
    // (never 400 "invalid digit found in string"), and a null reply is a 404.
    let tmp = TempDir::new().unwrap();
    let (kernel, port) = stage_host(&tmp, "web_q", "rest", "fb_q").await;
    let client = reqwest::Client::new();
    for q in ["?readme=true", "?readme=1", "?tree=ids", ""] {
        let resp = client
            .get(format!("http://127.0.0.1:{port}/rest/_reflect/fb_q{q}"))
            .send()
            .await
            .expect("get");
        assert_eq!(resp.status().as_u16(), 200, "query {q:?}");
    }
    stop(&kernel, "web_q").await;
}

/// The reflect frame is exact, key for key.
#[tokio::test]
async fn reflect_sentence_and_verbs_are_exact() {
    let tmp = TempDir::new().unwrap();
    let (kernel, port) = stage_host(&tmp, "web_r", "rest", "fb_r").await;
    let reply = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("web_r"),
            json!({"type": "reflect"}),
        )],
    )
    .await
    .remove(0)
    .result;
    let obj = reply.as_object().expect("object");
    // The bundle's own frame, in its key order; the kernel then appends
    // its reflect decoration (can / kernel_verbs / tree).
    assert_eq!(
        obj.keys().map(String::as_str).take(12).collect::<Vec<_>>(),
        vec![
            "id",
            "sentence",
            "port",
            "host",
            "allowed_origins",
            "running",
            "served_agent_count",
            "surfaces",
            "browser_reachable",
            "request_allow",
            "request_credentials",
            "recent_requests",
        ]
    );
    assert_eq!(obj["sentence"], json!(crate::MAN));
    assert_eq!(obj["port"], json!(port));
    assert_eq!(obj["running"], json!(true));
    assert_eq!(obj["served_agent_count"], json!(kernel.agent_ids().len()));
    assert_eq!(
        obj["surfaces"],
        json!({"rest": ["/rest/{target_id}", "/rest/_reflect", "/rest/_reflect/{target_id}"]})
    );
    // Both call gates name the host, so the file bridge
    // is the one agent a browser could actually fetch.
    assert_eq!(obj["browser_reachable"], json!(["fb_r"]));
    // the route contract is the man text plus the declared `fetch_file`, not a reflect block
    assert!(!obj.contains_key("routes"));
    // the declared verbs, in declaration order, rendered in the reply's `verbs` block
    assert_eq!(
        Handler::verbs(&WebBundle)
            .iter()
            .map(|v| v.name)
            .collect::<Vec<_>>(),
        vec![
            "boot",
            "shutdown",
            "stop",
            "mount",
            "unmount",
            "fetch_file",
            "request"
        ]
    );
    let verbs = reply["verbs"].as_object().expect("a verbs block");
    // `reflect` is the common verb every agent answers: its rendered line
    assert_eq!(verbs["reflect"], json!("args: detail:'distilled'|'full'?, tree:'all'|'ids'|'none'?, show_subtrees:list[string]?, ignore_subtrees:list[string]?, handler_modules:list[string]?, bundles:'all'|'ids'?, bundle_names:list[string]?, limit:int >= 1?, after:string?, tier:'oneliners'|'detailed'?, verb:string?, part:'docs'|'schema'|'all'?, meta:object? — What this agent IS: identity, sentence, state, grants, the verbs it answers (one line each) — and, by flags, its subtree, the installable bundles and HOW TO CALL it: `tier`, `verb` or `part` adds the verb docs, `detailed` the full text with every argument, `part` the text (`docs`), each verb's JSON schema (`schema`) or both (`all`, the default once any of the three is given); without `verb` they carry the bundle's short `man` text"));
    for name in ["boot", "stop", "mount", "unmount", "fetch_file"] {
        assert!(verbs[name].is_string(), "{name}: {verbs:?}");
    }
    assert!(
        verbs["mount"]
            .as_str()
            .unwrap()
            .starts_with("args: child_id:string of at least 1 character(s) (req)"),
        "{}",
        verbs["mount"]
    );
    stop(&kernel, "web_r").await;
}

/// The record's `host`, `bind` and `port` are judged by the record declaration at
/// the write: an empty text or a port that is no number never reaches a read.
#[test]
fn the_record_declaration_refuses_an_empty_host_or_bind_and_a_text_port() {
    for (field, bad) in [
        ("host", json!("")),
        ("bind", json!("")),
        ("port", json!("http")),
    ] {
        let mut meta = Map::new();
        meta.insert(field.into(), bad.clone());
        let refused = <WebBundle as fantastic_kernel::Bundle>::check_record(
            &WebBundle,
            "create_agent",
            &meta,
        )
        .expect_err(&format!("{field}={bad} must be refused"));
        assert_eq!(refused["arg"], field, "{refused}");
    }
}

/// A `?tree=` or `?bundles=` value `reflect` does not list is the target's refusal,
/// never dropped on the way.
#[tokio::test]
async fn a_reflect_flag_value_that_is_not_listed_is_refused_by_the_target() {
    let tmp = TempDir::new().unwrap();
    let (kernel, _) = stage_host(&tmp, "web_qr", "rest", "fb_qr").await;
    for q in ["tree=deep", "bundles=none"] {
        let r = fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(
                AgentId::from("web_qr"),
                routes::reflect_payload(q),
            )],
        )
        .await
        .remove(0)
        .result;
        assert_eq!(r["reason"], "bad_arg", "{q}: {r}");
        assert_eq!(r["arg"], q.split('=').next().unwrap(), "{q}: {r}");
    }
    stop(&kernel, "web_qr").await;
}

/// `boot` answers `{running, surfaces}`, a missing port RAISES, and
/// `stop` answers `{stopped:bool}`.
#[tokio::test]
async fn boot_and_stop_replies_are_exact() {
    let tmp = TempDir::new().unwrap();
    let (kernel, _) = stage_host(&tmp, "web_b", "rest", "fb_b").await;
    host_holds_legs_lines(&kernel, "web_b");
    let boot = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from("web_b"), json!({"type": "boot"}))],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(boot, json!({"running": true, "surfaces": ["rest"]}));
    let stopped = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from("web_b"), json!({"type": "stop"}))],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(stopped, json!({"stopped": true}));
    let again = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from("web_b"), json!({"type": "stop"}))],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(again, json!({"stopped": false}));

    // A record with no `port` RAISES — no default, no fallback.
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "create_agent", "parent_id": "kernel",
                   "handler_module": HANDLER_MODULE, "id": "web_noport"}),
        )],
    )
    .await
    .remove(0)
    .result;
    host_holds_legs_lines(&kernel, "web_noport");
    let boot = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("web_noport"),
            json!({"type": "boot"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(boot["raised"], json!(true), "boot: {boot}");
    assert_eq!(
        boot["error"],
        json!("RuntimeError: webapp web_noport: rec.port is required (no default). Set port on create_agent or via update_agent.")
    );
}

/// `mount` / `unmount` are verbs with fixed replies, and an
/// unknown type is `web: unknown type 'x'`.
#[tokio::test]
async fn mount_unmount_and_unknown_verb_replies_are_exact() {
    let tmp = TempDir::new().unwrap();
    let (kernel, _) = stage_host(&tmp, "web_m", "rest", "fb_m").await;
    let call = |payload: Value| {
        let kernel = Arc::clone(&kernel);
        async move {
            fantastic_kernel::test_support::send_settled(
                &kernel,
                vec![Item::new(AgentId::from("web_m"), payload)],
            )
            .await
            .remove(0)
            .result
        }
    };
    let r = call(json!({"type": "mount"})).await;
    assert_eq!(
        r["error"],
        json!("mount: missing argument 'child_id'"),
        "{r}"
    );
    assert_eq!(r["reason"], json!("missing_arg"), "{r}");
    let r = call(json!({"type": "unmount"})).await;
    assert_eq!(
        r["error"],
        json!("unmount: missing argument 'child_id'"),
        "{r}"
    );
    // an empty child is refused by the declaration too, a number by its type
    let r = call(json!({"type": "mount", "child_id": ""})).await;
    assert_eq!(r["arg"], json!("child_id"), "{r}");
    let r = call(json!({"type": "unmount", "child_id": 7})).await;
    assert_eq!(r["arg"], json!("child_id"), "{r}");
    assert_eq!(r["reason"], json!("bad_arg"), "{r}");
    assert_eq!(
        call(json!({"type": "mount", "child_id": "rest"})).await,
        json!({"mounted": ["/rest/{target_id}", "/rest/_reflect", "/rest/_reflect/{target_id}"]})
    );
    assert_eq!(
        call(json!({"type": "unmount", "child_id": "rest"})).await,
        json!({"unmounted": "rest"})
    );
    // `shutdown` is a declared verb (null: nothing to release by call)
    assert_eq!(call(json!({"type": "shutdown"})).await, Value::Null);
    let r = call(json!({"type": "render_html"})).await;
    assert_eq!(r["reason"], json!("unhandled"), "{r}");
    assert_eq!(r["verb"], json!("render_html"), "{r}");
    assert!(
        r["error"]
            .as_str()
            .unwrap()
            .starts_with("unknown verb 'render_html'; web_m answers: boot, shutdown, stop, mount, unmount, fetch_file"),
        "{r}"
    );
    stop(&kernel, "web_m").await;
    assert_eq!(
        call(json!({"type": "mount", "child_id": "rest"})).await,
        json!({"error": "web.mount: not running"})
    );
    assert_eq!(
        call(json!({"type": "unmount", "child_id": "rest"})).await,
        json!({"error": "web.unmount: not running"})
    );
}

/// `boot` on
/// a running host re-mounts every surface, and a re-mount REPLACES the leg's
/// routes (never a second copy that outlives `unmount`).
#[tokio::test]
async fn a_reboot_replaces_a_legs_routes_and_unmount_removes_them_all() {
    let tmp = TempDir::new().unwrap();
    let (kernel, _) = stage_host(&tmp, "web_rb", "rest_rb", "fb_rb").await;
    let table = servers(&kernel)
        .lock()
        .get(&AgentId::from("web_rb"))
        .map(|h| Arc::clone(&h.table))
        .expect("a running host");
    let paths = |t: &crate::routes::RouteTable| -> Vec<String> {
        t.iter().map(|r| r.path.clone()).collect()
    };
    let first = paths(&*table.read().await);
    assert!(
        first.iter().any(|p| p.starts_with("/rest_rb/")),
        "{first:?}"
    );
    host_holds_legs_lines(&kernel, "web_rb");
    let again = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from("web_rb"), json!({"type": "boot"}))],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(again["running"], json!(true), "{again}");
    assert_eq!(paths(&*table.read().await), first, "the re-boot body");
    let out = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("web_rb"),
            json!({"type": "unmount", "child_id": "rest_rb"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(out, json!({"unmounted": "rest_rb"}));
    let left: Vec<String> = paths(&*table.read().await)
        .into_iter()
        .filter(|p| p.starts_with("/rest_rb/"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
    stop(&kernel, "web_rb").await;
}

/// Routes change at boot and through `mount`/`unmount`, never through
/// a state subscriber watching for `created`/`routes_changed`.
#[tokio::test]
async fn a_child_created_after_boot_mounts_only_through_mount() {
    let tmp = TempDir::new().unwrap();
    let kernel = mk_kernel(&tmp, true, false);
    let web_id = "web_hot";
    for item in [json!({"type": "create_agent", "parent_id": "kernel",
               "handler_module": HANDLER_MODULE, "id": web_id, "port": ANY_PORT})]
    {
        let _ = fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(AgentId::from("kernel_state"), item)],
        )
        .await
        .remove(0)
        .result;
    }
    // Unmount before boot is refused, not silently ignored.
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from(web_id), json!({"type": "stop"}))],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(
        fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(
                AgentId::from(web_id),
                json!({"type": "unmount", "child_id": "ws_hot"}),
            )]
        )
        .await
        .remove(0)
        .result,
        json!({"error": "web.unmount: not running"})
    );
    host_holds_legs_lines(&kernel, web_id);
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from(web_id), json!({"type": "boot"}))],
    )
    .await
    .remove(0)
    .result;
    let port = bound(&kernel, web_id).await;

    // A child created AFTER boot is not routed until it is mounted.
    let _ = fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "create_agent", "parent_id": web_id,
                   "handler_module": "web_ws.tools", "can": {"$parent": {"call": ["watch"]}}, "id": "ws_hot"}),
        )])
        .await
        .remove(0)
        .result;
    tokio::time::sleep(Duration::from_millis(80)).await;
    let ws_url = format!("http://127.0.0.1:{port}/{web_id}/ws");
    let resp = reqwest::Client::new()
        .get(&ws_url)
        .send()
        .await
        .expect("get");
    assert_eq!(resp.status().as_u16(), 404, "no auto-remount");

    assert_eq!(
        fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(
                AgentId::from(web_id),
                json!({"type": "mount", "child_id": "ws_hot"}),
            )]
        )
        .await
        .remove(0)
        .result,
        json!({"mounted": ["/{host_id}/ws"]})
    );
    let (sock, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/{web_id}/ws"))
        .await
        .expect("ws connect after mount");
    drop(sock);

    assert_eq!(
        fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(
                AgentId::from(web_id),
                json!({"type": "unmount", "child_id": "ws_hot"}),
            )]
        )
        .await
        .remove(0)
        .result,
        json!({"unmounted": "ws_hot"})
    );
    let resp = reqwest::Client::new()
        .get(&ws_url)
        .send()
        .await
        .expect("get");
    assert_eq!(
        resp.status().as_u16(),
        404,
        "unmount takes effect immediately"
    );
    stop(&kernel, web_id).await;
}

/// The host names no client (#920): a client learns where it listens by reflecting it. After
/// the boot settles, `reflect` names the port the listener bound and its host.
async fn boot_and_reflect(rec: Value) -> (Arc<Kernel>, String, Value, TempDir) {
    let tmp = TempDir::new().unwrap();
    let mut kernel = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
        state_dir: tmp.path().join(".fantastic"),
        work_dir: tmp.path().to_path_buf(),
    });
    kernel.bundles.register(HANDLER_MODULE, WebBundle);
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
    let id = rec["id"].as_str().unwrap_or_default().to_string();
    let mut item = json!({"type": "create_agent", "parent_id": "kernel",
        "handler_module": HANDLER_MODULE, "port": ANY_PORT,
        "can": {"$parent": {"call": ["*"]}}});
    for (k, v) in rec.as_object().cloned().unwrap_or_default() {
        item[k] = v;
    }
    let reply = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from("kernel_state"), item)],
    )
    .await
    .remove(0)
    .result;
    assert!(reply.get("error").is_none(), "stage: {reply}");
    host_holds_legs_lines(&kernel, &id);
    let booted = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from(id.as_str()),
            json!({"type": "boot"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(booted["running"], json!(true), "{booted}");
    let port = bound(&kernel, &id).await;
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from(id.as_str()),
            json!({"type": "reflect"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["port"], json!(port), "{r}");
    (kernel, id, r, tmp)
}

/// #920: the client learns the URL by reflecting the host (no `cli` sink is told): its
/// reflect names the bound port, on loopback by default.
#[tokio::test]
async fn the_client_learns_the_url_by_reflecting_the_host() {
    let (kernel, id, r, _tmp) = boot_and_reflect(json!({"id": "web_say"})).await;
    assert_eq!(r["host"], json!("127.0.0.1"), "{r}");
    assert_eq!(r["running"], json!(true), "{r}");
    stop(&kernel, &id).await;
}

/// The reflect names the host the record gives the listener, not a hardcoded `127.0.0.1`:
/// a host bound elsewhere does not answer there.
#[tokio::test]
async fn the_reflect_names_the_records_host() {
    let (kernel, id, r, _tmp) =
        boot_and_reflect(json!({"id": "web_host", "host": "localhost"})).await;
    assert_eq!(r["host"], json!("localhost"), "{r}");
    stop(&kernel, &id).await;
}

/// A client Close is ECHOED with its payload: the queued reply flushes before the
/// loop ends, so the client sees the code it sent, never `1006` (abnormal).
#[tokio::test]
async fn client_close_is_echoed_with_its_code() {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
    use tokio_tungstenite::tungstenite::Message as TMessage;

    let tmp = TempDir::new().unwrap();
    let kernel = mk_kernel(&tmp, true, false);
    let web_id = "web_close";
    for item in [
        json!({"type": "create_agent", "parent_id": "kernel",
               "handler_module": HANDLER_MODULE, "id": web_id, "port": ANY_PORT}),
        json!({"type": "create_agent", "parent_id": web_id,
               "handler_module": "web_ws.tools", "can": {"$parent": {"call": ["watch"]}}, "id": "ws_close"}),
    ] {
        let _ = fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(AgentId::from("kernel_state"), item)],
        )
        .await
        .remove(0)
        .result;
    }
    host_holds_legs_lines(&kernel, web_id);
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from(web_id), json!({"type": "boot"}))],
    )
    .await
    .remove(0)
    .result;
    let port = bound(&kernel, web_id).await;

    let (mut sock, resp) =
        tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/{web_id}/ws"))
            .await
            .expect("ws connect");
    // The 101 block order, plus `server: uvicorn`.
    // This client offers no extension, so none is answered (the negotiation is
    // pinned in `tests_ws_deflate.rs`). RESIDUAL: header names are not capitalised;
    // hyper lowercases every name.
    let names: Vec<String> = resp
        .headers()
        .keys()
        .map(|k| k.as_str().to_string())
        .collect();
    assert_eq!(
        names,
        vec![
            "upgrade",
            "connection",
            "sec-websocket-accept",
            "date",
            "server"
        ]
    );
    assert_eq!(resp.headers()["server"], "uvicorn");

    sock.send(TMessage::Close(Some(
        tokio_tungstenite::tungstenite::protocol::CloseFrame {
            code: CloseCode::Normal,
            reason: "bye".into(),
        },
    )))
    .await
    .expect("send close");
    let echoed = tokio::time::timeout(Duration::from_secs(5), sock.next())
        .await
        .expect("close echo in time");
    match echoed {
        Some(Ok(TMessage::Close(Some(frame)))) => {
            assert_eq!(
                frame.code,
                CloseCode::Normal,
                "the client's code comes back"
            );
            assert_eq!(frame.reason, "bye");
        }
        other => panic!("expected the close echo, got {other:?}"),
    }
    stop(&kernel, web_id).await;
}

// ─── binary half — a watcher gets the BODY ──────────────────────────

#[tokio::test]
async fn ws_watcher_gets_a_binary_frame_for_a_bytes_payload() {
    // A browser watching an agent that receives a `write_stream` must get the
    // BYTES: `[4B len | head with _binary_path | body]`. A fan-out of
    // the header without the blob would leave no watcher able to
    // receive the binary frame.
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::Message as TMessage;

    let tmp = TempDir::new().unwrap();
    let web_id = "web_watch_bin";
    let (kernel, port) = stage_web_with_ws(&tmp, web_id).await;

    // The connection AUTO-WATCHES the host agent it connected to.
    let url = format!("ws://127.0.0.1:{port}/{web_id}/ws");
    let (mut ws, _) = tokio_tungstenite::connect_async(&url)
        .await
        .expect("ws connect");
    // Let the auto-watch land before the traffic it must mirror.
    tokio::time::sleep(Duration::from_millis(150)).await;

    let blob: Vec<u8> = vec![0xCA, 0xFE, 0xBA, 0xBE, 0x01];
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from(web_id),
            json!({"type": "write_stream", "path": "x.bin"}),
        )
        .with_binary_key("bytes", blob.clone())],
    )
    .await;

    let mut binary: Option<Vec<u8>> = None;
    let deadline = tokio::time::Instant::now() + Duration::from_millis(1500);
    while tokio::time::Instant::now() < deadline && binary.is_none() {
        match tokio::time::timeout(Duration::from_millis(100), ws.next()).await {
            Ok(Some(Ok(TMessage::Binary(b)))) => binary = Some(b),
            Ok(Some(_)) | Err(_) => {}
            Ok(None) => break,
        }
    }
    let wire = binary.expect("the watcher must receive a BINARY event frame");
    let header = wire_head(&wire);
    assert_eq!(header["type"], "event");
    assert_eq!(header["payload"]["type"], "write_stream");
    assert_eq!(header["payload"]["path"], "x.bin");
    assert_eq!(header["payload"]["bytes"], Value::Null);
    assert_eq!(header["_binary_path"], json!(["payload", "bytes"]));
    let body = fantastic_io_bridge::codec::decode_binary_frame(&wire)
        .expect("a well-formed frame")
        .body;
    assert_eq!(body, blob, "the raw body rides beside the head, not base64");

    stop(&kernel, web_id).await;
}

// ─── The REST legs ride the batch ───────────────────

/// A reply that HOLDS a chunk carries it on its settle (#795), a 0-byte chunk
/// included: the chunk's presence, never its length, tells a chunk from none — an
/// empty file is still a file, and a refusal carries no chunk.
#[tokio::test]
async fn json_leg_read_stream_settles_with_its_chunk_including_an_empty_one() {
    let tmp = TempDir::new().unwrap();
    let (kernel, port) = stage_host(&tmp, "web_jsonoct", "rest", "fb_jsonoct").await;
    let client = reqwest::Client::new();
    let mut settles = RestSettles::new(&kernel, "rest").await;
    let url = format!("http://127.0.0.1:{port}/rest/fb_jsonoct");
    let read = |path: &'static str| {
        client
            .post(&url)
            .json(&json!({"type": "read_stream", "path": path}))
            .send()
    };

    let resp = read("hello.txt").await.expect("post");
    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(
        resp.headers()["content-type"],
        "application/json",
        "the POST answers its ack"
    );
    let (env, chunk) = settles.of(&resp.json::<Value>().await.unwrap()).await;
    let chunk = chunk.expect("a chunk");
    assert_eq!(chunk.path, vec![fantastic_kernel::Step::from("bytes")]);
    assert_eq!(chunk.bytes, &b"hello world\n"[..]);
    assert_eq!(
        (env["path"].clone(), env["size"].clone(), env["eof"].clone()),
        (json!("hello.txt"), json!(12), json!(true)),
        "{env}"
    );

    // AN EMPTY FILE IS STILL A FILE: a chunk, 0 bytes.
    let resp = read("empty.txt").await.expect("post");
    let (_, chunk) = settles.of(&resp.json::<Value>().await.unwrap()).await;
    assert!(chunk.expect("an empty chunk is a chunk").bytes.is_empty());

    // A REFUSAL carries no chunk.
    let resp = read("nope.txt").await.expect("post");
    let (body, chunk) = settles.of(&resp.json::<Value>().await.unwrap()).await;
    assert_eq!(body["reason"], "not_found", "{body}");
    assert!(chunk.is_none(), "a refusal carries no chunk");

    stop(&kernel, "web_jsonoct").await;
}

/// A JSON `write_stream` naming `bytes` as a JSON string is
/// `bad_arg` (unknown argument), and NOTHING is written: JSON has no bytes type, so the only
/// raw chunk on this leg is the octet body.
#[tokio::test]
async fn json_leg_write_stream_string_bytes_is_bad_arg() {
    let tmp = TempDir::new().unwrap();
    let (kernel, port) = stage_host(&tmp, "web_jsonwr", "rest", "fb_jsonwr").await;
    let client = reqwest::Client::new();
    let mut settles = RestSettles::new(&kernel, "rest").await;
    let url = format!("http://127.0.0.1:{port}/rest/fb_jsonwr");

    let resp = client
        .post(&url)
        .json(&json!({"type": "write_stream", "path": "ws_text.txt", "bytes": "abc"}))
        .send()
        .await
        .expect("post");
    assert_eq!(resp.status().as_u16(), 200);
    let (body, _) = settles.of(&resp.json::<Value>().await.unwrap()).await;
    assert_eq!(body["reason"], "bad_arg", "{body}");
    assert_eq!(
        body["error"], "write_stream: unknown argument 'bytes'",
        "{body}"
    );
    assert!(
        !tmp.path().join("served").join("ws_text.txt").exists(),
        "the refused write landed anyway"
    );

    stop(&kernel, "web_jsonwr").await;
}

/// The octet leg dispatches THROUGH THE BATCH, so
/// `X-Fantastic-Execution-Id` NAMES the execution (a repeat REPLAYS instead of
/// re-running, and rebinding the id to another target is refused) and the call
/// leaves a row like any other send — an HTTP caller can express a safe repeat.
#[tokio::test]
async fn octet_leg_names_executions_and_validates_type() {
    let tmp = TempDir::new().unwrap();
    let (kernel, port) = stage_host(&tmp, "web_octid", "rest", "fb_octid").await;
    let client = reqwest::Client::new();
    let mut settles = RestSettles::new(&kernel, "rest").await;
    let url = format!("http://127.0.0.1:{port}/rest/fb_octid");
    let post = |payload: &str, id: &str, body: &'static [u8]| {
        client
            .post(&url)
            .header("content-type", "application/octet-stream")
            .header("x-fantastic-payload", payload.to_string())
            .header("x-fantastic-execution-id", id.to_string())
            .body(body)
            .send()
    };

    let first = post(
        r#"{"type":"write_stream","path":"oe1.bin","truncate":true}"#,
        "oe-1",
        b"one",
    )
    .await
    .expect("post");
    assert_eq!(first.status().as_u16(), 200);
    let (wrote, _) = settles.of(&first.json::<Value>().await.unwrap()).await;
    assert_eq!(wrote["written"], 3, "{wrote}");
    // THE SAME ID REPLAYS the recorded outcome: the file keeps `one`.
    let again = post(
        r#"{"type":"write_stream","path":"oe1.bin","truncate":true}"#,
        "oe-1",
        b"two",
    )
    .await
    .expect("post");
    assert_eq!(again.status().as_u16(), 200);
    let (replayed, _) = settles.of(&again.json::<Value>().await.unwrap()).await;
    assert_eq!(replayed["written"], 3, "the recorded outcome: {replayed}");
    assert_eq!(
        std::fs::read(tmp.path().join("served").join("oe1.bin")).unwrap(),
        b"one",
        "a repeated execution id re-ran the write"
    );

    // The execution's own row exists on the target, attributed to the leg.
    let rows = fantastic_kernel::test_support::rows_about(&kernel, &AgentId::from("fb_octid"));
    assert!(
        rows.iter().any(|r| r["kind"] == json!("call")
            && r["verb"] == json!("write_stream")
            && r["caller"] == json!("rest")),
        "the octet dispatch left no call row: {rows:?}"
    );

    // Rebinding a settled id to ANOTHER target is the kernel's refusal, not a
    // second dispatch.
    let other = client
        .post(format!("http://127.0.0.1:{port}/rest/kernel"))
        .header("content-type", "application/octet-stream")
        .header("x-fantastic-payload", r#"{"type":"reflect"}"#)
        .header("x-fantastic-execution-id", "oe-1")
        .body(b"".as_ref())
        .send()
        .await
        .expect("post");
    let ack: Value = other.json().await.unwrap();
    let (body, _) = settles.of(&ack).await;
    assert!(
        body.get("error").is_some(),
        "an id bound to another target dispatched: {body}"
    );

    stop(&kernel, "web_octid").await;
}

// ─── The file proxy ───────────────────────────────────────────

/// The file proxy streams a served file; a missing file is a bare 404 with no
/// body at all, and so is a file the host holds no line to read — the kernel's
/// refusal names nothing. Rust once served a denied file 200 and answered a
/// missing file with text/plain.
#[tokio::test]
async fn a_missing_or_refused_file_is_a_bare_404() {
    let tmp = TempDir::new().unwrap();
    let (kernel, port) = stage_host(&tmp, "web_fp", "rest", "fb_fp").await;
    let client = reqwest::Client::new();

    // A served file streams.
    let ok = client
        .get(format!("http://127.0.0.1:{port}/fb_fp/file/hello.txt"))
        .send()
        .await
        .expect("get");
    assert_eq!(ok.status().as_u16(), 200);
    assert_eq!(ok.headers()["content-length"], "12");
    assert_eq!(ok.bytes().await.unwrap().as_ref(), b"hello world\n");

    // AN EMPTY FILE: 200, NO content-length (the header is sent only when
    // the size is nonzero), empty body.
    let empty = client
        .get(format!("http://127.0.0.1:{port}/fb_fp/file/empty.txt"))
        .send()
        .await
        .expect("get");
    assert_eq!(empty.status().as_u16(), 200);
    assert!(
        empty.headers().get("content-length").is_none(),
        "an empty file must stream chunked: {:?}",
        empty.headers()
    );
    assert!(empty.bytes().await.unwrap().is_empty());

    // A MISSING FILE: bare 404, no body, no content-type.
    let missing = client
        .get(format!("http://127.0.0.1:{port}/fb_fp/file/nope.txt"))
        .send()
        .await
        .expect("get");
    assert_eq!(missing.status().as_u16(), 404);
    assert!(missing.headers().get("content-type").is_none());
    assert_eq!(missing.headers()["content-length"], "0");

    // DROP the host's lines (its line on the root reached the bridge too): the host
    // reads each chunk AS ITSELF, so the kernel now answers it the unknown answer,
    // and the browser gets the same bare 404 as a missing file — a refused read
    // leaks no existence.
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel"),
            json!({"type": "update_agent", "id": "web_fp", "can": {}}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert!(r.get("error").is_none(), "{r}");
    let denied = client
        .get(format!("http://127.0.0.1:{port}/fb_fp/file/hello.txt"))
        .send()
        .await
        .expect("get");
    assert_eq!(denied.status().as_u16(), 404);
    assert!(denied.headers().get("content-type").is_none());
    assert_eq!(denied.headers()["content-length"], "0");

    stop(&kernel, "web_fp").await;
}

/// The file proxy
/// serves exactly the bridge's `allow` list — an unlisted file is the same bare
/// 404 as a missing one.
#[tokio::test]
async fn the_web_serves_only_what_the_list_exposes() {
    let tmp = TempDir::new().unwrap();
    let (kernel, port) = stage_host(&tmp, "web_al", "rest", "fb_al").await;
    let served = tmp.path().join("served");
    std::fs::create_dir_all(served.join("docs")).unwrap();
    std::fs::write(served.join("docs/a.pdf"), b"%PDF-a").unwrap();
    std::fs::write(served.join("docs/b.pdf"), b"%PDF-b").unwrap();
    std::fs::write(served.join("secret.txt"), b"private\n").unwrap();
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel"),
            json!({"type": "update_agent", "id": "fb_al", "allow": ["docs/a.pdf"]}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert!(r.get("error").is_none(), "{r}");
    let client = reqwest::Client::new();
    let ok = client
        .get(format!("http://127.0.0.1:{port}/fb_al/file/docs/a.pdf"))
        .send()
        .await
        .expect("get");
    assert_eq!(ok.status().as_u16(), 200);
    assert_eq!(ok.bytes().await.unwrap().as_ref(), b"%PDF-a");
    for path in ["docs/b.pdf", "secret.txt", "missing.txt"] {
        let r = client
            .get(format!("http://127.0.0.1:{port}/fb_al/file/{path}"))
            .send()
            .await
            .expect("get");
        assert_eq!(r.status().as_u16(), 404, "{path}");
    }
    stop(&kernel, "web_al").await;
}

/// An agent that is not there at all is a bare 404, before any dispatch.
#[tokio::test]
async fn file_proxy_404_for_missing_agent() {
    let tmp = TempDir::new().unwrap();
    let (kernel, port) = stage_host(&tmp, "web_fpm", "rest", "fb_fpm").await;
    let resp = reqwest::get(format!("http://127.0.0.1:{port}/no_such_agent/file/x.txt"))
        .await
        .expect("get");
    assert_eq!(resp.status().as_u16(), 404);
    assert!(resp.headers().get("content-type").is_none());
    assert_eq!(resp.headers()["content-length"], "0");
    stop(&kernel, "web_fpm").await;
}

/// The JSON BODY is decoded:
/// the encoding is DETECTED from the BOM / null-byte
/// pattern, so UTF-8-with-BOM, UTF-16 and UTF-32 bodies all parse. Rust read
/// UTF-8 only and answered 400 for every one of them. A body that will not
/// decode at all raises out of the handler as a 500.
///
/// STRICT: what `io_bridge.loads` refuses — `NaN`/`Infinity`,
/// lone surrogates, ints outside int64, overflowing floats — is the same 400.
#[tokio::test]
async fn json_body_encoding_is_detected_from_bom_and_null_pattern() {
    let tmp = TempDir::new().unwrap();
    let (kernel, port) = stage_host(&tmp, "web_jsonenc", "rest", "fb_jsonenc").await;
    let client = reqwest::Client::new();
    let url = format!("http://127.0.0.1:{port}/rest/fb_jsonenc");
    let doc = r#"{"type":"list","path":""}"#;

    let post = |body: Vec<u8>| {
        client
            .post(&url)
            .header("content-type", "application/json")
            .body(body)
            .send()
    };

    // UTF-8 with a BOM.
    let mut bom = vec![0xEF, 0xBB, 0xBF];
    bom.extend_from_slice(doc.as_bytes());
    let r = post(bom).await.expect("post");
    assert_eq!(r.status().as_u16(), 200, "a BOM'd body was refused");
    let body: Value = r.json().await.unwrap();
    assert!(
        body.get("error").is_none(),
        "the decoded body did not dispatch: {body}"
    );

    // UTF-16-LE with a BOM, and UTF-16-BE without one (the null-byte pattern).
    let mut u16le: Vec<u8> = vec![0xFF, 0xFE];
    for u in doc.encode_utf16() {
        u16le.extend_from_slice(&u.to_le_bytes());
    }
    let r = post(u16le).await.expect("post");
    assert_eq!(r.status().as_u16(), 200, "a UTF-16-LE body was refused");

    let u16be: Vec<u8> = doc.encode_utf16().flat_map(|u| u.to_be_bytes()).collect();
    let r = post(u16be).await.expect("post");
    assert_eq!(r.status().as_u16(), 200, "a UTF-16-BE body was refused");

    // UTF-32-LE without a BOM (`XX 00 00 00`).
    let u32le: Vec<u8> = doc.chars().flat_map(|c| (c as u32).to_le_bytes()).collect();
    let r = post(u32le).await.expect("post");
    assert_eq!(r.status().as_u16(), 200, "a UTF-32-LE body was refused");

    // `ff fe 7b` reads as a truncated UTF-16 body: it will not decode, and a
    // body that will not decode is a malformed body — a 400, with its
    // text (a `UnicodeDecodeError` is caught beside `JSONDecodeError`).
    let r = post(vec![0xFF, 0xFE, 0x7B]).await.expect("post");
    assert_eq!(r.status().as_u16(), 400);
    assert_eq!(
        r.json::<Value>().await.unwrap()["error"],
        "web_rest: request body is not valid JSON"
    );

    // Still-malformed JSON is still a 400 with its text.
    let r = post(b"{not json".to_vec()).await.expect("post");
    assert_eq!(r.status().as_u16(), 400);
    assert_eq!(
        r.json::<Value>().await.unwrap()["error"],
        "web_rest: request body is not valid JSON"
    );

    // STRICT: `io_bridge.loads` refuses what not every runtime can hold
    // — an int outside int64, a number that overflows a double — as the same
    // "not valid JSON" 400.
    for bad in [
        r#"{"type":"list","path":"","n":12345678901234567890}"#,
        r#"{"type":"list","path":"","x":1e400}"#,
    ] {
        let r = post(bad.as_bytes().to_vec()).await.expect("post");
        assert_eq!(r.status().as_u16(), 400, "{bad}");
        assert_eq!(
            r.json::<Value>().await.unwrap()["error"],
            "web_rest: request body is not valid JSON"
        );
    }
    // …and the octet leg's payload header the same.
    let r = client
        .post(&url)
        .header("content-type", "application/octet-stream")
        .header(
            "x-fantastic-payload",
            r#"{"type":"list","n":99999999999999999999}"#,
        )
        .body(b"x".to_vec())
        .send()
        .await
        .expect("post");
    assert_eq!(r.status().as_u16(), 400);
    assert_eq!(
        r.json::<Value>().await.unwrap()["error"],
        "web_rest: X-Fantastic-Payload is not valid JSON"
    );

    stop(&kernel, "web_jsonenc").await;
}

/// An open socket is WORK, and work is in `ps`: the
/// outbound pump runs as the kernel task `ws_drain` on the HOST, and each `call`
/// frame as `ws_call`. Rust ran the drain as a bare `tokio::spawn`, so a live
/// browser connection was invisible to `ps` and to `cancel`.
#[tokio::test]
async fn open_ws_shows_ws_drain_in_ps() {
    use tokio_tungstenite::tungstenite::Message as TMessage;
    let tmp = TempDir::new().unwrap();
    let web_id = "web_psrows";
    let (kernel, port) = stage_web_with_ws(&tmp, web_id).await;
    let url = format!("ws://127.0.0.1:{port}/{web_id}/ws");
    let (mut ws, _) = tokio_tungstenite::connect_async(&url)
        .await
        .expect("ws connect");
    tokio::time::sleep(Duration::from_millis(150)).await;

    let drains = kernel
        .tasks
        .rows()
        .into_iter()
        .filter(|r| r["verb"] == json!("ws_drain") && r["agent"] == json!(web_id))
        .count();
    // One for the connection's own inbox, one for the connect-time auto-watch of
    // the host — each watch has its own reader, so every mirrored event can go out
    // stamped with the `src` it came from.
    assert_eq!(
        drains, 2,
        "an open, auto-watching socket shows two `ws_drain`s on the host"
    );

    // A `call` frame is its own registered task under the HOST, not the leg.
    let frame =
        json!({"type": "call", "target": "kernel", "id": "psr", "payload": {"type": "reflect"}});
    let (t, _) = round_trip(&mut ws, TMessage::Text(frame.to_string())).await;
    assert!(t.iter().any(|f| f["id"] == "psr"), "no reply: {t:?}");

    drop(ws);
    stop(&kernel, web_id).await;
}

/// THE EVENT PRECEDES ITS REPLY. The kernel fans a payload into
/// every watcher inbox BEFORE the handler runs, and a cooperative loop
/// puts that `event` frame on the wire before `_on_call` composes the `reply`.
/// Draining the inbox on a PARALLEL task lets the reply overtake the event. A
/// UI sits on this socket, so the order is the contract. 60 iterations, one
/// socket, because it is a RACE.
#[tokio::test]
async fn the_watch_event_always_precedes_its_reply() {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message as TMessage;
    let tmp = TempDir::new().expect("tmp");
    let web_id = "web_order";
    let (_kernel, port) = stage_web_with_ws(&tmp, web_id).await;
    let url = format!("ws://127.0.0.1:{port}/{web_id}/ws");
    let (mut ws, _) = tokio_tungstenite::connect_async(&url)
        .await
        .expect("ws connect");
    // The connect-time auto-watch already mirrors the HOST's inbox here, so a
    // `call` at the host is both the fanned event and the reply.
    for n in 0..60 {
        let id = format!("ord-{n}");
        ws.send(TMessage::Text(
            json!({"type": "call", "target": web_id,
                   "payload": {"type": "reflect"}, "id": id})
            .to_string(),
        ))
        .await
        .expect("send");
        let mut seen_event = false;
        loop {
            let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
                .await
                .expect("frame in time")
                .expect("stream open")
                .expect("frame ok");
            let TMessage::Text(t) = msg else { continue };
            let v: Value = serde_json::from_str(&t).expect("json frame");
            match v["type"].as_str() {
                Some("event") if v["payload"]["type"] == json!("reflect") => seen_event = true,
                // the call's RESULT is its settle (#795): it never overtakes the
                // watch event the call produced
                Some("event")
                    if v["payload"]["type"] == json!("settle")
                        && v["payload"]["re"] == json!(id) =>
                {
                    assert!(
                        seen_event,
                        "iteration {n}: the settle overtook the watch event"
                    );
                    break;
                }
                _ => {}
            }
        }
    }
}

// ── C?: the ws client id is random, not a counter ────────────────────

/// The client id is `_ws_` plus 3 random bytes in hex.
/// Rust minted `_ws_{n:06x}` off a process-global `AtomicU64`, so every capture
/// read the ASCENDING `_ws_000000`/`_ws_000001` family a client id never has.
#[test]
fn ws_client_ids_are_random_3_byte_hex() {
    let ids: Vec<String> = (0..64).map(|_| crate::ws::make_client_id()).collect();
    for id in &ids {
        let hex = id.strip_prefix("_ws_").unwrap_or_else(|| panic!("{id}"));
        assert_eq!(hex.len(), 6, "{id}");
        assert!(
            hex.chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
            "{id}"
        );
    }
    let uniq: std::collections::HashSet<&String> = ids.iter().collect();
    assert_eq!(uniq.len(), ids.len(), "client ids repeated: {ids:?}");
    let mut sorted = ids.clone();
    sorted.sort();
    assert_ne!(sorted, ids, "client ids ascend like a counter: {ids:?}");
}

/// A foreign POST is 403; own and originless pass; GET is not gated.
#[tokio::test]
async fn foreign_post_is_403_own_and_originless_pass_get_is_not_gated() {
    let tmp = TempDir::new().unwrap();
    let (kernel, port) = stage_host(&tmp, "web_og", "rest_og", "fb_og").await;
    let c = reqwest::Client::new();
    let url = format!("http://127.0.0.1:{port}/rest_og/kernel_state");
    let body = json!({"type": "reflect"});
    let r = c
        .post(&url)
        .header("Origin", "http://evil.example")
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
    assert_eq!(r.headers()["content-type"], "application/json");
    assert_eq!(
        r.text().await.unwrap(),
        r#"{"error": "origin 'http://evil.example' is not allowed on this host", "reason": "unauthorized", "hint": "add it to the web record's allowed_origins"}"#
    );
    let own = format!("http://localhost:{port}");
    let r = c
        .post(&url)
        .header("Origin", own)
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let r = c.post(&url).json(&body).send().await.unwrap();
    assert_eq!(r.status(), 200);
    let r = c
        .get(format!("http://127.0.0.1:{port}/_assets/favicon.png"))
        .header("Origin", "http://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    // Loopback by default, and reflect names it.
    let reflect = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("web_og"),
            json!({"type": "reflect"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(reflect["host"], json!("127.0.0.1"));
    assert_eq!(
        reflect["allowed_origins"],
        json!([
            format!("http://127.0.0.1:{port}"),
            format!("http://[::1]:{port}"),
            format!("http://localhost:{port}")
        ])
    );
    stop(&kernel, "web_og").await;
}

/// A foreign websocket upgrade is refused and a listed origin passes —
/// `allowed_origins` is read per request (no restart).
#[tokio::test]
async fn foreign_websocket_upgrade_is_refused_listed_origin_passes() {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    use tokio_tungstenite::tungstenite::Error as WsError;
    let tmp = TempDir::new().unwrap();
    let (kernel, port) = stage_web_with_ws(&tmp, "web_ow").await;
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "update_agent", "id": "web_ow",
                   "allowed_origins": ["https://ui.example"]}),
        )],
    )
    .await
    .remove(0)
    .result;
    let url = format!("ws://127.0.0.1:{port}/web_ow/ws");
    let mut req = url.as_str().into_client_request().unwrap();
    req.headers_mut()
        .insert("origin", "http://evil.example".parse().unwrap());
    match tokio_tungstenite::connect_async(req).await {
        Err(WsError::Http(resp)) => assert_eq!(resp.status(), 403),
        other => panic!("expected a refused upgrade, got {:?}", other.map(|_| ())),
    }
    let mut req = url.as_str().into_client_request().unwrap();
    req.headers_mut()
        .insert("origin", "https://ui.example".parse().unwrap());
    tokio_tungstenite::connect_async(req)
        .await
        .expect("listed origin upgrades");
    stop(&kernel, "web_ow").await;
}

/// Every request whose Host is not the server's own
/// authority is refused, GET and the websocket upgrade included.
#[path = "tests_host_guard.rs"]
mod host_guard;

/// The one watch path.
#[path = "tests_watch_path.rs"]
mod watch_path;

/// The leg's socket_open / socket_closed events.
#[path = "tests_socket_events.rs"]
mod socket_events;

/// Literal routes before patterns.
#[path = "tests_route_order.rs"]
mod route_order;

/// Two children, one literal route: refused.
#[path = "tests_duplicate_route.rs"]
mod duplicate_route;

/// Any agent's page: one more socket on the leg, judged by the leg's lines; no
/// host is special (`ws.rs` module doc).
#[path = "tests_page_socket.rs"]
mod page_socket;

/// A raw body reaches its handler at the field the wire named
/// (`_binary_path` / `X-Fantastic-Bytes-Field`), `paste_image` included.
#[path = "tests_binary_path.rs"]
mod binary_path;

/// A socket that goes frees the terminal job its backlog paused (#1317).
#[cfg(unix)]
#[path = "tests_viewer_leaves.rs"]
mod viewer_leaves;

/// The ws leg negotiates and speaks permessage-deflate
#[path = "tests_ws_deflate.rs"]
mod ws_deflate;

/// A ws message, fragmented or not, is bounded by the
/// one frame cap.
#[path = "tests_ws_message_cap.rs"]
mod ws_message_cap;

/// `_binary_path` as a list of steps across the web legs (web half).
#[path = "tests_binary_steps.rs"]
mod binary_steps;

/// A credential store on a connected kernel is recorded as `[secret]` by the
/// caller (issue #285), and the reply frame carries the marks.
#[path = "tests_credential_forward.rs"]
mod credential_forward;

/// The two-way kernel bridge (#476): a `ws_bridge` dialing `web_ws` is the
/// remote kernel's leg — calls and watches both ways, gated by the leg.
#[path = "tests_two_way.rs"]
mod two_way;

/// ANY verb whose reply carries raw bytes answers binary on every leg — no verb
/// list.
#[path = "tests_any_verb_bytes.rs"]
mod any_verb_bytes;

/// A read_stream SOURCE that is not file_bridge: `chunked` answers two chunks
/// whose first carries NO `eof` key; `broken` answers one chunk with neither
/// `eof` nor `next_offset`.
struct OddSource;

fantastic_kernel::stand_in_verbs!(odd_verbs {
    ReadStream "read_stream" { path: String, offset: i64, length: i64 }
});

#[async_trait::async_trait]
impl fantastic_kernel::Handler for OddSource {
    type Call = odd_verbs::Call;
    fn name(&self) -> &str {
        "odd_source"
    }
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        odd_verbs::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    async fn handle(
        &self,
        _id: &AgentId,
        _call: Self::Call,
        _kernel: &Arc<Kernel>,
    ) -> Result<fantastic_kernel::bundle::Reply, fantastic_kernel::bundle::BundleError> {
        Ok(Some(json!({"error": "text channel"})))
    }
    async fn handle_binary(
        &self,
        id: &AgentId,
        call: Self::Call,
        _body: Option<fantastic_kernel::Blob>,
        _kernel: &Arc<Kernel>,
    ) -> Result<
        (
            fantastic_kernel::bundle::Reply,
            Option<fantastic_kernel::Blob>,
        ),
        fantastic_kernel::bundle::BundleError,
    > {
        let odd_verbs::Call::ReadStream(read) = call else {
            return Ok((Some(json!({"error": "text channel"})), None));
        };
        let offset = read.offset;
        let chunk = |b: &[u8]| Some(fantastic_kernel::Blob::key("bytes", b.to_vec()));
        Ok(match (id.as_str(), offset) {
            ("chunked", 0) => (
                Some(json!({"bytes": null, "next_offset": 3, "size": 6})),
                chunk(b"abc"),
            ),
            ("chunked", _) => (
                Some(json!({"bytes": null, "eof": true, "size": 6})),
                chunk(b"def"),
            ),
            _ => (Some(json!({"bytes": null, "size": 6})), chunk(b"abc")),
        })
    }
}

/// The file proxy loops until a chunk's `eof` is TRUTHY: a chunk with no
/// `eof` key reads on at its `next_offset`; one with no `next_offset` either
/// raises KeyError mid-stream, so the body is cut short rather than served as
/// whole.
#[tokio::test]
async fn the_file_proxy_reads_on_until_a_truthy_eof() {
    let tmp = TempDir::new().unwrap();
    let mut kernel = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
        state_dir: tmp.path().join(".fantastic"),
        work_dir: tmp.path().to_path_buf(),
    });
    kernel.bundles.register(HANDLER_MODULE, WebBundle);
    kernel.bundles.register("odd_source.tools", OddSource);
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
    for item in [
        json!({"type": "create_agent", "parent_id": "kernel", "handler_module": HANDLER_MODULE,
               "id": "web_odd", "port": ANY_PORT,
               "can": {"$parent": {"call": ["*"]}, "chunked": {"call": ["*"]}, "broken": {"call": ["*"]}}}),
        json!({"type": "create_agent", "parent_id": "kernel", "handler_module": "odd_source.tools",
               "id": "chunked"}),
        json!({"type": "create_agent", "parent_id": "kernel", "handler_module": "odd_source.tools",
               "id": "broken"}),
    ] {
        let r = fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(AgentId::from("kernel_state"), item)],
        )
        .await
        .remove(0)
        .result;
        assert!(r.get("error").is_none(), "stage: {r}");
    }
    host_holds_legs_lines(&kernel, "web_odd");
    let boot = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from("web_odd"), json!({"type": "boot"}))],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(boot["running"], true, "boot: {boot}");
    let port = bound(&kernel, "web_odd").await;

    let ok = reqwest::get(format!("http://127.0.0.1:{port}/chunked/file/x.bin"))
        .await
        .expect("get");
    assert_eq!(ok.status().as_u16(), 200);
    assert_eq!(
        ok.bytes().await.unwrap().as_ref(),
        b"abcdef",
        "the second chunk was never read"
    );

    // Aborted mid-stream: the response never completes (the request or the
    // body read fails, depending on when the abort lands).
    let cut = reqwest::get(format!("http://127.0.0.1:{port}/broken/file/x.bin")).await;
    if let Ok(resp) = cut {
        assert!(
            resp.bytes().await.is_err(),
            "a chunk with no next_offset must abort the body"
        );
    }
    stop(&kernel, "web_odd").await;
}

/// A SOURCE that answers every read with a refusal of its own.
struct DenyingSource;

#[async_trait::async_trait]
impl fantastic_kernel::Handler for DenyingSource {
    type Call = odd_verbs::Call;
    fn name(&self) -> &str {
        "denying_source"
    }
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        odd_verbs::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    async fn handle(
        &self,
        _id: &AgentId,
        call: Self::Call,
        _kernel: &Arc<Kernel>,
    ) -> Result<fantastic_kernel::bundle::Reply, fantastic_kernel::bundle::BundleError> {
        Ok(Some(match call {
            odd_verbs::Call::ReadStream(r) if r.path == "closed.txt" => json!({
                "see": "the lines it would need", "hint": "ask its owner",
                "reason": "unauthorized", "error": "closed.txt is not yours",
            }),
            _ => json!({"error": "the disk is gone", "reason": "io_error"}),
        }))
    }
}

/// A source's OWN `unauthorized` answer is a 404 that carries its reason: exactly
/// `error`, `reason`, `side`, `hint` in that order, a missing one `null`, every other
/// key dropped. Any other refusal stays a bare 404.
#[tokio::test]
async fn a_sources_own_unauthorized_answer_is_a_404_with_its_reason() {
    let tmp = TempDir::new().unwrap();
    let mut kernel = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
        state_dir: tmp.path().join(".fantastic"),
        work_dir: tmp.path().to_path_buf(),
    });
    kernel.bundles.register(HANDLER_MODULE, WebBundle);
    kernel
        .bundles
        .register("denying_source.tools", DenyingSource);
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
    for item in [
        json!({"type": "create_agent", "parent_id": "kernel", "handler_module": HANDLER_MODULE,
               "id": "web_deny", "port": ANY_PORT, "can": {"denying": {"call": ["*"]}}}),
        json!({"type": "create_agent", "parent_id": "kernel",
               "handler_module": "denying_source.tools", "id": "denying"}),
    ] {
        let r = fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(AgentId::from("kernel_state"), item)],
        )
        .await
        .remove(0)
        .result;
        assert!(r.get("error").is_none(), "stage: {r}");
    }
    let port = bound(&kernel, "web_deny").await;

    let closed = reqwest::get(format!("http://127.0.0.1:{port}/denying/file/closed.txt"))
        .await
        .expect("get");
    assert_eq!(closed.status().as_u16(), 404);
    assert_eq!(closed.headers()["content-type"], "application/json");
    assert_eq!(
        closed.text().await.unwrap(),
        r#"{"error": "closed.txt is not yours", "reason": "unauthorized", "side": null, "hint": "ask its owner"}"#
    );

    let other = reqwest::get(format!("http://127.0.0.1:{port}/denying/file/any.txt"))
        .await
        .expect("get");
    assert_eq!(other.status().as_u16(), 404);
    assert!(other.headers().get("content-type").is_none());
    assert!(other.bytes().await.unwrap().is_empty());
    stop(&kernel, "web_deny").await;
}

/// A boot the kernel runs DIRECTLY (no call to settle) on a taken port has no one to
/// refuse: the host holds no server after it, `reflect` says so, and a later boot by
/// call answers the bind's refusal.
#[tokio::test]
async fn a_direct_boot_on_a_taken_port_leaves_no_server() {
    let taken = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("a port");
    let port = taken.local_addr().expect("its address").port();
    let tmp = TempDir::new().unwrap();
    let kernel = mk_kernel(&tmp, false, false);
    let web = AgentId::from("web_direct");
    let made = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "create_agent", "parent_id": "kernel",
                   "handler_module": HANDLER_MODULE, "id": web.as_str(), "port": port}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(made["id"], json!(web.as_str()), "{made}");

    boot_reply(&web, &kernel).await.expect("the port is set");
    assert!(!servers(&kernel).lock().contains_key(&web));
    let r = reflect_reply(&web, &kernel).await;
    assert_eq!(r["running"], json!(false), "{r}");
    assert_eq!(r["port"], json!(port), "the record's own port: {r}");

    let booted = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(web.clone(), json!({"type": "boot"}))],
    )
    .await
    .remove(0);
    assert_eq!(booted.status, fantastic_kernel::Status::Failed);
    drop(taken);
}

/// A verb whose answer comes with a later settle needs an execution to defer. Run
/// outside one it answers that refusal and changes nothing: `mount` keeps the child's
/// routes, `fetch_file` reads nothing.
#[tokio::test]
async fn a_verb_that_cannot_defer_is_refused_and_changes_nothing() {
    let tmp = TempDir::new().unwrap();
    let (kernel, port) = stage_host(&tmp, "web_nd", "rest", "fb_nd").await;
    let web = AgentId::from("web_nd");
    let table = Arc::clone(&servers(&kernel).lock().get(&web).expect("serving").table);
    let rest = AgentId::from("rest");
    let before = table.read().await.paths_for(&rest);
    assert!(!before.is_empty());

    let refused = mount_reply(&web, "rest", &kernel).await;
    assert_eq!(refused["reason"], json!("bad_arg"), "{refused}");
    assert!(refused.get("mounted").is_none(), "{refused}");
    assert_eq!(table.read().await.paths_for(&rest), before);

    let read = verbs::FetchFile {
        agent_id: "fb_nd".into(),
        path: "hello.txt".into(),
        offset: 0,
        length: 64,
    };
    let (refused, body) = fetch_file_reply(read, &kernel)
        .await
        .expect("answered at once");
    assert_eq!(refused["reason"], json!("bad_arg"), "{refused}");
    assert!(body.is_none());

    // the host still serves both
    let file = reqwest::get(format!("http://127.0.0.1:{port}/fb_nd/file/hello.txt"))
        .await
        .expect("get");
    assert_eq!(file.bytes().await.unwrap().as_ref(), b"hello world\n");
    stop(&kernel, "web_nd").await;
}

/// A query value: `&` is the ONLY separator and a repeated key
/// answers its LAST value.
#[test]
fn reflect_query_splits_on_ampersand_and_keeps_the_last_repeat() {
    assert_eq!(
        crate::routes::reflect_payload("tree=all&tree=ids"),
        json!({"type": "reflect", "tree": "ids"})
    );
    assert_eq!(
        crate::routes::reflect_payload("tree=ids;bundles=all"),
        json!({"type": "reflect", "tree": "ids;bundles=all"})
    );
    assert_eq!(
        crate::routes::reflect_payload("tree=none&tree=ids&bundles=all"),
        json!({"type": "reflect", "tree": "ids", "bundles": "all"})
    );
}

/// An unknown verb is refused by the host's own entry: the refusal keeps the raw
/// `type` (`null` when absent, a number as sent) in `verb`.
#[tokio::test]
async fn an_unknown_verb_echoes_the_raw_type() {
    let tmp = TempDir::new().unwrap();
    let kernel = mk_kernel(&tmp, false, false);
    fantastic_kernel::test_support::register(
        &kernel,
        Agent::new(
            AgentId::from("web_x"),
            Some(HANDLER_MODULE.into()),
            None,
            Map::new(),
            std::path::PathBuf::new(),
            false,
        ),
    );
    for (payload, verb) in [
        (json!({"type": "frob"}), json!("frob")),
        (json!({"type": "it's"}), json!("it's")),
        (json!({"type": 5}), json!(5)),
    ] {
        let reply = <WebBundle as fantastic_kernel::Bundle>::handle_binary(
            &WebBundle,
            &AgentId::from("web_x"),
            Arc::new(payload.clone()),
            None,
            &kernel,
        )
        .await
        .expect("handled")
        .0
        .expect("reply");
        assert_eq!(reply["reason"], json!("unhandled"), "{payload}");
        assert_eq!(reply["verb"], verb, "{payload}");
    }
}

/// Per-agent server state. Two `web` agents run two
/// listeners; deleting one releases ITS port (the `on_delete` teardown) while
/// the other keeps serving, and its reflect says it is no longer running.
#[tokio::test]
async fn deleting_one_web_agent_frees_only_its_own_listener() {
    let tmp = TempDir::new().unwrap();
    let (kernel, pa) = stage_host(&tmp, "web_s4a", "rest_s4a", "fb_s4a").await;
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "create_agent", "parent_id": "kernel",
                   "handler_module": HANDLER_MODULE, "id": "web_s4b", "port": ANY_PORT}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert!(r.get("error").is_none(), "{r}");
    let pb = bound(&kernel, "web_s4b").await;
    let reflect = |id: &'static str| {
        let kernel = Arc::clone(&kernel);
        async move {
            fantastic_kernel::test_support::send_settled(
                &kernel,
                vec![Item::new(AgentId::from(id), json!({"type": "reflect"}))],
            )
            .await
            .remove(0)
            .result
        }
    };
    assert_eq!(reflect("web_s4a").await["running"], json!(true));
    assert_eq!(reflect("web_s4b").await["running"], json!(true));
    let gone = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "delete_agent", "id": "web_s4b"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert!(gone.get("error").is_none(), "{gone}");
    // the delete settled after the teardown dropped the listener: the port is free now
    assert!(
        std::net::TcpListener::bind(("127.0.0.1", pb)).is_ok(),
        "the deleted agent's port is still held"
    );
    assert!(
        tokio::net::TcpStream::connect(("127.0.0.1", pa))
            .await
            .is_ok(),
        "the other listener is untouched"
    );
    assert_eq!(reflect("web_s4a").await["running"], json!(true));
    stop(&kernel, "web_s4a").await;
}

/// A kernel's shutdown walk ends a web's teardown (`on_shutdown`) only once its listener
/// is dropped, so the port is free the moment `shutdown` returns: an abort alone only
/// asks the runtime to cancel the serve task, which under load ran after the stop.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_returns_with_the_listeners_port_free() {
    let tmp = TempDir::new().unwrap();
    let (kernel, port) = stage_host(&tmp, "web_sd", "rest_sd", "fb_sd").await;
    kernel.shutdown().await;
    assert!(
        std::net::TcpListener::bind(("127.0.0.1", port)).is_ok(),
        "shutdown returned with port {port} still held"
    );
}

// The rest leg's gate runs before its body is read, and
// the body is bounded by the one frame cap.
#[path = "tests_rest_ingress_order.rs"]
mod rest_ingress_order;

/// A REST call's settle is never dropped from a client's socket (#1400).
#[path = "tests_rest_settle.rs"]
mod rest_settle;

/// The listener's address is the record's `bind`, else its `host`, else loopback; the
/// guard's identity (`host`) is not moved by a `bind`.
#[test]
fn the_listener_binds_the_bind_field_and_the_guard_keeps_the_host() {
    let rec = |v: Value| v.as_object().cloned().unwrap();
    assert_eq!(listen_host(&rec(json!({}))), "127.0.0.1");
    assert_eq!(
        listen_host(&rec(json!({"host": "192.168.1.5"}))),
        "192.168.1.5"
    );
    assert_eq!(listen_host(&rec(json!({"bind": "0.0.0.0"}))), "0.0.0.0");
    // a bind beats a host: the publish is the listener, the host stays the guard's identity
    let both = rec(json!({"bind": "0.0.0.0", "host": "192.168.1.5"}));
    assert_eq!(listen_host(&both), "0.0.0.0");
    assert_eq!(origin::effective_host(&both), "192.168.1.5");
}

/// The container's listener (#158 decision 4): a `bind` of `0.0.0.0` keeps the
/// loopback identity, so a browser at `localhost:<port>` is admitted by the Host
/// guard and a LAN name is refused with 403.
#[test]
fn wildcard_bind_guard_admits_loopback_host() {
    let rec = json!({"bind": "0.0.0.0", "port": 8088})
        .as_object()
        .cloned()
        .unwrap();
    let req = |host: &str| {
        Request::builder()
            .uri("/web_x/ws")
            .header("host", host)
            .body(Body::empty())
            .unwrap()
    };
    assert!(origin::guard("web_x", &rec, &req("localhost:8088")).is_none());
    let refused = origin::guard("web_x", &rec, &req("192.168.1.5:8088")).expect("LAN host refused");
    assert_eq!(refused.status(), 403);
}

/// The host's record is declared: a field it does not carry, a port of the wrong
/// type or an origin list that is not a list is refused at the write, by name.
#[tokio::test]
async fn the_hosts_record_is_checked_by_its_declaration() {
    let tmp = TempDir::new().unwrap();
    let kernel = mk_kernel(&tmp, false, false);
    for (field, value) in [
        ("colour", json!("red")),
        ("port", json!("http")),
        ("allowed_origins", json!("https://ui.example")),
        ("host", json!("")),
    ] {
        let mut create = json!({"type": "create_agent", "parent_id": "kernel",
                                "handler_module": HANDLER_MODULE, "id": "web_rec"});
        create[field] = value.clone();
        let r = fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(AgentId::from("kernel_state"), create)],
        )
        .await
        .remove(0)
        .result;
        assert_eq!(r["arg"], json!(field), "{field}={value}: {r}");
    }
}

/// `fetch_file` is checked by its declaration before it reads anything: every
/// argument is required, an offset or length is a number, never a numeric string.
#[tokio::test]
async fn fetch_file_is_checked_by_its_declaration() {
    let tmp = TempDir::new().unwrap();
    let kernel = mk_kernel(&tmp, false, false);
    let made = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "create_agent", "parent_id": "kernel",
                   "handler_module": HANDLER_MODULE, "id": "web_ff"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(made["id"], json!("web_ff"), "{made}");
    for (args, want) in [
        (
            json!({"path": "a", "offset": 0, "length": 1}),
            "fetch_file: missing argument 'agent_id'",
        ),
        (
            json!({"agent_id": "x", "offset": 0, "length": 1}),
            "fetch_file: missing argument 'path'",
        ),
        (
            json!({"agent_id": "x", "path": "a", "length": 1}),
            "fetch_file: missing argument 'offset'",
        ),
        (
            json!({"agent_id": "x", "path": "a", "offset": "start", "length": 1}),
            "fetch_file: argument 'offset' must be int",
        ),
        (
            json!({"agent_id": "x", "path": "a", "offset": 0, "length": 1, "extra": 1}),
            "fetch_file: unknown argument 'extra'",
        ),
    ] {
        let mut payload = args;
        payload["type"] = json!("fetch_file");
        let r = fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(AgentId::from("web_ff"), payload.clone())],
        )
        .await
        .remove(0)
        .result;
        assert!(
            r["error"].as_str().unwrap_or_default().starts_with(want),
            "{payload} -> {r}"
        );
    }
}

/// The outbound `request` verb (issue #695), against in-process loopback servers.
#[path = "tests_request.rs"]
mod request_verb;
