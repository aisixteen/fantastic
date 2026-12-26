//! Unit tests for [`crate::kernel`].
use crate::agent::{AgentRecord, RESERVED_RECORD_KEYS};

use super::*;
use crate::agent::Agent;
use serde_json::{json, Map};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

fn make_agent(id: &str) -> Arc<Agent> {
    Agent::new(
        id.into(),
        None,
        None,
        Map::new(),
        Path::new("/tmp/nowhere").join(id),
        true,
    )
}

#[test]
fn empty_kernel_has_no_root() {
    let k = Kernel::new();
    assert!(k.root().is_none());
}

#[test]
fn register_mints_no_inbox() {
    // AN AGENT DOES NOT GET A QUEUE MERELY BY EXISTING: an auto-vivified queue
    // makes every agent look like a reader to `watch`, and a mirror piles up in
    // a queue nobody drains. `ensure_inbox` IS the reader registration, and only
    // then does an inbox exist.
    let k = Kernel::new();
    let a = make_agent("agent_x");
    k.register(Arc::clone(&a));
    assert!(k.agents.contains_key(&AgentId::from("agent_x")));
    assert!(
        !k.inboxes.contains_key(&AgentId::from("agent_x")),
        "register minted an inbox nobody asked for"
    );
    let _rx = k.ensure_inbox(&AgentId::from("agent_x"));
    assert!(k.inboxes.contains_key(&AgentId::from("agent_x")));
}

#[tokio::test]
async fn ensure_inbox_is_idempotent_and_shares_one_queue() {
    // A reader may call it defensively before every read; a second call must
    // hand back the SAME queue, not a fresh one that silently swallows the mail
    // the first receiver is waiting on.
    let k = Kernel::new();
    let a = make_agent("twice");
    k.register(Arc::clone(&a));
    let id = AgentId::from("twice");
    let _first = k.ensure_inbox(&id);
    let mut second = k.ensure_inbox(&id);
    assert_eq!(k.inboxes.len(), 1, "a second call minted a second inbox");
    let tx = k.inboxes.get(&id).expect("inbox registered").clone();
    tx.send(crate::inbox::InboxItem::text(json!({"type": "ping"})));
    assert_eq!(
        second.try_recv().expect("the one queue holds it").payload["type"],
        "ping"
    );
}

#[test]
fn unregister_drops_both_indexes() {
    let k = Kernel::new();
    let a = make_agent("zap");
    k.register(Arc::clone(&a));
    let _rx = k.ensure_inbox(&AgentId::from("zap"));
    k.unregister(&AgentId::from("zap"));
    assert!(!k.agents.contains_key(&AgentId::from("zap")));
    assert!(!k.inboxes.contains_key(&AgentId::from("zap")));
}

#[test]
fn remove_inbox_drops_the_reader_only() {
    // A browser disconnects, its
    // synthetic queue goes, and the agent it was watching is untouched.
    let k = Kernel::new();
    let a = make_agent("keeper");
    k.register(Arc::clone(&a));
    let id = AgentId::from("keeper");
    let _rx = k.ensure_inbox(&id);
    k.remove_inbox(&id);
    assert!(!k.inboxes.contains_key(&id));
    assert!(k.agents.contains_key(&id), "the agent went with its inbox");
    k.remove_inbox(&id); // idempotent
}

#[test]
fn root_swap_visible_to_all_readers() {
    let k = Arc::new(Kernel::new());
    let root = make_agent("kernel_state");
    k.set_root(Arc::clone(&root));
    let seen = k.root().expect("root set");
    assert_eq!(seen.id, AgentId::from("kernel_state"));
}

#[test]
fn publish_state_reaches_every_subscriber() {
    let k = Kernel::new();
    let count1 = Arc::new(AtomicUsize::new(0));
    let count2 = Arc::new(AtomicUsize::new(0));
    let c1 = Arc::clone(&count1);
    let c2 = Arc::clone(&count2);
    let _t1 = k.add_state_subscriber(Arc::new(move |_ev, _body| {
        c1.fetch_add(1, Ordering::SeqCst);
    }));
    let _t2 = k.add_state_subscriber(Arc::new(move |_ev, _body| {
        c2.fetch_add(1, Ordering::SeqCst);
    }));
    k.publish_state(json!({"type": "test"}));
    k.publish_state(json!({"type": "test"}));
    assert_eq!(count1.load(Ordering::SeqCst), 2);
    assert_eq!(count2.load(Ordering::SeqCst), 2);
}

#[test]
fn a_state_subscriber_may_change_the_subscribers_and_publish_while_it_is_called() {
    // A subscriber that edits the kernel (a grant edit publishes `updated`) re-enters
    // the registry; adding a subscriber needs its write lock, which a read guard held
    // across the callback would never give: one thread, a certain deadlock.
    let k = Arc::new(Kernel::new());
    let seen = Arc::new(AtomicUsize::new(0));
    let late = Arc::new(AtomicUsize::new(0));
    let (weak, seen2, late2) = (Arc::downgrade(&k), Arc::clone(&seen), Arc::clone(&late));
    k.add_state_subscriber(Arc::new(move |ev, _body| {
        if ev["type"] == "outer" {
            let k = weak.upgrade().expect("kernel alive");
            let late3 = Arc::clone(&late2);
            k.add_state_subscriber(Arc::new(move |_ev, _body| {
                late3.fetch_add(1, Ordering::SeqCst);
            }));
            k.publish_state(json!({"type": "inner"}));
        } else {
            seen2.fetch_add(1, Ordering::SeqCst);
        }
    }));
    let (tx, rx) = std::sync::mpsc::channel();
    let k2 = Arc::clone(&k);
    std::thread::spawn(move || {
        k2.publish_state(json!({"type": "outer"}));
        let _ = tx.send(());
    });
    rx.recv_timeout(std::time::Duration::from_secs(10))
        .expect("publishing from inside a subscriber deadlocked");
    assert_eq!(
        seen.load(Ordering::SeqCst),
        1,
        "the inner event reached the subscriber"
    );
    assert_eq!(
        late.load(Ordering::SeqCst),
        1,
        "a subscriber added mid-publish gets the inner event"
    );
}

#[test]
fn a_raising_state_subscriber_prints_and_others_still_receive() {
    // `publish_state` wraps each subscriber call in its own
    // catch and keeps going; a subscriber
    // has no `Result` to fail with, so the equivalent of "raised" is a
    // panic — caught around EACH call so one broken tap never silences the
    // rest, for this event or any later one. (The printed line itself, "
    // [kernel] state subscriber raised: <msg>", is reviewed by inspection:
    // capturing process-wide stderr is not safe under parallel test runs.)
    let k = Kernel::new();
    let before = Arc::new(AtomicUsize::new(0));
    let after = Arc::new(AtomicUsize::new(0));
    let b = Arc::clone(&before);
    let a = Arc::clone(&after);
    let _t1 = k.add_state_subscriber(Arc::new(move |_ev, _body| {
        b.fetch_add(1, Ordering::SeqCst);
    }));
    let _t2: SubscriberToken = k.add_state_subscriber(Arc::new(|_ev, _body| {
        panic!("boom");
    }));
    let _t3 = k.add_state_subscriber(Arc::new(move |_ev, _body| {
        a.fetch_add(1, Ordering::SeqCst);
    }));
    k.publish_state(json!({"type": "test"}));
    assert_eq!(
        before.load(Ordering::SeqCst),
        1,
        "the subscriber registered BEFORE the panicking one still ran"
    );
    assert_eq!(
        after.load(Ordering::SeqCst),
        1,
        "the subscriber registered AFTER the panicking one still ran"
    );
    // A second publish proves the panic did not unregister or poison anything.
    k.publish_state(json!({"type": "test"}));
    assert_eq!(before.load(Ordering::SeqCst), 2);
    assert_eq!(after.load(Ordering::SeqCst), 2);
}

#[test]
fn remove_state_subscriber_detaches() {
    let k = Kernel::new();
    let count = Arc::new(AtomicUsize::new(0));
    let c = Arc::clone(&count);
    let token = k.add_state_subscriber(Arc::new(move |_ev, _body| {
        c.fetch_add(1, Ordering::SeqCst);
    }));
    k.publish_state(json!({"type": "tick"}));
    k.remove_state_subscriber(token);
    k.publish_state(json!({"type": "tick"}));
    // Subscriber fired exactly once, before detach.
    assert_eq!(count.load(Ordering::SeqCst), 1);
    // Re-removing the same token is a no-op.
    k.remove_state_subscriber(token);
}

// ─── #3 / #4 / #5 — record hygiene ──────────────────────────────────

#[test]
fn save_drops_the_ephemeral_subtree_transitively() {
    // Dropping only the ephemeral agent ITSELF left its children behind as
    // orphans — records whose `parent_id` names an agent not in the document —
    // and `load()` rejects exactly that. `save()` emitted a snapshot its own
    // loader refused.
    let kernel = Kernel::new();
    // A PERSISTENT root — `make_agent` builds ephemeral ones.
    let root = Agent::new(
        AgentId::from("kernel_state"),
        None,
        None,
        Map::new(),
        std::path::PathBuf::new(),
        false,
    );
    kernel.register(Arc::clone(&root));
    kernel.set_root(Arc::clone(&root));

    let cli = Agent::new(
        AgentId::from("cli"),
        None,
        Some(root.id.clone()),
        Map::new(),
        std::path::PathBuf::new(),
        true, // EPHEMERAL
    );
    kernel.register(Arc::clone(&cli));
    // A child OF the ephemeral agent, and a grandchild.
    for (id, parent) in [("cli_kid", "cli"), ("cli_grandkid", "cli_kid")] {
        let a = Agent::new(
            AgentId::from(id),
            None,
            Some(AgentId::from(parent)),
            Map::new(),
            std::path::PathBuf::new(),
            false, // NOT ephemeral itself — it is orphaned by its parent
        );
        kernel.register(a);
    }

    let snap = kernel.save();
    let ids: Vec<&str> = snap.agents.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(
        ids,
        vec!["kernel_state"],
        "the ephemeral subtree survived: {ids:?}"
    );

    // The real property: what save() emits, load() accepts.
    let fresh = Kernel::new();
    fresh
        .load(snap)
        .expect("save() must emit a loadable document");
}

#[test]
fn a_reserved_key_is_refused_before_anything_is_torn_down() {
    // A hand-authored `root_path:` once cleared the whole tree and THEN raised.
    // Validation BEFORE teardown is what makes a bad document a no-op.
    let kernel = Kernel::new();
    let root = Agent::new(
        AgentId::from("kernel_state"),
        None,
        None,
        Map::new(),
        std::path::PathBuf::new(),
        false,
    );
    kernel.register(Arc::clone(&root));
    kernel.set_root(Arc::clone(&root));

    for key in RESERVED_RECORD_KEYS {
        let mut meta = Map::new();
        meta.insert(key.to_string(), json!("anything"));
        let state = KernelState {
            agents: vec![AgentRecord {
                id: "kernel_state".into(),
                handler_module: None,
                parent_id: None,
                meta,
            }],
        };
        let err = kernel.load(state).expect_err("{key} must be refused");
        assert!(format!("{err}").contains(key), "{err}");
        // ...and the live tree is UNTOUCHED.
        assert!(
            kernel.agents.contains_key(&AgentId::from("kernel_state")),
            "a refused load tore the tree down anyway"
        );
    }
}

/// A `can` outside the legal shape is refused at load, and the live tree stays.
#[test]
fn a_record_with_a_bad_can_is_refused_at_load() {
    let kernel = Kernel::new();
    let root = Agent::new(
        AgentId::from("kernel_state"),
        None,
        None,
        Map::new(),
        std::path::PathBuf::new(),
        false,
    );
    kernel.register(Arc::clone(&root));
    kernel.set_root(Arc::clone(&root));
    let mut meta = Map::new();
    meta.insert("can".to_string(), json!({"$self": {"call": ["*"]}}));
    let state = KernelState {
        agents: vec![AgentRecord {
            id: "kernel_state".into(),
            handler_module: None,
            parent_id: None,
            meta,
        }],
    };
    let err = kernel.load(state).expect_err("a bad can must be refused");
    assert!(format!("{err}").contains("kernel_state"), "{err}");
    assert!(
        kernel.exists("kernel_state"),
        "a refused load tore the tree down"
    );
    // a record in the one-field shape loads
    let mut meta = Map::new();
    meta.insert(
        "can".to_string(),
        json!({"kernel_state": {"call": ["ping"]}}),
    );
    let ok = KernelState {
        agents: vec![AgentRecord {
            id: "kernel_state".into(),
            handler_module: None,
            parent_id: None,
            meta,
        }],
    };
    kernel.load(ok).expect("a `can` record loads");
}

// ─── The state stream contract ────────────────────────────────

#[test]
fn state_snapshot_is_registration_order_with_in_flight() {
    // The snapshot walks the registry in its own order and
    // reports the handler dispatches running now. Sorting by
    // id with `backlog: 0` for everyone would describe a registry and
    // no workload.
    let k = Kernel::new();
    for id in ["zeta", "alpha", "middle"] {
        k.register(make_agent(id));
    }
    let mut meta = Map::new();
    meta.insert("display_name".into(), json!("Zed"));
    let named = Agent::new(
        AgentId::from("named"),
        None,
        None,
        meta,
        std::path::PathBuf::new(),
        true,
    );
    k.register(Arc::clone(&named));
    named.in_flight_enter();
    named.in_flight_enter();

    let snap = k.state_snapshot();
    let ids: Vec<&str> = snap
        .iter()
        .map(|e| e["agent_id"].as_str().unwrap_or(""))
        .collect();
    assert_eq!(ids, vec!["zeta", "alpha", "middle", "named"]);
    assert_eq!(
        snap[0],
        json!({"agent_id": "zeta", "name": "zeta", "backlog": 0})
    );
    assert_eq!(
        snap[3],
        json!({"agent_id": "named", "name": "Zed", "backlog": 2})
    );
}

#[tokio::test]
async fn state_events_have_a_fixed_shape() {
    // `{agent_id, kind, backlog, sender, summary, payload}` + a `ts` stamped
    // last, then `{agent_id, kind:"drain", backlog}` once the handler returned.
    // Not `{type, sender, target, verb, summary}` — a different shape
    // with a different vocabulary, and `sender` was the TARGET's own id whenever
    // an operator sent.
    let kernel = Arc::new(Kernel::new());
    let a = make_agent("worker");
    kernel.register(Arc::clone(&a));
    let seen = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let sink = Arc::clone(&seen);
    let _t = kernel.add_state_subscriber(Arc::new(move |ev: &Value, _b| {
        sink.lock().expect("sink poisoned").push(ev.clone());
    }));
    let _ = crate::test_support::send_settled(
        &kernel,
        vec![crate::outcome::Item::new(
            a.id.clone(),
            json!({"type": "nope"}),
        )],
    )
    .await;

    let events = seen.lock().expect("sink poisoned").clone();
    let kinds: Vec<&str> = events
        .iter()
        .map(|e| e["kind"].as_str().unwrap_or(""))
        .collect();
    // THE CALL'S EXECUTION ROW first (every `rows_put` is
    // announced, content-free), then the send and its drain.
    assert_eq!(kinds, vec!["row", "send", "drain"], "{events:?}");
    assert_eq!(
        events[0]["row"],
        json!({"id": events[0]["row"]["id"], "kind": "call", "parent": null, "caller": null}),
        "{events:?}"
    );

    let send = &events[1];
    let keys: Vec<&str> = send
        .as_object()
        .expect("object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        vec!["agent_id", "kind", "backlog", "sender", "summary", "payload", "ts"]
    );
    assert_eq!(send["agent_id"], json!("worker"));
    assert_eq!(
        send["backlog"],
        json!(1),
        "in flight while the handler runs"
    );
    assert_eq!(
        send["sender"],
        Value::Null,
        "an operator send carries JSON null, never the target's own id"
    );
    assert_eq!(send["summary"], json!(r#"{"type": "nope"}"#));
    assert_eq!(send["payload"], json!({"type": "nope"}));
    assert!(send["ts"].is_f64());

    let drain = &events[2];
    let dkeys: Vec<&str> = drain
        .as_object()
        .expect("object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(dkeys, vec!["agent_id", "kind", "backlog", "ts"]);
    assert_eq!(drain["backlog"], json!(0));
    assert_eq!(a.in_flight(), 0, "the counter came back down");
}

// ─── `Kernel::shutdown()` ────────────────────────────────────────────
//
// `Kernel.shutdown`: `shutdown_agents` (drain, the verb,
// quiet), the ROOT bundle's `flush_pending`, then the DEPTH-FIRST walk.

/// Records the order hooks fire in, so a test can read the walk.
#[derive(Default)]
struct HookLog {
    order: std::sync::Mutex<Vec<String>>,
}

impl HookLog {
    fn push(&self, s: &str) {
        self.order.lock().expect("log").push(s.to_string());
    }
    fn read(&self) -> Vec<String> {
        self.order.lock().expect("log").clone()
    }
}

struct Hooked {
    log: Arc<HookLog>,
    raises: bool,
    /// `on_shutdown` never finishes (a teardown that hangs).
    hangs: bool,
}

crate::stand_in_verbs!(hooked_verbs { InnerV "inner" {  }, NopeV "nope" {  }, OuterV "outer" {  }, PingV "ping" {  }, TestV "test" {  }, TickV "tick" {  } });
#[async_trait::async_trait]
impl crate::Handler for Hooked {
    type Call = hooked_verbs::Call;
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn name(&self) -> &str {
        "hooked.tools"
    }
    fn verbs(&self) -> &'static [crate::Verb] {
        hooked_verbs::VERBS
    }
    fn record(&self) -> &'static crate::RecordDecl {
        crate::fixture_record!()
    }
    async fn handle(
        &self,
        _id: &AgentId,
        _call: Self::Call,
        _k: &Arc<Kernel>,
    ) -> Result<crate::Reply, crate::bundle::BundleError> {
        Ok(None)
    }
    async fn on_delete(
        &self,
        agent_id: &AgentId,
        _k: &Arc<Kernel>,
    ) -> Result<(), crate::bundle::BundleError> {
        self.log.push(&format!("delete:{}", agent_id.0));
        Ok(())
    }
    async fn on_shutdown(
        &self,
        agent_id: &AgentId,
        _k: &Arc<Kernel>,
    ) -> Result<(), crate::bundle::BundleError> {
        self.log.push(&format!("shutdown:{}", agent_id.0));
        if self.hangs {
            std::future::pending::<()>().await;
        }
        if self.raises {
            return Err("hook blew up".into());
        }
        Ok(())
    }
    async fn flush_pending(
        &self,
        agent_id: &AgentId,
        _k: &Arc<Kernel>,
    ) -> Result<(), crate::bundle::BundleError> {
        self.log.push(&format!("flush:{}", agent_id.0));
        Ok(())
    }
}

async fn hooked_tree(log: &Arc<HookLog>, raises: bool) -> Arc<Kernel> {
    hooked_tree_of(log, raises, false).await
}

async fn hooked_tree_of(log: &Arc<HookLog>, raises: bool, hangs: bool) -> Arc<Kernel> {
    let mut kernel = Kernel::new();
    kernel.bundles.register(
        "hooked.tools",
        Hooked {
            log: Arc::clone(log),
            raises,
            hangs,
        },
    );
    let kernel = Arc::new(kernel);
    let root = Agent::new(
        AgentId::from("kernel_state"),
        Some("hooked.tools".to_string()),
        None,
        serde_json::Map::new(),
        std::path::PathBuf::new(),
        false,
    );
    kernel.register(Arc::clone(&root));
    kernel.set_root(Arc::clone(&root));
    for (id, parent) in [("mid", "kernel"), ("leaf", "mid")] {
        let _ = crate::test_support::send_settled(&kernel, vec![crate::Item::new(
                AgentId::from("kernel"),
                json!({"type":"create_agent","parent_id":parent,"handler_module":"hooked.tools","id":id}),
            )])
            .await;
    }
    kernel
}

/// A bundle with only a DELETE hook.
struct OnlyDelete {
    log: Arc<HookLog>,
}

crate::stand_in_verbs!(onlydelete_verbs { InnerV "inner" {  }, NopeV "nope" {  }, OuterV "outer" {  }, PingV "ping" {  }, TestV "test" {  }, TickV "tick" {  } });
#[async_trait::async_trait]
impl crate::Handler for OnlyDelete {
    type Call = onlydelete_verbs::Call;
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn name(&self) -> &str {
        "only_delete.tools"
    }
    fn verbs(&self) -> &'static [crate::Verb] {
        onlydelete_verbs::VERBS
    }
    fn record(&self) -> &'static crate::RecordDecl {
        crate::fixture_record!()
    }
    async fn handle(
        &self,
        _id: &AgentId,
        _call: Self::Call,
        _k: &Arc<Kernel>,
    ) -> Result<crate::Reply, crate::bundle::BundleError> {
        Ok(None)
    }
    async fn on_delete(
        &self,
        agent_id: &AgentId,
        _k: &Arc<Kernel>,
    ) -> Result<(), crate::bundle::BundleError> {
        self.log.push(&format!("delete:{}", agent_id.0));
        Ok(())
    }
}

/// Shutdown calls `on_shutdown` and only that: a bundle
/// with only `on_delete` has nothing to free at shutdown, and delete's teardown
/// is not run in its place.
#[tokio::test]
async fn shutdown_never_falls_back_to_on_delete() {
    let log = Arc::new(HookLog::default());
    let mut kernel = Kernel::new();
    kernel.bundles.register(
        "only_delete.tools",
        OnlyDelete {
            log: Arc::clone(&log),
        },
    );
    let kernel = Arc::new(kernel);
    let root = Agent::new(
        AgentId::from("kernel_state"),
        None,
        None,
        serde_json::Map::new(),
        std::path::PathBuf::new(),
        false,
    );
    kernel.register(Arc::clone(&root));
    kernel.set_root(Arc::clone(&root));
    let _ = crate::test_support::send_settled(&kernel, vec![crate::Item::new(
            AgentId::from("kernel"),
            json!({"type":"create_agent","parent_id":"kernel","handler_module":"only_delete.tools","id":"od"}),
        )])
        .await;
    kernel.shutdown().await;
    assert!(log.read().is_empty(), "{:?}", log.read());
}

/// #1153: the `on_shutdown` hooks share ONE limit, so hung hooks cannot push a stop past
/// its budget; every hook is still reached, children before their parent.
#[tokio::test(start_paused = true)]
async fn hung_shutdown_hooks_share_one_limit() {
    let log = Arc::new(HookLog::default());
    let kernel = hooked_tree_of(&log, false, true).await;
    let t0 = tokio::time::Instant::now();
    kernel.shutdown().await;
    let took = t0.elapsed();
    let walk = std::time::Duration::from_secs_f64(crate::kernel::SHUTDOWN_VERB_TIMEOUT);
    // the root's flush_pending, then a walk of three hung hooks: one limit for the walk
    assert!(took <= walk * 2, "{took:?}");
    let order = log.read();
    for id in ["leaf", "mid", "kernel_state"] {
        assert!(order.contains(&format!("shutdown:{id}")), "{order:?}");
    }
}

#[tokio::test]
async fn shutdown_walks_depth_first_after_the_flush_hook() {
    let log = Arc::new(HookLog::default());
    let kernel = hooked_tree(&log, false).await;
    kernel.shutdown().await;
    let order = log.read();
    // The ROOT's `flush_pending` runs BEFORE the walk (the persister writes its
    // last window while its provider child is still alive), then children before
    // their parent.
    assert_eq!(
        order,
        vec![
            "flush:kernel_state",
            "shutdown:leaf",
            "shutdown:mid",
            "shutdown:kernel_state",
        ],
        "{order:?}"
    );
}

#[tokio::test]
async fn shutdown_prefers_on_shutdown_over_on_delete_and_is_idempotent() {
    let log = Arc::new(HookLog::default());
    let kernel = hooked_tree(&log, false).await;
    kernel.shutdown().await;
    let once = log.read();
    assert!(
        once.iter().all(|e| !e.starts_with("delete:")),
        "on_delete must not fire for a shutdown: {once:?}"
    );
    kernel.shutdown().await;
    assert_eq!(log.read(), once, "a second shutdown does nothing");
}

#[tokio::test]
async fn shutdown_continues_on_a_raising_hook() {
    let log = Arc::new(HookLog::default());
    let kernel = hooked_tree(&log, true).await;
    kernel.shutdown().await;
    let order = log.read();
    // Every agent was still visited — teardown is not refusable.
    for want in ["shutdown:leaf", "shutdown:mid", "shutdown:kernel_state"] {
        assert!(order.contains(&want.to_string()), "{order:?}");
    }
}

// ─── the shutdown sweep writes NOTHING ───────────────────────────────
//
// The sweep asks `a.advertises("shutdown")`, which reads the
// bundle module's `VERBS` table — no dispatch, so no message id, no call row,
// no task, no ledger execution. A `send({type:reflect})` to every agent for the
// same answer would write one `call`/`reflect` row per agent plus an `internal`
// roster row per node of the tree.

/// Declares no verb of its own, and counts how often the handler is asked anything.
struct DeclaresNone {
    calls: Arc<AtomicUsize>,
}

/// Declares `shutdown`, and counts how often the handler is asked anything.
struct DeclaresShutdown {
    calls: Arc<AtomicUsize>,
}

crate::stand_in_verbs!(declares_shutdown_verbs { ShutdownV "shutdown" {  } });

#[async_trait::async_trait]
impl crate::Handler for DeclaresNone {
    type Call = crate::test_support::NoCall;
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn name(&self) -> &str {
        "declares.tools"
    }
    fn verbs(&self) -> &'static [crate::Verb] {
        crate::test_support::no_verbs()
    }
    fn record(&self) -> &'static crate::RecordDecl {
        crate::fixture_record!()
    }
    async fn handle(
        &self,
        _id: &AgentId,
        _call: Self::Call,
        _k: &Arc<Kernel>,
    ) -> Result<crate::Reply, crate::bundle::BundleError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(Some(json!({"sentence": "declares"})))
    }
}

#[async_trait::async_trait]
impl crate::Handler for DeclaresShutdown {
    type Call = declares_shutdown_verbs::Call;
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn name(&self) -> &str {
        "declares.tools"
    }
    fn verbs(&self) -> &'static [crate::Verb] {
        declares_shutdown_verbs::VERBS
    }
    fn record(&self) -> &'static crate::RecordDecl {
        crate::fixture_record!()
    }
    async fn handle(
        &self,
        _id: &AgentId,
        call: Self::Call,
        _k: &Arc<Kernel>,
    ) -> Result<crate::Reply, crate::bundle::BundleError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(match call {
            declares_shutdown_verbs::Call::Reflect(_) => Some(json!({"sentence": "declares"})),
            declares_shutdown_verbs::Call::ShutdownV(_) => None,
        })
    }
}

async fn declaring_tree(shutdown: bool, calls: &Arc<AtomicUsize>) -> Arc<Kernel> {
    let mut kernel = Kernel::new();
    if shutdown {
        kernel.bundles.register(
            "declares.tools",
            DeclaresShutdown {
                calls: Arc::clone(calls),
            },
        );
    } else {
        kernel.bundles.register(
            "declares.tools",
            DeclaresNone {
                calls: Arc::clone(calls),
            },
        );
    }
    let kernel = Arc::new(kernel);
    let root = Agent::new(
        AgentId::from("kernel_state"),
        None,
        None,
        Map::new(),
        std::path::PathBuf::new(),
        false,
    );
    kernel.register(Arc::clone(&root));
    kernel.set_root(Arc::clone(&root));
    let _ = crate::test_support::send_settled(
        &kernel,
        vec![crate::Item::new(
            AgentId::from("kernel"),
            json!({"type":"create_agent","parent_id":"kernel",
                   "handler_module":"declares.tools","id":"node"}),
        )],
    )
    .await;
    kernel
}

/// How many execution rows (still in RAM — this kernel never started) are ABOUT
/// `agent`.
fn rows_about(kernel: &Arc<Kernel>, agent: &str) -> usize {
    kernel
        .rows
        .all()
        .iter()
        .filter(|r| r.get("agent").and_then(Value::as_str) == Some(agent))
        .count()
}

#[tokio::test]
async fn the_shutdown_sweep_mints_no_id_and_writes_no_row() {
    let calls = Arc::new(AtomicUsize::new(0));
    let kernel = declaring_tree(false, &calls).await;
    let before_id = kernel.rows.next_id();
    let before_rows = rows_about(&kernel, "node");
    let seen = calls.load(Ordering::SeqCst);

    let reply = kernel.shutdown_agents().await;

    assert_eq!(
        kernel.rows.next_id(),
        before_id,
        "the advertises read mints no message id"
    );
    assert_eq!(
        rows_about(&kernel, "node"),
        before_rows,
        "the VERBS lookup leaves no call row and no internal roster row"
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        seen,
        "the bundle is NOT asked — its verb table is read statically (`verbs`)"
    );
    assert_eq!(reply["shut"], json!([]), "nothing declares `shutdown`");
}

#[tokio::test]
async fn a_bundle_that_declares_shutdown_is_still_the_one_told() {
    let calls = Arc::new(AtomicUsize::new(0));
    let kernel = declaring_tree(true, &calls).await;
    let before_rows = rows_about(&kernel, "node");

    let reply = kernel.shutdown_agents().await;

    assert_eq!(reply["shut"], json!(["node"]));
    // Telling it is KERNEL BOOKKEEPING — the handler run directly, not a send —
    // so neither the discovery read nor the `shutdown` itself writes a row.
    assert_eq!(
        rows_about(&kernel, "node"),
        before_rows,
        "the shutdown is the kernel's bookkeeping, not a call"
    );
}

#[test]
fn an_in_memory_kernel_has_no_folders() {
    let k = Kernel::new();
    assert!(k.state_dir().is_err());
    assert!(k.work_dir().is_err());
}

#[test]
fn record_root_follows_the_one_rule() {
    let k = Kernel::with_storage(StorageMode::Disk {
        state_dir: PathBuf::from("/s"),
        work_dir: PathBuf::from("/w"),
    });
    let own = Path::new("/s/agents/me");
    let at = |raw: &str| k.record_root(raw, own).unwrap();
    assert_eq!(at("@state"), (PathBuf::from("/s"), ".".to_string()));
    assert_eq!(at("@state/web"), (PathBuf::from("/s"), "web".to_string()));
    assert_eq!(at("@self"), (own.to_path_buf(), ".".to_string()));
    assert_eq!(at("@self/x/y"), (own.to_path_buf(), "x/y".to_string()));
    assert_eq!(at("sub"), (PathBuf::from("/w"), "sub".to_string()));
    assert_eq!(at(""), (PathBuf::from("/w"), String::new()));
    assert_eq!(at("/abs/p"), (PathBuf::from("/w"), "/abs/p".to_string()));
    assert_eq!(at("@statex"), (PathBuf::from("/w"), "@statex".to_string()));
    assert_eq!(
        at("@selfish/x"),
        (PathBuf::from("/w"), "@selfish/x".to_string())
    );
    assert_eq!(
        k.record_root("@self", Path::new("")),
        Err("@self: the agent has no folder".to_string())
    );
}

#[tokio::test]
async fn a_shutdown_request_wakes_the_serve_loop_even_when_made_first() {
    let k = Kernel::new();
    // Made BEFORE anyone waits: the permit is kept, so the wait returns.
    k.request_shutdown();
    tokio::time::timeout(std::time::Duration::from_secs(5), k.shutdown_requested())
        .await
        .expect("a shutdown asked for first still wakes the waiter");
    // Idempotent: extra requests collapse to one wake-up.
    k.request_shutdown();
    k.request_shutdown();
    tokio::time::timeout(std::time::Duration::from_secs(5), k.shutdown_requested())
        .await
        .expect("one wake-up");
    assert!(
        tokio::time::timeout(
            std::time::Duration::from_millis(100),
            k.shutdown_requested()
        )
        .await
        .is_err(),
        "the second request collapsed into the first"
    );
}

#[test]
fn a_restart_cut_is_worded_and_nothing_is_taken_from_a_fresh_kernel() {
    assert!(!crate::executions::cut_by_restart().is_empty());
    let k = Kernel::new();
    assert!(k.take_cut(&AgentId::from("nobody")).is_empty());
}

#[test]
fn the_ledger_cap_is_set_through_the_kernel() {
    let k = Kernel::new();
    k.set_ledger_cap(Some(3));
    assert_eq!(k.ledger.cap(), Some(3));
    k.set_ledger_cap(None);
    assert_eq!(k.ledger.cap(), None);
}

#[tokio::test]
async fn pruning_without_a_store_removes_nothing() {
    let k = Arc::new(Kernel::new());
    assert_eq!(k.prune_executions().await, 0);
}

#[test]
fn the_kernel_declares_its_verbs() {
    assert!(!crate::declared::kernel_verbs().is_empty());
}

/// #1153: the stop's limits, each at its worst, sum to the 120 s budget: the quiet, the
/// settle, three flush steps of 30 s, the walk and the host's checkpoint.
#[test]
fn the_stop_limits_sum_to_the_budget() {
    use crate::kernel::{
        FLUSH_STEP_TIMEOUT, QUIET_TIMEOUT, SETTLE_TIMEOUT, SHUTDOWN_VERB_TIMEOUT, STOP_BUDGET,
    };
    assert_eq!(FLUSH_STEP_TIMEOUT, 30.0, "a flush step gets 30 s");
    let steps =
        std::time::Duration::from_secs_f64(FLUSH_STEP_TIMEOUT * 3.0 + SHUTDOWN_VERB_TIMEOUT * 2.0);
    assert_eq!(QUIET_TIMEOUT + SETTLE_TIMEOUT + steps, STOP_BUDGET);
    assert!(crate::kernel::INTERACTIVE_QUIET < QUIET_TIMEOUT);
}

/// An edit of the lines of an agent that is not there, or one its bundle refuses, changes
/// no record and publishes nothing.
#[test]
fn a_can_edit_with_no_agent_or_a_bundles_no_changes_nothing() {
    struct Closed;
    #[async_trait::async_trait]
    impl crate::Handler for Closed {
        type Call = crate::test_support::NoCall;
        fn man(&self) -> &'static str {
            "A test stand-in."
        }
        fn name(&self) -> &str {
            "closed"
        }
        fn verbs(&self) -> &'static [crate::Verb] {
            crate::test_support::no_verbs()
        }
        fn record(&self) -> &'static crate::RecordDecl {
            crate::fixture_record!()
        }
        fn validate_meta(
            &self,
            meta: &Map<String, Value>,
            _record: &Map<String, Value>,
        ) -> Option<String> {
            meta.contains_key("can")
                .then(|| "a closed agent takes no lines".to_string())
        }
        async fn handle(
            &self,
            _id: &AgentId,
            _call: Self::Call,
            _k: &Arc<Kernel>,
        ) -> Result<crate::Reply, crate::BundleError> {
            Ok(None)
        }
    }
    let mut kernel = Kernel::new();
    kernel.bundles.register("closed.tools", Closed);
    let agent = Agent::new(
        AgentId::from("shut"),
        Some("closed.tools".to_string()),
        None,
        Map::new(),
        std::path::PathBuf::new(),
        true,
    );
    kernel.register(Arc::clone(&agent));
    let seen: Arc<std::sync::Mutex<Vec<Value>>> = Arc::default();
    let tap = Arc::clone(&seen);
    kernel.add_state_subscriber(Arc::new(move |v: &Value, _| {
        tap.lock().unwrap().push(v.clone());
    }));
    let add = |can: &mut Map<String, Value>, _: &Map<String, Value>| {
        can.insert("x".to_string(), json!({"call": ["read"]}));
        Ok(true)
    };
    assert_eq!(
        kernel.edit_can(&AgentId::from("gone"), add),
        Err("no such agent".to_string())
    );
    assert_eq!(
        kernel.edit_can(&agent.id, add),
        Err("a closed agent takes no lines".to_string())
    );
    assert!(!agent.meta.read().unwrap().contains_key("can"));
    assert!(seen.lock().unwrap().is_empty());
}

/// An id no create would take is refused when a document carries it, and the live tree
/// stays: an id becomes a folder name and an address.
#[test]
fn a_document_with_an_id_no_create_takes_is_refused_before_anything_is_torn_down() {
    let record = |id: &str, parent: Option<&str>| AgentRecord {
        id: id.into(),
        handler_module: None,
        parent_id: parent.map(str::to_string),
        meta: Map::new(),
    };
    let kernel = Kernel::new();
    kernel
        .load(KernelState {
            agents: vec![
                record("kernel_state", None),
                record("kept", Some("kernel_state")),
            ],
        })
        .expect("a sound document loads");
    for bad in ["../up", "a/b", "g1|desk", ".hidden", "42"] {
        let err = kernel
            .load(KernelState {
                agents: vec![
                    record("kernel_state", None),
                    record(bad, Some("kernel_state")),
                ],
            })
            .expect_err(bad)
            .to_string();
        let named = format!("invalid kernel snapshot: record '{bad}': load: argument 'id' must be");
        assert!(err.starts_with(&named), "{err}");
        assert!(kernel.exists("kept"), "{bad}: the live tree went");
    }
}
