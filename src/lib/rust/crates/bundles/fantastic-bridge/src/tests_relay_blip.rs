//! A RELAY LEG ACROSS A SHORT OUTAGE (#1329): the transport dials again by itself, and
//! what was under way on the lost socket is not left hanging. The relay is the test: a
//! websocket server that drops the leg's socket and takes the next dial when it chooses,
//! so an outage lasts exactly as long as the test wants.

use super::*;
use futures_util::{SinkExt, StreamExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;

type Relay = WebSocketStream<TcpStream>;

const BOUND: std::time::Duration = std::time::Duration::from_secs(5);

async fn accept(listener: &TcpListener) -> Relay {
    let (stream, _) = tokio::time::timeout(BOUND, listener.accept())
        .await
        .expect("the leg dialled in time")
        .unwrap();
    #[allow(clippy::result_large_err)]
    let cb = |_: &Request, mut resp: Response| {
        resp.headers_mut().insert(
            "Sec-WebSocket-Protocol",
            HeaderValue::from_static(transport::relay::SUBPROTOCOL),
        );
        Ok(resp)
    };
    tokio_tungstenite::accept_hdr_async(stream, cb)
        .await
        .unwrap()
}

/// The next frame the leg sent its partner that `pick` takes; the others are passed over.
async fn sent(relay: &mut Relay, what: &str, pick: impl Fn(&Value) -> bool) -> Value {
    tokio::time::timeout(BOUND, async {
        loop {
            let msg = relay
                .next()
                .await
                .expect("the link is up")
                .expect("a frame");
            let Ok(text) = msg.to_text() else { continue };
            let env: Value = serde_json::from_str(text).unwrap();
            if env["target"] == "B" && pick(&env["payload"]) {
                return env["payload"].clone();
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("the leg never sent {what}"))
}

/// The partner's frame, as the relay delivers it.
async fn deliver(relay: &mut Relay, frame: Value) {
    let env = json!({"type": "event", "source": "B", "payload": frame});
    relay.send(Message::Text(env.to_string())).await.unwrap();
}

/// More than the test relay (tungstenite's default frame cap, 16 MiB) takes in a frame.
fn too_big() -> String {
    "x".repeat(17 * 1024 * 1024)
}

/// `hold` answers once `go` is told; `big` answers more than the relay takes in a frame.
struct Holder {
    go: Arc<tokio::sync::Notify>,
}

fantastic_kernel::stand_in_verbs!(holder_verbs { Hold "hold" {}, Big "big" {} });

#[async_trait]
impl Handler for Holder {
    type Call = holder_verbs::Call;
    fn name(&self) -> &str {
        "holder.tools"
    }
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        holder_verbs::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    async fn handle(
        &self,
        id: &AgentId,
        call: Self::Call,
        _kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        match call {
            holder_verbs::Call::Hold(_) => {
                self.go.notified().await;
                Ok(Some(json!({"held": true})))
            }
            holder_verbs::Call::Big(_) => Ok(Some(json!({"pad": too_big()}))),
            holder_verbs::Call::Reflect(_) => {
                Ok(Some(json!({"id": id.0, "sentence": "holder", "verbs": {}})))
            }
        }
    }
}

/// A relay leg up on the test's relay, and an agent `held` it may call and watch.
async fn leg(
    tmp: &TempDir,
    tag: &str,
) -> (
    Arc<Kernel>,
    String,
    TcpListener,
    Relay,
    Arc<tokio::sync::Notify>,
) {
    leg_hearing(tmp, tag, None).await
}

/// [`leg`], its sockets bearing `quiet` of silence in place of the 45 s.
async fn leg_hearing(
    tmp: &TempDir,
    tag: &str,
    quiet: Option<std::time::Duration>,
) -> (
    Arc<Kernel>,
    String,
    TcpListener,
    Relay,
    Arc<tokio::sync::Notify>,
) {
    let go = Arc::new(tokio::sync::Notify::new());
    let mut kernel = Kernel::new();
    kernel
        .bundles
        .register(RELAY_HANDLER_MODULE, RelayConnectorBundle);
    kernel.bundles.register(
        "holder.tools",
        Holder {
            go: Arc::clone(&go),
        },
    );
    register_relay_store(&mut kernel.bundles);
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
    kernel.set_root(root);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    if let Some(quiet) = quiet {
        transport::ws::hear_within(listener.local_addr().unwrap().port(), quiet);
    }
    let id = id_for(tag, tmp);
    let store = relay_password(&kernel, &id, &url, "pw").await;
    let mut meta = json!({"transport": "relay", "relay_url": url, "guid": "A",
                          "partner_guid": "B", "heartbeat": 0, "reconnect": 0.05});
    with_relay_password(&mut meta, &store);
    create_leg(&kernel, "holder.tools", "held", json!({})).await;
    // the create boots the leg
    let ((), relay) = tokio::join!(
        create_leg(&kernel, RELAY_HANDLER_MODULE, &id, meta),
        accept(&listener)
    );
    fantastic_kernel::test_support::grant(&kernel, &id, "held", json!({"call": ["*"]}));
    (kernel, id, listener, relay, go)
}

/// The relay drops the leg's socket; returns once the leg knows.
async fn drop_link(kernel: &Arc<Kernel>, id: &str, relay: Relay) {
    drop(relay);
    let end = tokio::time::Instant::now() + BOUND;
    while ask(kernel, id, json!({"type": "reflect"})).await["connected"] == true {
        assert!(tokio::time::Instant::now() < end, "the drop was not seen");
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
}

/// The relay took the leg's next dial; returns once the leg has that socket. The relay
/// ends the handshake a moment before the leg does, and a forward sent in between is
/// refused (`not connected`), not sent.
async fn link_up(kernel: &Arc<Kernel>, id: &str) {
    let end = tokio::time::Instant::now() + BOUND;
    while ask(kernel, id, json!({"type": "reflect"})).await["connected"] != true {
        assert!(
            tokio::time::Instant::now() < end,
            "the leg never had the socket"
        );
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
}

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

/// THE CALLING SIDE: the answer to a forward whose socket dropped may be lost, so the
/// forward settles with the link's end, as on a plain `ws` leg. The next one, on the
/// new socket, answers.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_forward_in_flight_settles_when_the_relay_socket_drops() {
    let tmp = TempDir::new().unwrap();
    let (kernel, id, listener, mut relay, _go) = leg(&tmp, "blip_fwd").await;
    let lost = forward(&kernel, &id);
    sent(&mut relay, "the call", |f| f["type"] == "call").await;
    drop(relay);
    let out = tokio::time::timeout(BOUND, lost)
        .await
        .expect("the lost forward never settled")
        .unwrap();
    assert_eq!(
        out,
        json!({"error": "bridge.forward: bridge transport closed"})
    );

    let mut relay = accept(&listener).await;
    link_up(&kernel, &id).await;
    let next = forward(&kernel, &id);
    let call = sent(&mut relay, "the next call", |f| f["type"] == "call").await;
    deliver(
        &mut relay,
        json!({"type": "reply", "id": call["id"], "data": {"ok": true}}),
    )
    .await;
    let out = tokio::time::timeout(BOUND, next).await.unwrap().unwrap();
    assert_eq!(out, json!({"ok": true}));
}

/// The relay says that the other kernel is not connected: a call to it settles at once with
/// that reason, the link stands, and the next call goes out on the same socket. Such a word
/// about another kernel ends nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_forward_to_a_kernel_that_is_not_there_settles_at_once() {
    let tmp = TempDir::new().unwrap();
    let (kernel, id, _listener, mut relay, _go) = leg(&tmp, "blip_absent").await;
    let absent = |who: &str| {
        let env = json!({"type": "error", "reason": "no_connection", "target": who});
        Message::Text(env.to_string())
    };
    let lost = forward(&kernel, &id);
    sent(&mut relay, "the call", |f| f["type"] == "call").await;
    relay.send(absent("B")).await.unwrap();
    let out = tokio::time::timeout(BOUND, lost)
        .await
        .expect("the forward never settled")
        .unwrap();
    assert_eq!(
        out,
        json!({"error": "bridge.forward: the other kernel is not connected to the relay"})
    );

    let next = forward(&kernel, &id);
    let call = sent(&mut relay, "the next call", |f| f["type"] == "call").await;
    relay.send(absent("C")).await.unwrap();
    let reply = json!({"type": "reply", "id": call["id"], "data": {"ok": true}});
    deliver(&mut relay, reply).await;
    let out = tokio::time::timeout(BOUND, next).await.unwrap().unwrap();
    assert_eq!(out, json!({"ok": true}));
}

/// THE SERVING SIDE: a watched agent's event and a served call's settle that come while
/// the socket is down go out on the next one, in their order, and the watch lives on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_the_leg_serves_during_an_outage_goes_out_on_the_next_socket() {
    let tmp = TempDir::new().unwrap();
    let (kernel, id, listener, mut relay, go) = leg(&tmp, "blip_srv").await;
    let held = AgentId::from("held");
    deliver(&mut relay, json!({"type": "watch", "src": "held"})).await;
    deliver(
        &mut relay,
        json!({"type": "call", "id": "c1", "target": "held", "payload": {"type": "hold"}}),
    )
    .await;
    sent(&mut relay, "the ack", |f| f["type"] == "reply").await;
    let tick = |n: i64| {
        fantastic_kernel::send::as_operator(kernel.emit(&held, json!({"type": "tick", "n": n})))
    };

    // the relay takes no dial until the test accepts one: both come during the outage
    drop_link(&kernel, &id, relay).await;
    tick(1).await;
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    go.notify_one();
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;

    let mut relay = accept(&listener).await;
    let is_tick = |f: &Value| f["payload"]["type"] == "tick";
    let is_settle = |f: &Value| f["payload"]["type"] == "settle";
    let first = sent(&mut relay, "what it held", |f| is_tick(f) || is_settle(f)).await;
    assert_eq!(first["payload"], json!({"type": "tick", "n": 1}), "{first}");
    let settle = sent(&mut relay, "the held settle", is_settle).await;
    assert_eq!(settle["payload"]["re"], "c1", "{settle}");
    assert_eq!(settle["payload"]["data"], json!({"held": true}), "{settle}");
    tick(2).await;
    let live = sent(&mut relay, "a live event", is_tick).await;
    assert_eq!(live["payload"]["n"], 2, "{live}");
}

/// A FRAME THE RELAY DOES NOT TAKE costs one socket, not every next one: the event is not
/// sent again, and the call whose settle it was is answered with a refusal in its place.
/// What comes after goes out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_frame_the_relay_refuses_is_not_sent_on_every_next_socket() {
    /// The relay reads until the frame it does not take, and ends the socket on it.
    async fn refuse(mut relay: Relay) {
        tokio::time::timeout(BOUND, async {
            while let Some(Ok(_)) = relay.next().await {}
        })
        .await
        .expect("the frame came");
    }
    let tmp = TempDir::new().unwrap();
    let (kernel, id, listener, mut relay, _go) = leg(&tmp, "blip_big").await;
    let held = AgentId::from("held");
    deliver(&mut relay, json!({"type": "watch", "src": "held"})).await;
    // a call after the watch: once it is answered, the watch is in place
    let call = |n: &str, verb: &str| json!({"type": "call", "id": n, "target": "held", "payload": {"type": verb}});
    let settle_of = |n: &'static str| {
        move |f: &Value| f["payload"]["type"] == "settle" && f["payload"]["re"] == n
    };
    deliver(&mut relay, call("c0", "reflect")).await;
    sent(&mut relay, "the first settle", settle_of("c0")).await;
    let emit = |p: Value| fantastic_kernel::send::as_operator(kernel.emit(&held, p));

    emit(json!({"type": "blob", "pad": too_big()})).await;
    refuse(relay).await;
    let mut relay = accept(&listener).await;
    emit(json!({"type": "tick", "n": 1})).await;
    let is_event = |f: &Value| f["src"] == "held";
    let next = sent(&mut relay, "the event after it", is_event).await;
    assert_eq!(next["payload"], json!({"type": "tick", "n": 1}));

    deliver(&mut relay, call("c1", "big")).await;
    refuse(relay).await;
    let mut relay = accept(&listener).await;
    let settle = sent(&mut relay, "an answer to the call", settle_of("c1")).await;
    assert_eq!(settle["payload"]["status"], "errored", "{settle}");
    assert_eq!(settle["payload"]["data"]["reason"], "transport_error");
    let error = settle["payload"]["data"]["error"].as_str().unwrap();
    assert!(
        error.starts_with("bridge: the call ended (completed), but its answer could not be sent: "),
        "{error}"
    );
    emit(json!({"type": "tick", "n": 2})).await;
    let next = sent(&mut relay, "a live event", is_event).await;
    assert_eq!(next["payload"], json!({"type": "tick", "n": 2}));
    let r = ask(&kernel, &id, json!({"type": "reflect"})).await;
    assert_eq!(r["connected"], true, "{r}");
}

/// The next frame the leg sent the relay itself, or its partner, that is a watch, an
/// unwatch or a call.
async fn asked(relay: &mut Relay) -> Value {
    tokio::time::timeout(BOUND, async {
        loop {
            let msg = relay
                .next()
                .await
                .expect("the link is up")
                .expect("a frame");
            let Ok(text) = msg.to_text() else { continue };
            let env: Value = serde_json::from_str(text).unwrap();
            if env["target"] == "relay" || env["payload"]["type"] == "call" {
                return env;
            }
        }
    })
    .await
    .expect("the leg asked nothing")
}

/// THE DIRECTORY WATCH OUTLIVES A DROP (#1329): the relay forgets it with the socket, so
/// the leg asks for it again on the next one, and no more once it was given back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_directory_watch_is_asked_for_again_on_the_next_socket() {
    let tmp = TempDir::new().unwrap();
    let (kernel, id, listener, mut relay, _go) = leg(&tmp, "blip_dir").await;
    let mut rx = kernel.ensure_inbox(&AgentId::from(id.as_str()));
    let watch = json!({"type": "watch_directory"});
    let (out, ()) = tokio::join!(ask(&kernel, &id, watch), async {
        let w = asked(&mut relay).await;
        assert_eq!(w["type"], "watch", "{w}");
        let ack = json!({"type": "reply", "id": w["id"], "data": {"ok": true}});
        relay.send(Message::Text(ack.to_string())).await.unwrap();
    });
    assert_eq!(out, json!({"ok": true}));

    drop(relay);
    let mut relay = accept(&listener).await;
    assert_eq!(
        asked(&mut relay).await,
        json!({"type": "watch", "target": "relay"})
    );
    let ev = json!({"type": "event", "source": "relay", "payload": {"type": "peer_joined", "guid": "C"}});
    relay.send(Message::Text(ev.to_string())).await.unwrap();
    tokio::time::timeout(BOUND, async {
        while rx.recv().await.expect("the inbox stays open").payload["type"] != "peer_joined" {}
    })
    .await
    .expect("the directory's event came");

    ask(&kernel, &id, json!({"type": "unwatch_directory"})).await;
    assert_eq!(asked(&mut relay).await["type"], "unwatch");
    drop_link(&kernel, &id, relay).await;
    let mut relay = accept(&listener).await;
    link_up(&kernel, &id).await;
    let lost = forward(&kernel, &id);
    let next = asked(&mut relay).await;
    assert_eq!(next["payload"]["type"], "call", "{next}");
    lost.abort();
}

/// The silence a test's relay socket bears, in place of the 45 s; the leg pings at two
/// thirds of it, as 30 s is of 45.
const QUIET: std::time::Duration = std::time::Duration::from_millis(1500);

/// A RELAY THAT GOES MUTE WITHOUT CLOSING (#1329): its socket stays open and it neither
/// reads nor writes any more, as when its machine lost power. The leg's ping gets no
/// pong, the silence is taken for a drop: the forward in flight ends with the link's end,
/// the leg dials again by itself, and the next call answers.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_relay_that_goes_mute_without_closing_is_dropped_and_redialled() {
    let tmp = TempDir::new().unwrap();
    let (kernel, id, listener, mut mute, _go) = leg_hearing(&tmp, "blip_mute", Some(QUIET)).await;
    let lost = forward(&kernel, &id);
    sent(&mut mute, "the call", |f| f["type"] == "call").await;

    // from here the relay neither reads nor writes; its socket is held open
    let out = tokio::time::timeout(BOUND, lost)
        .await
        .expect("the forward on the mute relay never ended")
        .unwrap();
    assert_eq!(
        out,
        json!({"error": "bridge.forward: bridge transport closed"})
    );

    let mut relay = accept(&listener).await;
    link_up(&kernel, &id).await;
    let next = forward(&kernel, &id);
    let call = sent(&mut relay, "the next call", |f| f["type"] == "call").await;
    deliver(
        &mut relay,
        json!({"type": "reply", "id": call["id"], "data": {"ok": true}}),
    )
    .await;
    let out = tokio::time::timeout(BOUND, next).await.unwrap().unwrap();
    assert_eq!(out, json!({"ok": true}));
    drop(mute);
}

/// A QUIET RELAY THAT ANSWERS THE PINGS IS KEPT (#1329): nothing but the leg's pings and
/// the relay's pongs for three times the silence limit. The leg stays on the same socket,
/// and its next call answers there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_quiet_relay_that_answers_the_pings_is_kept() {
    let tmp = TempDir::new().unwrap();
    let (kernel, id, listener, mut relay, _go) = leg_hearing(&tmp, "blip_quiet", Some(QUIET)).await;
    // reading the socket is what answers a ping with its pong
    let mut pings = 0;
    let end = tokio::time::Instant::now() + QUIET * 3;
    while let Ok(msg) = tokio::time::timeout_at(end, relay.next()).await {
        let msg = msg.expect("the link is up").expect("a frame");
        assert!(msg.is_ping(), "the quiet leg sent {msg:?}");
        pings += 1;
    }
    assert!(pings >= 3, "{pings} pings in three limits");
    let again =
        tokio::time::timeout(std::time::Duration::from_millis(100), listener.accept()).await;
    assert!(again.is_err(), "the quiet relay was dialled again");
    let r = ask(&kernel, &id, json!({"type": "reflect"})).await;
    assert_eq!(r["connected"], true, "{r}");

    let next = forward(&kernel, &id);
    let call = sent(&mut relay, "the call", |f| f["type"] == "call").await;
    deliver(
        &mut relay,
        json!({"type": "reply", "id": call["id"], "data": {"ok": true}}),
    )
    .await;
    let out = tokio::time::timeout(BOUND, next).await.unwrap().unwrap();
    assert_eq!(out, json!({"ok": true}));
}
