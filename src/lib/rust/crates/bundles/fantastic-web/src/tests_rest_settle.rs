//! A REST CALL'S SETTLE IS NEVER DROPPED (#1400).
//!
//! The POST answers the ack; the call's result is the `settle` the leg tells on its own
//! watch stream, and a client reads it over its socket. A socket's queue of live events
//! is bounded (#1227) and an event that does not fit is dropped: right for an event a
//! client can read again, wrong for the one message that carries a call's result.

use super::*;
use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_tungstenite::tungstenite::Message as TMessage;

/// A web host with a ws leg that may watch its rest leg `rs`: the kernel and the port.
async fn host(tmp: &TempDir, web_id: &str) -> (Arc<Kernel>, u16) {
    let kernel = mk_kernel(tmp, true, true);
    let ws_can = json!({"kernel_state": {"call": ["*"]}, "$parent": {"call": ["*"]},
                        "rs": {"call": ["watch"]}});
    let stage = [
        json!({"type": "create_agent", "parent_id": "kernel", "handler_module": HANDLER_MODULE,
               "id": web_id, "port": ANY_PORT, "can": {"kernel_state": {"call": ["*"]}}}),
        json!({"type": "create_agent", "parent_id": web_id, "handler_module": "web_rest.tools",
               "id": "rs", "can": {"kernel_state": {"call": ["*"]}}}),
        json!({"type": "create_agent", "parent_id": web_id, "handler_module": "web_ws.tools",
               "id": format!("{web_id}_ws"), "can": ws_can}),
    ];
    for item in stage {
        let r = fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(AgentId::from("kernel_state"), item)],
        )
        .await
        .remove(0)
        .result;
        assert!(r.get("error").is_none(), "stage: {r}");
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

/// One whole JSON POST to the rest leg: the ack.
async fn post(port: u16, path: &str, body: &Value) -> Value {
    let body = body.to_string();
    let mut sock = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let head = format!(
        "POST {path} HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\nconnection: close\r\n\
         content-type: application/json\r\ncontent-length: {}\r\n\r\n",
        body.len()
    );
    sock.write_all(head.as_bytes()).await.unwrap();
    sock.write_all(body.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), sock.read_to_end(&mut raw))
        .await
        .expect("the POST's answer in time")
        .unwrap();
    let at = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("a head");
    serde_json::from_slice(&raw[at + 4..]).expect("a JSON ack")
}

/// The payload of a text or binary event frame.
fn event_payload(m: &TMessage) -> Option<Value> {
    let frame: Value = match m {
        TMessage::Text(t) => serde_json::from_str(t).ok()?,
        TMessage::Binary(b) => {
            fantastic_io_bridge::codec::decode_binary_frame(b)
                .ok()?
                .head
        }
        _ => return None,
    };
    (frame["type"] == "event").then(|| frame["payload"].clone())
}

/// A client that watches the rest leg `rs` over its socket, its watch live: a watch is
/// answered only when refused, so an event of the leg is emitted until the client has one.
async fn watching(kernel: &Arc<Kernel>, port: u16, web_id: &str) -> TestWs {
    let (mut ws, _) =
        tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/{web_id}/ws"))
            .await
            .expect("ws connect");
    ws.send(TMessage::Text(
        json!({"type": "watch", "src": "rs", "id": "w"}).to_string(),
    ))
    .await
    .unwrap();
    let rs = AgentId::from("rs");
    let end = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        assert!(
            tokio::time::Instant::now() < end,
            "the watch never came live"
        );
        fantastic_kernel::send::as_operator(kernel.emit(&rs, json!({"type": "ready"}))).await;
        let m = tokio::time::timeout(Duration::from_millis(100), ws.next()).await;
        let Ok(m) = m else { continue };
        let m = m.expect("the socket is open").unwrap();
        if event_payload(&m).is_some_and(|p| p["type"] == "ready") {
            return ws;
        }
    }
}

/// The client does not read, and two events of the leg, each more than the bound of
/// live events (8 MiB), wait for it: the first is being written, the second fills the
/// queue to its bound.
async fn fill_the_queue(kernel: &Arc<Kernel>, ws: &TestWs) {
    let tokio_tungstenite::MaybeTlsStream::Plain(tcp) = ws.get_ref() else {
        panic!("a plain socket")
    };
    let big = "x".repeat(8 * 1024 * 1024 + 1024);
    let rs = AgentId::from("rs");
    for n in 1..=2 {
        let blob = json!({"type": "blob", "n": n, "pad": big});
        fantastic_kernel::send::as_operator(kernel.emit(&rs, blob)).await;
        // the first is taken off the queue to be written before the second lands: more of it
        // than any small frame holds is at the client, which does not read it
        let mut some = vec![0; 16 * 1024];
        tokio::time::timeout(Duration::from_secs(10), async {
            while tcp.peek(&mut some).await.unwrap() < some.len() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the first event is being written");
    }
}

/// What the client reads from here: each event's type (a blob with its number), up to
/// the first that `ends` takes or the notice of dropped events; the event `ends` took.
async fn read_until(
    ws: &mut TestWs,
    ends: impl Fn(&Value) -> bool,
) -> (Vec<String>, Option<Value>) {
    let mut seen = Vec::new();
    let got = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let m = ws.next().await.expect("the socket is open").unwrap();
            let Some(p) = event_payload(&m) else { continue };
            if ends(&p) {
                return Some(p);
            }
            let ty = p["type"].as_str().unwrap_or("?").to_string();
            if ty == "ready" {
                continue; // one more of the watch's own start
            }
            let dropped = ty == "events_dropped";
            seen.push(match p["n"].as_i64() {
                Some(n) => format!("{ty} {n}"),
                None => ty,
            });
            if dropped {
                return None;
            }
        }
    })
    .await
    .expect("the socket's frames in time");
    (seen, got)
}

/// THE CASE OF #1400: a client watches the rest leg over its socket and is slow to read.
/// Two large events of the leg wait for it: the first is being written, the second fills
/// the queue of live events to its bound. A REST call made now completes, and its settle
/// must reach the client, after the events queued before it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rest_settle_reaches_a_client_whose_event_queue_is_at_its_bound() {
    let tmp = TempDir::new().unwrap();
    let web_id = "web_rest_settle";
    let (kernel, port) = host(&tmp, web_id).await;
    let mut ws = watching(&kernel, port, web_id).await;
    fill_the_queue(&kernel, &ws).await;
    let ack = post(
        port,
        "/rs/kernel_state",
        &json!({"type": "reflect", "tree": "none"}),
    )
    .await;
    assert_eq!(ack["status"], "accepted", "{ack}");
    // the call is over: its settle was told on the leg's stream
    tokio::time::sleep(Duration::from_millis(300)).await;

    let (seen, settle) =
        read_until(&mut ws, |p| p["type"] == "settle" && p["re"] == ack["pid"]).await;
    let settle =
        settle.unwrap_or_else(|| panic!("the settle was dropped; the client got {seen:?}"));
    assert_eq!(settle["status"], "completed", "{settle}");
    assert_eq!(settle["data"]["id"], "kernel_state", "{settle}");
    // in order: after both events queued before it
    assert_eq!(seen, ["blob 1", "blob 2"]);
    stop(&kernel, web_id).await;
}

/// ONLY THE LEG'S OWN SETTLE IS KEPT: an event of type `settle` that somebody else emits
/// on the leg's stream is a live event like any other, and with the queue at its bound it
/// is dropped.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_emitted_event_named_settle_is_dropped_like_any_live_event() {
    let tmp = TempDir::new().unwrap();
    let web_id = "web_rest_forged";
    let (kernel, port) = host(&tmp, web_id).await;
    let mut ws = watching(&kernel, port, web_id).await;
    fill_the_queue(&kernel, &ws).await;
    let forged = json!({"type": "settle", "re": 4242, "status": "completed", "data": {}});
    fantastic_kernel::send::as_operator(kernel.emit(&AgentId::from("rs"), forged)).await;
    tokio::time::sleep(Duration::from_millis(300)).await;

    let (seen, settle) = read_until(&mut ws, |p| p["type"] == "settle").await;
    assert_eq!(settle, None, "an emitted `settle` got past the bound");
    assert_eq!(seen, ["blob 1", "blob 2", "events_dropped"]);
    stop(&kernel, web_id).await;
}
