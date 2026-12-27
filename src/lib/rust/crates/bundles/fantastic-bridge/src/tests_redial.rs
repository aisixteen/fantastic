//! THE AUTOMATIC REDIAL (issue #493), on a real socket: a `ws` leg whose link
//! dropped dials its known address again by itself — no `reconnect` — keeps the
//! watches it held, and answers the next call. The far end here is the test, a
//! `tokio-tungstenite` server it closes and reopens on the same port. Nothing
//! waits on a clock: the test awaits the leg's own `bridge_down` / `bridge_up`
//! and the next accept, each bounded.

use super::*;
use futures_util::{SinkExt, StreamExt};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;

type Far = WebSocketStream<tokio::net::TcpStream>;

const BOUND: std::time::Duration = std::time::Duration::from_secs(20);

async fn accept(listener: &TcpListener) -> Far {
    let (stream, _) = tokio::time::timeout(BOUND, listener.accept())
        .await
        .expect("the leg dialled in time")
        .unwrap();
    tokio_tungstenite::accept_async(stream).await.unwrap()
}

async fn frame(far: &mut Far) -> Value {
    let msg = tokio::time::timeout(BOUND, far.next())
        .await
        .expect("a frame in time")
        .expect("the link is up")
        .expect("a frame");
    serde_json::from_str(msg.to_text().expect("a text frame")).unwrap()
}

/// Read the leg's inbox until an item of `kind` (and, when given, `src`) lands.
async fn until(
    rx: &mut fantastic_kernel::inbox::InboxReceiver,
    kind: &str,
    src: Option<&str>,
) -> Value {
    tokio::time::timeout(BOUND, async {
        loop {
            let item = rx.recv().await.expect("the inbox stays open");
            let p = item.into_payload();
            if p["type"] == kind && src.is_none_or(|s| p["src"] == s) {
                return p;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no {kind} on the leg's inbox"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dropped_link_is_redialled_by_the_leg_with_its_watches_and_answers_again() {
    let tmp = TempDir::new().unwrap();
    let kernel = mk_kernel_guid(&tmp, "near-g").await;
    let bid = id_for("rd_ws", &tmp);
    create_bridge(&kernel, &bid, "far", "ws").await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    patch(&kernel, &bid, "host", json!("127.0.0.1"));
    patch(&kernel, &bid, "port", json!(port));
    let mut rx = kernel.ensure_inbox(&AgentId::from(bid.as_str()));

    let (booted, mut far) = tokio::join!(
        ask(&kernel, &bid, json!({"type": "boot"})),
        accept(&listener)
    );
    assert_eq!(booted["booted"], true, "{booted}");
    let hello = json!({"type": "hello", "guid": "near-g", "leg": bid});
    assert_eq!(frame(&mut far).await, hello);
    let w = ask(
        &kernel,
        &bid,
        json!({"type": "watch_remote", "target": "far_agent"}),
    )
    .await;
    assert_eq!(w["ok"], true, "{w}");
    assert_eq!(
        frame(&mut far).await,
        json!({"type": "watch", "src": "far_agent"})
    );

    // the link drops; the leg's first redial reaches a far end that hangs up
    // before the handshake, so it is backing off when the next dial comes
    drop(far);
    until(&mut rx, "bridge_down", None).await;
    let (refused, _) = tokio::time::timeout(BOUND, listener.accept())
        .await
        .expect("the leg redialled in time")
        .unwrap();
    drop(refused);

    // no `reconnect` is sent: the leg dials in by itself, says hello first, and
    // asks again for the agent it was watching
    let mut far = accept(&listener).await;
    assert_eq!(frame(&mut far).await, hello);
    assert_eq!(
        frame(&mut far).await,
        json!({"type": "watch", "src": "far_agent"})
    );
    until(&mut rx, "bridge_up", None).await;

    // the watch made before the drop keeps delivering to its local watcher
    far.send(Message::Text(
        json!({"type": "event", "src": "far_agent", "payload": {"type": "tick", "n": 1}})
            .to_string(),
    ))
    .await
    .unwrap();
    let tick = until(&mut rx, "tick", Some("far_agent")).await;
    assert_eq!(tick["n"], 1, "{tick}");

    // and the next call answers
    let k = Arc::clone(&kernel);
    let id = bid.clone();
    let fwd = tokio::spawn(async move {
        ask(
            &k,
            &id,
            json!({"type": "forward", "target": "x", "payload": {"type": "reflect"}}),
        )
        .await
    });
    let call = frame(&mut far).await;
    assert_eq!(call["type"], "call", "{call}");
    far.send(Message::Text(
        json!({"type": "reply", "id": call["id"], "data": {"ok": true}}).to_string(),
    ))
    .await
    .unwrap();
    assert_eq!(fwd.await.unwrap(), json!({"ok": true}));
}

/// A `ws` leg `<tag>` on `near-g`, its address set to `port`, and its own inbox.
async fn ws_leg(
    tmp: &TempDir,
    tag: &str,
    port: u16,
) -> (Arc<Kernel>, String, fantastic_kernel::inbox::InboxReceiver) {
    let kernel = mk_kernel_guid(tmp, "near-g").await;
    let bid = id_for(tag, tmp);
    create_bridge(&kernel, &bid, "far", "ws").await;
    patch(&kernel, &bid, "host", json!("127.0.0.1"));
    patch(&kernel, &bid, "port", json!(port));
    let rx = kernel.ensure_inbox(&AgentId::from(bid.as_str()));
    (kernel, bid, rx)
}

/// A LINK THE FAR SIDE REPLACED IS NOT DIALLED AGAIN (#1329): the far kernel keeps one
/// connection per calling kernel and closes the older one when a newer says hello. A redial of the closed one would close the newer in turn, without end. `boot`
/// still dials it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_the_far_side_replaced_is_not_redialled() {
    use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
    use tokio_tungstenite::tungstenite::protocol::CloseFrame;
    let tmp = TempDir::new().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (kernel, bid, mut rx) = ws_leg(&tmp, "rd_replaced", port).await;
    let boot = json!({"type": "boot"});
    let (booted, mut far) = tokio::join!(ask(&kernel, &bid, boot.clone()), accept(&listener));
    assert_eq!(booted["booted"], true, "{booted}");
    far.close(Some(CloseFrame {
        code: CloseCode::Policy,
        reason: "replaced by a newer hello for near-g".into(),
    }))
    .await
    .unwrap();
    while let Some(Ok(_)) = far.next().await {}
    drop(far);
    until(&mut rx, "bridge_down", None).await;
    let again =
        tokio::time::timeout(std::time::Duration::from_millis(500), listener.accept()).await;
    assert!(again.is_err(), "the replaced link was dialled again");
    let r = ask(&kernel, &bid, json!({"type": "reflect"})).await;
    assert_eq!(r["connected"], false, "{r}");
    let (booted, _far) = tokio::join!(ask(&kernel, &bid, boot), accept(&listener));
    assert_eq!(booted["booted"], true, "{booted}");
}

/// A forward of the leg, under way.
fn forward(kernel: &Arc<Kernel>, id: &str) -> tokio::task::JoinHandle<Value> {
    let (k, id) = (Arc::clone(kernel), id.to_string());
    tokio::spawn(async move {
        ask(
            &k,
            &id,
            json!({"type": "forward", "target": "x", "payload": {"type": "reflect"}}),
        )
        .await
    })
}

/// The far end answers the leg's next call.
async fn answer(far: &mut Far) {
    let call = frame(far).await;
    assert_eq!(call["type"], "call", "{call}");
    far.send(Message::Text(
        json!({"type": "reply", "id": call["id"], "data": {"ok": true}}).to_string(),
    ))
    .await
    .unwrap();
}

/// The silence a test's link bears, in place of the 45 s.
const QUIET: std::time::Duration = std::time::Duration::from_millis(1500);

/// A FAR END THAT GOES SILENT WITHOUT CLOSING (#1329): its socket stays open and nothing
/// comes from it any more, as when its machine lost power. The leg takes the silence for
/// a drop: the call in flight ends with the link's end, the leg says `bridge_down`,
/// dials again by itself, and the next call answers.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_that_goes_silent_without_closing_is_dropped_and_redialled() {
    let tmp = TempDir::new().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    transport::ws::hear_within(port, QUIET);
    let (kernel, bid, mut rx) = ws_leg(&tmp, "rd_silent", port).await;
    let (booted, mut silent) = tokio::join!(
        ask(&kernel, &bid, json!({"type": "boot"})),
        accept(&listener)
    );
    assert_eq!(booted["booted"], true, "{booted}");
    assert_eq!(frame(&mut silent).await["type"], "hello");
    let lost = forward(&kernel, &bid);
    assert_eq!(frame(&mut silent).await["type"], "call");

    // from here the far end neither reads nor writes; its socket is held open
    let out = tokio::time::timeout(BOUND, lost)
        .await
        .expect("the call on the silent link never ended")
        .unwrap();
    assert_eq!(
        out,
        json!({"error": "bridge.forward: bridge transport closed"})
    );
    until(&mut rx, "bridge_down", None).await;

    let mut far = accept(&listener).await;
    assert_eq!(frame(&mut far).await["type"], "hello");
    until(&mut rx, "bridge_up", None).await;
    let next = forward(&kernel, &bid);
    answer(&mut far).await;
    assert_eq!(next.await.unwrap(), json!({"ok": true}));
    drop(silent);
}

/// A QUIET LIVING LINK IS KEPT (#1329): the far end sends nothing but its pings (a long
/// job with no output) for several times the silence limit. The leg stays on the same
/// socket, says no `bridge_down`, and its next call answers there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_quiet_link_whose_far_end_still_pings_is_kept() {
    let tmp = TempDir::new().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    transport::ws::hear_within(port, QUIET);
    let (kernel, bid, mut rx) = ws_leg(&tmp, "rd_quiet", port).await;
    let (booted, mut far) = tokio::join!(
        ask(&kernel, &bid, json!({"type": "boot"})),
        accept(&listener)
    );
    assert_eq!(booted["booted"], true, "{booted}");
    assert_eq!(frame(&mut far).await["type"], "hello");
    until(&mut rx, "bridge_up", None).await;

    let end = tokio::time::Instant::now() + QUIET * 3;
    while tokio::time::Instant::now() < end {
        far.send(Message::Ping(Vec::new())).await.unwrap();
        tokio::time::sleep(QUIET / 6).await;
    }
    let again =
        tokio::time::timeout(std::time::Duration::from_millis(100), listener.accept()).await;
    assert!(again.is_err(), "the quiet link was dialled again");
    while let Some(item) = rx.try_recv() {
        let said = item.into_payload();
        assert_ne!(said["type"], "bridge_down", "{said}");
    }
    let r = ask(&kernel, &bid, json!({"type": "reflect"})).await;
    assert_eq!(r["connected"], true, "{r}");
    let next = forward(&kernel, &bid);
    // the pongs to the pings came first
    let call = loop {
        let msg = tokio::time::timeout(BOUND, far.next())
            .await
            .expect("a frame in time")
            .expect("the link is up")
            .expect("a frame");
        if msg.is_text() {
            break serde_json::from_str::<Value>(msg.to_text().unwrap()).unwrap();
        }
    };
    assert_eq!(call["type"], "call", "{call}");
    far.send(Message::Text(
        json!({"type": "reply", "id": call["id"], "data": {"ok": true}}).to_string(),
    ))
    .await
    .unwrap();
    assert_eq!(next.await.unwrap(), json!({"ok": true}));
}

/// A LEG WHOSE FIRST DIAL FAILS KEEPS DIALLING (#1329), as one whose link dropped: the
/// boot answers the failure, and the far end coming up later finds the leg dialling in.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leg_whose_first_dial_fails_is_redialled_until_the_far_end_is_up() {
    let tmp = TempDir::new().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let (kernel, bid, mut rx) = ws_leg(&tmp, "rd_first", addr.port()).await;
    let failed = ask(&kernel, &bid, json!({"type": "boot"})).await;
    assert!(
        failed["error"]
            .as_str()
            .is_some_and(|e| e.starts_with("bridge: ws boot failed: ")),
        "{failed}"
    );
    let r = ask(&kernel, &bid, json!({"type": "reflect"})).await;
    assert_eq!(r["connected"], false, "{r}");

    let listener = TcpListener::bind(addr).await.unwrap();
    let mut far = accept(&listener).await;
    assert_eq!(frame(&mut far).await["type"], "hello");
    until(&mut rx, "bridge_up", None).await;
    let r = ask(&kernel, &bid, json!({"type": "reflect"})).await;
    assert_eq!(r["connected"], true, "{r}");
}

/// ONE DIAL AT A TIME PER LEG (#1329): a `boot` sent while the leg's own redial is dialling
/// waits for that dial and finds its link, it does not dial beside it. Two connections of
/// one leg say hello with one guid, and the far side ends one of them for good.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_boot_during_the_legs_redial_makes_no_second_connection() {
    let tmp = TempDir::new().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let (kernel, bid, mut rx) = ws_leg(&tmp, "rd_one", addr.port()).await;
    let failed = ask(&kernel, &bid, json!({"type": "boot"})).await;
    assert!(failed["error"].is_string(), "{failed}");
    // the redial's dial is under way: its socket is taken, its handshake not answered yet
    let listener = TcpListener::bind(addr).await.unwrap();
    let (stream, _) = tokio::time::timeout(BOUND, listener.accept())
        .await
        .expect("the leg redialled in time")
        .unwrap();
    let (k, id) = (Arc::clone(&kernel), bid.clone());
    let boot = tokio::spawn(async move { ask(&k, &id, json!({"type": "boot"})).await });
    let second =
        tokio::time::timeout(std::time::Duration::from_millis(500), listener.accept()).await;
    assert!(second.is_err(), "the boot dialled beside the redial");
    let mut far = tokio_tungstenite::accept_async(stream).await.unwrap();
    assert_eq!(frame(&mut far).await["type"], "hello");
    until(&mut rx, "bridge_up", None).await;
    let booted = tokio::time::timeout(BOUND, boot).await.unwrap().unwrap();
    assert_eq!(booted, json!({"already": true, "transport": "ws"}));
    let r = ask(&kernel, &bid, json!({"type": "reflect"})).await;
    assert_eq!(r["connected"], true, "{r}");
}

/// A REFUSED `watch_remote` IS SAID (#1329): the far side's `error` frame naming the
/// watched agent reaches the leg's inbox, and the leg forgets the watch, so a redial does
/// not ask for it again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_remote_watch_is_told_and_forgotten() {
    let tmp = TempDir::new().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (kernel, bid, mut rx) = ws_leg(&tmp, "rd_refused", port).await;
    let (booted, mut far) = tokio::join!(
        ask(&kernel, &bid, json!({"type": "boot"})),
        accept(&listener)
    );
    assert_eq!(booted["booted"], true, "{booted}");
    frame(&mut far).await; // hello
    for target in ["nobody", "somebody"] {
        ask(
            &kernel,
            &bid,
            json!({"type": "watch_remote", "target": target}),
        )
        .await;
        frame(&mut far).await;
    }
    far.send(Message::Text(
        json!({"type": "error", "id": "", "error": "watch: no agent 'nobody'",
               "reason": "unknown_agent", "src": "nobody"})
        .to_string(),
    ))
    .await
    .unwrap();
    assert_eq!(
        until(&mut rx, "error", Some("nobody")).await,
        json!({"type": "error", "error": "watch: no agent 'nobody'",
               "reason": "unknown_agent", "src": "nobody"})
    );
    drop(far);
    let mut far = accept(&listener).await;
    assert_eq!(frame(&mut far).await["type"], "hello");
    // the one watch still held is the only one asked for again
    assert_eq!(
        frame(&mut far).await,
        json!({"type": "watch", "src": "somebody"})
    );
    until(&mut rx, "bridge_up", None).await;
    let watching = bridges(&kernel).lock()[&AgentId::from(bid.as_str())]
        .watching
        .lock()
        .unwrap()
        .clone();
    assert_eq!(watching, HashSet::from(["somebody".to_string()]));
}

/// THE FAR SIDE'S NOTICE THAT IT DROPPED EVENTS IS SAID (#1329): it names no agent and
/// comes on the leg's inbox, where the watched agents' events do.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_far_sides_events_dropped_reaches_the_legs_inbox() {
    let tmp = TempDir::new().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (kernel, bid, mut rx) = ws_leg(&tmp, "rd_dropped", port).await;
    let (booted, mut far) = tokio::join!(
        ask(&kernel, &bid, json!({"type": "boot"})),
        accept(&listener)
    );
    assert_eq!(booted["booted"], true, "{booted}");
    far.send(Message::Text(
        json!({"type": "event", "payload": {"type": "events_dropped"}}).to_string(),
    ))
    .await
    .unwrap();
    assert_eq!(
        until(&mut rx, "events_dropped", None).await,
        json!({"type": "events_dropped"})
    );
}

/// The wait before each redial attempt: at once, then one second, doubling to
/// thirty.
#[test]
fn the_redial_backoff_starts_at_once_doubles_and_is_capped() {
    let secs: Vec<u64> = (0..9).map(|n| redial_delay(n).as_secs()).collect();
    assert_eq!(secs, vec![0, 1, 2, 4, 8, 16, 30, 30, 30]);
    assert_eq!(redial_delay(u32::MAX), REDIAL_MAX_DELAY);
}
