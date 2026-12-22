//! A bridge leg across its LIFETIME: a sender restart.
//!
//!   - A forward's frame id names the execution on the receiver, so every boot
//!     mints a nonce into the ids: a restarted sender's first forward must never
//!     reuse an id the long-lived receiver already settled (it would be JOINED to
//!     the old one, answered with its recorded outcome, and never run).

use super::*;
use std::sync::atomic::AtomicBool;

/// `<bridge id>-<boot nonce>-<n>`: the id keeps bridges apart, the nonce keeps
/// BOOTS apart — the counter restarts at every boot, and a frame id names the
/// execution on the receiver.
#[test]
fn the_corr_prefix_is_the_leg_id_and_a_per_boot_nonce() {
    let a = new_corr_prefix(&AgentId::from("a"));
    assert!(a.starts_with("a-") && a.len() == "a-".len() + 12, "{a}");
    assert!(
        a["a-".len()..].bytes().all(|b| b.is_ascii_hexdigit()),
        "{a}"
    );
    assert!(!a.contains(':'), "the kernel-minted namespace stays out");
    assert_ne!(
        new_corr_prefix(&AgentId::from("a")),
        a,
        "every boot mints its own nonce"
    );
}

// ─── A restarted sender never joins a stale execution ─────────────────

async fn write_doc(ka: &Arc<Kernel>, a_id: &str, doc: &str, text: &str) -> Value {
    ask(
        ka,
        a_id,
        json!({"type": "forward", "target": doc,
               "payload": {"type": "write", "path": "doc.txt", "bytes": text}}),
    )
    .await
}

async fn boot_pair(ka: &Arc<Kernel>, a_id: &str, kb: &Arc<Kernel>, b_id: &str) {
    inject_pair(&AgentId::from(a_id), &AgentId::from(b_id));
    for (k, i) in [(ka, a_id), (kb, b_id)] {
        let r = ask(k, i, json!({"type": "reconnect"})).await;
        assert_eq!(r["booted"], true, "{r}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restarted_sender_never_joins_a_settled_execution() {
    let (ta, tb) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let ka = mk_kernel_guid(&ta, "guid-a").await;
    let kb = mk_kernel_guid(&tb, "guid-b").await;
    let a_id = id_for("brg_restart_a", &ta);
    let b_id = id_for("brg_restart_b", &tb);
    create_bridge(&ka, &a_id, "stand_in", "memory").await;
    create_bridge(&kb, &b_id, "stand_in", "memory").await;
    let doc = format!("doc_{b_id}");
    let made = ask(
        &kb,
        "kernel_state",
        json!({"type": "create_agent", "parent_id": b_id, "handler_module": "file_bridge.tools",
               "id": doc, "allow": ["."], "root": tb.path().to_string_lossy()}),
    )
    .await;
    assert!(made.get("error").is_none(), "{made}");
    boot_pair(&ka, &a_id, &kb, &b_id).await;
    let first = write_doc(&ka, &a_id, &doc, "v1").await;
    assert_eq!(first["size"], 2, "{first}");
    // THE SENDER RESTARTS: its leg state is gone and rebuilt; the receiver keeps
    // running, every settled execution still named.
    boot_pair(&ka, &a_id, &kb, &b_id).await;
    let second = write_doc(&ka, &a_id, &doc, "v2-NEW").await;
    assert_eq!(second["size"], 6, "{second}");
    let read = ask(&kb, &doc, json!({"type": "read", "path": "doc.txt"})).await;
    assert_eq!(read["lines"][0]["text"], "v2-NEW", "{read}");
}

// ─── A drop mid-pass releases the called agent's pass ─────────────────

/// An agent whose pass holds state only `on_cancel` frees — the shape of an AI
/// agent's `generating`: dropping the pass's future releases nothing. `pass`
/// with `park` starts a pass that never ends on its own; a `pass` while one is
/// held is refused as busy (the later send that hangs on a wedged agent).
struct PassProbe {
    busy: Arc<AtomicBool>,
    started: Arc<tokio::sync::Notify>,
}

fantastic_kernel::stand_in_verbs!(pass_verbs {
    Pass "pass" { park: Option<bool> },
    Status "status" {}
});

#[async_trait]
impl Handler for PassProbe {
    type Call = pass_verbs::Call;
    fn name(&self) -> &str {
        "pass_probe.tools"
    }
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        pass_verbs::VERBS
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
            pass_verbs::Call::Pass(t) => {
                if self.busy.swap(true, Ordering::SeqCst) {
                    return Ok(Some(json!({"error": "busy"})));
                }
                if t.park == Some(true) {
                    self.started.notify_one();
                    std::future::pending::<()>().await;
                }
                self.busy.store(false, Ordering::SeqCst);
                Ok(Some(json!({"answered": true})))
            }
            pass_verbs::Call::Status(_) => Ok(Some(
                json!({"generating": self.busy.load(Ordering::SeqCst)}),
            )),
            pass_verbs::Call::Reflect(_) => Ok(Some(
                json!({"id": id.0, "sentence": "pass probe", "verbs": {}}),
            )),
        }
    }
    async fn on_cancel(
        &self,
        _id: &AgentId,
        _task: &fantastic_kernel::TaskId,
        _kernel: &Arc<Kernel>,
    ) -> Result<(), BundleError> {
        self.busy.store(false, Ordering::SeqCst);
        Ok(())
    }
}

/// The connection drops while the peer's call is mid-pass on a local agent: the
/// pass ends through `cancel` (its state released), so after a reconnect the
/// next call is served and `status` is idle.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_drop_mid_pass_releases_the_called_agent() {
    let tmp = TempDir::new().unwrap();
    let busy = Arc::new(AtomicBool::new(false));
    let started = Arc::new(tokio::sync::Notify::new());
    let mut kernel = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
        state_dir: tmp.path().join(".fantastic"),
        work_dir: tmp.path().to_path_buf(),
    });
    kernel.bundles.register(WS_HANDLER_MODULE, WsBridgeBundle);
    kernel.bundles.register(
        "pass_probe.tools",
        PassProbe {
            busy: Arc::clone(&busy),
            started: Arc::clone(&started),
        },
    );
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
    let bid = id_for("brg_droppass", &tmp);
    create_bridge(&kernel, &bid, "stand_in", "memory").await;
    let agent = ask(
        &kernel,
        "kernel_state",
        json!({"type": "create_agent", "parent_id": bid, "handler_module": "pass_probe.tools",
               "id": format!("passer_{bid}")}),
    )
    .await;
    assert!(agent.get("error").is_none(), "{agent}");
    let target = format!("passer_{bid}");
    let peer = inject_one(&AgentId::from(bid.as_str()));
    let mut events = kernel.ensure_inbox(&AgentId::from(bid.as_str()));
    let booted = ask(&kernel, &bid, json!({"type": "boot"})).await;
    assert_eq!(booted["booted"], true, "{booted}");

    // the peer's call starts a pass that does not end on its own
    peer.send_frame(
        json!({"type": "call", "id": "peer-pass-1", "target": target,
                           "payload": {"type": "pass", "park": true}}),
    )
    .await
    .unwrap();
    started.notified().await;
    assert!(busy.load(Ordering::SeqCst), "the pass is in flight");

    // the connection drops mid-pass; `bridge_down` is the leg's last word, after
    // the in-flight dispatch has been ended
    peer.close().await;
    loop {
        let ev = tokio::time::timeout(std::time::Duration::from_secs(10), events.recv())
            .await
            .expect("bridge_down arrives")
            .expect("the inbox stays open");
        if ev.payload["type"] == "bridge_down" {
            break;
        }
    }
    assert!(
        !busy.load(Ordering::SeqCst),
        "the drop ended the pass cleanly: its state is released"
    );
    assert_eq!(
        ask(&kernel, &target, json!({"type": "status"})).await["generating"],
        false
    );

    // reconnect, and the next call is served
    let peer = inject_one(&AgentId::from(bid.as_str()));
    let again = ask(&kernel, &bid, json!({"type": "reconnect"})).await;
    assert_eq!(again["booted"], true, "{again}");
    peer.send_frame(
        json!({"type": "call", "id": "peer-pass-2", "target": target,
                           "payload": {"type": "pass"}}),
    )
    .await
    .unwrap();
    let reply = tokio::time::timeout(std::time::Duration::from_secs(30), super::answer(&*peer))
        .await
        .expect("the next call is answered")
        .expect("a frame")
        .into_value();
    assert_eq!(reply["data"], json!({"answered": true}), "{reply}");
}

/// EVERY SETTLE TAKES THE WATCHES' QUEUES IN ONE ORDER (#1329), whatever the order the
/// map gives them: two settles that took them in two orders waited for each other. One
/// that waits for the first queue holds no other.
#[tokio::test]
async fn a_settle_locks_the_served_queues_in_the_order_of_their_names() {
    let kernel = Arc::new(Kernel::new());
    let me = AgentId::from("br_order");
    let (near, _far) = MemoryTransport::pair();
    let state = Arc::new(BridgeState::new(&me, near, "memory".into(), HashSet::new()));
    let mut queues = Vec::new();
    for n in 0..32 {
        let src = format!("agent_{n:02}");
        let reader = AgentId::from(format!("{me}>{src}").as_str());
        let rx = Arc::new(AsyncMutex::new(kernel.ensure_inbox(&reader)));
        queues.push(Arc::clone(&rx));
        let served = Served {
            target: AgentId::from(src.as_str()),
            reader,
            rx,
            task: kernel.spawn_task(&me, "watch_drain", async {}),
        };
        state.served.lock().unwrap().insert(src, served);
    }
    let first = queues[0].lock().await;
    let mut flush = Box::pin(flush_served(&state));
    let waits = futures_util::poll!(&mut flush).is_pending();
    assert!(waits, "it takes every queue");
    let taken = queues[1..].iter().filter(|q| q.try_lock().is_err()).count();
    assert_eq!(taken, 0, "queues held while it waits for the first");
    drop(first);
    assert_eq!(flush.await.len(), 32);
}
