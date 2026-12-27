//! What a leg answers when its link, its record or its dispatch lets it down: the write
//! that fails, the read that ends, the record that may not be changed. The link is the
//! test's: it takes or refuses each write as told, and delivers what the test hands it.

use super::*;
use std::sync::atomic::AtomicBool;
use transport::Frame;

const BOUND: std::time::Duration = std::time::Duration::from_secs(20);

/// The transport under test control.
struct Scripted {
    /// Every write fails while this is set.
    refuse: AtomicBool,
    closed: AtomicBool,
    /// What went out.
    sent: Mutex<Vec<Value>>,
    inbound: AsyncMutex<tokio::sync::mpsc::UnboundedReceiver<Result<Frame, TransportError>>>,
}

type Deliver = tokio::sync::mpsc::UnboundedSender<Result<Frame, TransportError>>;

impl Scripted {
    fn new() -> (Arc<Self>, Deliver) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let t = Arc::new(Self {
            refuse: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            sent: Mutex::default(),
            inbound: AsyncMutex::new(rx),
        });
        (t, tx)
    }

    fn refuse(&self, on: bool) {
        self.refuse.store(on, Ordering::SeqCst);
    }

    fn sent(&self) -> Vec<Value> {
        std::mem::take(&mut *self.sent.lock().unwrap())
    }
}

#[async_trait]
impl BridgeTransport for Scripted {
    async fn send_frame(&self, frame: Value) -> Result<(), TransportError> {
        if self.refuse.load(Ordering::SeqCst) {
            return Err(TransportError::Other("the wire is cut".into()));
        }
        self.sent.lock().unwrap().push(frame);
        Ok(())
    }
    async fn recv_frame(&self) -> Result<Frame, TransportError> {
        match self.inbound.lock().await.recv().await {
            Some(f) => f,
            None => std::future::pending().await,
        }
    }
    async fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
    }
    fn closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }
}

/// The leg `id` boots next on this link.
fn inject(id: &str) -> (Arc<Scripted>, Deliver) {
    let (t, tx) = Scripted::new();
    injected_map().insert(
        AgentId::from(id),
        Arc::clone(&t) as Arc<dyn BridgeTransport>,
    );
    (t, tx)
}

/// A booted memory leg of `kernel` on a scripted link, its hello (if any) taken.
async fn scripted_leg(kernel: &Arc<Kernel>, id: &str) -> (Arc<Scripted>, Deliver) {
    create_bridge(kernel, id, "far", "memory").await;
    let (link, tx) = inject(id);
    let booted = ask(kernel, id, json!({"type": "boot"})).await;
    assert_eq!(booted["booted"], true, "{booted}");
    link.sent();
    (link, tx)
}

/// Is the leg subscribed to the remote agent `src`?
fn watches(kernel: &Kernel, id: &str, src: &str) -> bool {
    let state = bridges(kernel).lock().get(&AgentId::from(id)).cloned();
    let watching = state
        .expect("booted")
        .watching
        .lock()
        .unwrap()
        .contains(src);
    watching
}

/// A record that names no transport boots nothing and says which field is missing.
#[tokio::test]
async fn a_record_without_a_transport_does_not_boot() {
    let tmp = TempDir::new().unwrap();
    let kernel = mk_kernel(&tmp).await;
    let id = id_for("err_kind", &tmp);
    create_bridge(&kernel, &id, "far", "memory").await;
    // a record edited by hand: the write itself would be refused
    patch(&kernel, &id, "transport", Value::Null);
    assert_eq!(
        ask(&kernel, &id, json!({"type": "boot"})).await,
        json!({"error": "bridge: the record has no `transport`"})
    );
    let r = ask(&kernel, &id, json!({"type": "reflect"})).await;
    assert_eq!(r["connected"], false, "{r}");
}

/// A link that does not take the leg's `hello` is no link: the boot fails with why, the
/// transport is closed, no `bridge_up` is said, and the next boot builds a new one.
#[tokio::test]
async fn a_hello_that_does_not_go_out_fails_the_boot() {
    let tmp = TempDir::new().unwrap();
    let kernel = mk_kernel_guid(&tmp, "near-g").await;
    let id = id_for("err_hello", &tmp);
    create_bridge(&kernel, &id, "far", "memory").await;
    let mut inbox = kernel.ensure_inbox(&AgentId::from(id.as_str()));
    let (link, _tx) = inject(&id);
    link.refuse(true);
    assert_eq!(
        ask(&kernel, &id, json!({"type": "boot"})).await,
        json!({"error": "bridge: memory boot failed: hello: the wire is cut"})
    );
    assert!(link.closed(), "the half-open link is closed");
    let r = ask(&kernel, &id, json!({"type": "reflect"})).await;
    assert_eq!(r["connected"], false, "{r}");
    while let Some(item) = inbox.try_recv() {
        assert_ne!(item.payload["type"], "bridge_up", "it never came up");
    }

    let (link, _tx) = inject(&id);
    assert_eq!(
        ask(&kernel, &id, json!({"type": "boot"})).await,
        json!({"booted": true, "transport": "memory"})
    );
    assert_eq!(
        link.sent(),
        [json!({"type": "hello", "guid": "near-g", "leg": id})]
    );
}

/// A forward whose frame does not go out settles at once with why, and is not left
/// waiting for a reply; the leg forwards again once the link takes writes.
#[tokio::test]
async fn a_forward_whose_frame_does_not_go_out_settles_with_why() {
    let tmp = TempDir::new().unwrap();
    let kernel = mk_kernel(&tmp).await;
    let id = id_for("err_fwd", &tmp);
    let (link, tx) = scripted_leg(&kernel, &id).await;
    let forward = json!({"type": "forward", "target": "x", "payload": {"type": "reflect"}});
    link.refuse(true);
    let out = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from(id.as_str()), forward.clone())],
    )
    .await
    .remove(0);
    assert_eq!(out.status, fantastic_kernel::Status::Errored);
    assert_eq!(
        out.result,
        json!({"error": "bridge.forward: send failed: the wire is cut"})
    );
    let r = ask(&kernel, &id, json!({"type": "reflect"})).await;
    assert_eq!(r["pending_count"], 0, "{r}");

    link.refuse(false);
    let answered = async {
        loop {
            if let Some(call) = link.sent().pop() {
                let reply = json!({"type": "reply", "id": call["id"], "data": {"ok": true}});
                tx.send(Ok(Frame::Text(reply))).unwrap();
                return;
            }
            tokio::task::yield_now().await;
        }
    };
    let (out, ()) = tokio::time::timeout(BOUND, async {
        tokio::join!(ask(&kernel, &id, forward), answered)
    })
    .await
    .expect("the forward went out and settled");
    assert_eq!(out, json!({"ok": true}));
}

/// A `watch_remote` whose frame does not go out answers with why and leaves no
/// subscription; one the leg already held stays. An `unwatch_remote` says the same.
#[tokio::test]
async fn a_remote_watch_that_does_not_go_out_is_not_held() {
    let tmp = TempDir::new().unwrap();
    let kernel = mk_kernel(&tmp).await;
    let id = id_for("err_watch", &tmp);
    let (link, _tx) = scripted_leg(&kernel, &id).await;
    let verb = |v: &str, target: &str| json!({"type": v, "target": target});
    assert_eq!(
        ask(&kernel, &id, verb("watch_remote", "held")).await,
        json!({"ok": true, "watching": "held"})
    );
    link.refuse(true);
    for target in ["held", "new"] {
        assert_eq!(
            ask(&kernel, &id, verb("watch_remote", target)).await,
            json!({"error": "bridge.watch_remote: send failed: the wire is cut"})
        );
    }
    assert!(watches(&kernel, &id, "held"), "the watch it held stays");
    assert!(
        !watches(&kernel, &id, "new"),
        "the one not asked for is none"
    );
    assert_eq!(
        ask(&kernel, &id, verb("unwatch_remote", "held")).await,
        json!({"error": "bridge.unwatch_remote: send failed: the wire is cut"})
    );
    assert!(!watches(&kernel, &id, "held"), "nothing more is re-emitted");
}

/// A read that fails for any reason ends the link as a hang-up does: one `bridge_down`,
/// and the forward in flight settles with the link's end.
#[tokio::test]
async fn a_failed_read_ends_the_link_and_settles_its_forwards() {
    let tmp = TempDir::new().unwrap();
    let kernel = mk_kernel(&tmp).await;
    let id = id_for("err_read", &tmp);
    let (link, tx) = scripted_leg(&kernel, &id).await;
    let mut inbox = kernel.ensure_inbox(&AgentId::from(id.as_str()));
    let cut = async {
        while link.sent().is_empty() {
            tokio::task::yield_now().await;
        }
        tx.send(Err(TransportError::Other("reset".into()))).unwrap();
    };
    let forward = json!({"type": "forward", "target": "x", "payload": {"type": "reflect"}});
    let (out, ()) = tokio::time::timeout(BOUND, async {
        tokio::join!(ask(&kernel, &id, forward), cut)
    })
    .await
    .expect("the forward settled");
    assert_eq!(
        out,
        json!({"error": "bridge.forward: bridge transport closed"})
    );
    let mut downs = 0;
    while let Some(item) = inbox.try_recv() {
        downs += usize::from(item.payload["type"] == "bridge_down");
    }
    assert_eq!(downs, 1);
}

/// Run as kernel bookkeeping, where nothing can settle later, the verbs that answer
/// later refuse: nothing is sent, nothing waits, the record keeps what it held.
#[tokio::test]
async fn the_deferring_verbs_refuse_where_nothing_can_settle_later() {
    let tmp = TempDir::new().unwrap();
    let kernel = mk_two_family_kernel(&tmp).await;
    let id = id_for("err_defer", &tmp);
    create_leg(
        &kernel,
        RELAY_HANDLER_MODULE,
        &id,
        json!({"transport": "memory", "heartbeat": 0, "reconnect": 0, "role": "kernel"}),
    )
    .await;
    let (link, _tx) = inject(&id);
    let booted = ask(&kernel, &id, json!({"type": "boot"})).await;
    assert_eq!(booted["booted"], true, "{booted}");
    let leg = kernel.resolve_target(&id).unwrap();
    for call in [
        json!({"type": "forward", "target": "x", "payload": {"type": "reflect"}}),
        json!({"type": "set_identity", "role": "manager"}),
    ] {
        let out = fantastic_kernel::test_support::bookkeeping(&kernel, &leg, call.clone()).await;
        assert_eq!(out.status, fantastic_kernel::Status::Errored, "{call}");
        assert_eq!(out.result["reason"], "bad_arg", "{call}: {}", out.result);
    }
    assert_eq!(link.sent(), Vec::<Value>::new());
    let r = ask(&kernel, &id, json!({"type": "reflect"})).await;
    assert_eq!(r["pending_count"], 0, "{r}");
    assert_eq!(r["role"], "kernel", "{r}");
}

/// A create line of an agent above the leg that forces `field` to `value`: from then on
/// only the operator changes it, the leg itself not.
fn force(kernel: &Arc<Kernel>, field: &str, value: Value) {
    let what = json!({RELAY_HANDLER_MODULE: {field: value}});
    fantastic_kernel::test_support::grant(
        kernel,
        "kernel_state",
        "kernel_state",
        json!({"create": {"who": ["*"], "what": what}}),
    );
}

/// A relay leg that may not write the guid it minted fails its boot with the refusal
/// and dials nothing: a leg that dialled would take another address at every boot.
#[tokio::test]
async fn a_minted_guid_that_cannot_be_written_fails_the_boot() {
    let tmp = TempDir::new().unwrap();
    let kernel = mk_two_family_kernel(&tmp).await;
    let id = id_for("err_guid", &tmp);
    create_leg(
        &kernel,
        RELAY_HANDLER_MODULE,
        &id,
        json!({"transport": "relay", "relay_url": "ws://127.0.0.1:1", "partner_guid": "B",
               "heartbeat": 0, "reconnect": 0}),
    )
    .await;
    patch(
        &kernel,
        &id,
        "credentials",
        json!({"store": "creds", "ref": RELAY_REF}),
    );
    force(&kernel, "guid", json!("G"));
    let r = ask(&kernel, &id, json!({"type": "boot"})).await;
    let error = r["error"].as_str().unwrap();
    assert!(
        error.starts_with("bridge: relay boot failed: relay_connector: guid not written: "),
        "{error}"
    );
    assert!(error.contains("not_allowed"), "{error}");
    let r = ask(&kernel, &id, json!({"type": "reflect"})).await;
    assert_eq!(r["guid"], Value::Null, "{r}");
    assert_eq!(r["connected"], false, "{r}");
}

/// A `set_identity` whose record write is refused answers with that refusal, the record
/// as it was.
#[tokio::test]
async fn a_refused_identity_write_is_the_answer() {
    let tmp = TempDir::new().unwrap();
    let kernel = mk_two_family_kernel(&tmp).await;
    let id = id_for("err_ident", &tmp);
    create_leg(
        &kernel,
        RELAY_HANDLER_MODULE,
        &id,
        json!({"transport": "memory", "heartbeat": 0, "reconnect": 0, "role": "kernel"}),
    )
    .await;
    let (_link, _tx) = inject(&id);
    let booted = ask(&kernel, &id, json!({"type": "boot"})).await;
    assert_eq!(booted["booted"], true, "{booted}");
    force(&kernel, "role", json!("kernel"));
    let r = ask(
        &kernel,
        &id,
        json!({"type": "set_identity", "role": "manager"}),
    )
    .await;
    assert_eq!(r["reason"], "not_allowed", "{r}");
    assert_eq!(r["arg"], "role", "{r}");
    let r = ask(&kernel, &id, json!({"type": "reflect"})).await;
    assert_eq!(r["role"], "kernel", "{r}");
}

/// A `wss://` address is refused with what is missing: no TLS is built in.
#[tokio::test]
async fn a_tls_address_is_refused_by_the_ws_transport() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("wss://{}/peer/ws", listener.local_addr().unwrap());
    let Err(TransportError::Other(e)) = WsTransport::connect(&url).await else {
        panic!("a TLS address connected");
    };
    assert_eq!(
        e,
        format!("ws connect {url}: URL error: TLS support not compiled in")
    );
}
