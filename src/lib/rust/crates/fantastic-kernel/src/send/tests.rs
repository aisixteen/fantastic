//! Unit tests for [`crate::send`].
use crate::outcome::{Blob, Item, Step};

use super::*;
use crate::agent::Agent;
use crate::test_support::as_agent;
use serde_json::Map;
use std::path::Path;

/// One BINARY item through the batch — the only send path; bytes ride beside
/// the payload (`Item::with_binary`).
async fn send_bin(
    kernel: &Arc<Kernel>,
    target: &AgentId,
    payload: Value,
    blob: Vec<u8>,
) -> (Value, Option<Vec<u8>>) {
    let out = crate::test_support::send_settled(
        kernel,
        vec![Item::new(target.clone(), payload).with_binary_key("bytes", blob)],
    )
    .await
    .remove(0);
    (out.result, out.body.map(|b| b.bytes.to_vec()))
}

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
fn summarize_never_truncates() {
    // Never cut: a summary that silently drops the end of
    // a payload lies about what was sent, and the reader cannot tell a short payload
    // from a cut one — while the dropped part is exactly what you opened telemetry
    // to find. Eliding is a RENDER decision, where whoever is looking can see it
    // happen. Mirrors py `test_summary_shrinks_bytes_but_never_truncates`.
    let big = "x".repeat(500);
    let v = json!({ "text": big });
    let s = summarize_payload(&v, None);
    assert!(s.contains(&big), "the payload must survive whole");
    assert!(!s.ends_with("..."));
}

#[test]
fn summarize_short_payload_unchanged() {
    let v = json!({"type": "ping"});
    let s = summarize_payload(&v, None);
    // Separators are `, ` and `: `, not the compact form.
    assert_eq!(s, r#"{"type": "ping"}"#);
}

#[test]
fn current_sender_outside_scope_is_none() {
    assert!(current_sender().is_none());
}

#[tokio::test]
async fn the_dispatch_identity_propagates_to_nested_async() {
    let r = as_agent(AgentId::from("alice"), async {
        current_sender().map(|s| s.0)
    })
    .await;
    assert_eq!(r.as_deref(), Some("alice"));
}

#[tokio::test]
async fn send_to_missing_target_returns_error() {
    let kernel = Arc::new(Kernel::new());
    let v = crate::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from("nope"), json!({"type": "ping"}))],
    )
    .await
    .remove(0)
    .result;
    assert!(v["error"].as_str().unwrap_or("").contains("no agent"));
}

#[tokio::test]
async fn send_kernel_alias_routes_to_root() {
    let kernel = Arc::new(Kernel::new());
    let root = make_agent("kernel_state");
    kernel.register(Arc::clone(&root));
    kernel.set_root(Arc::clone(&root));
    // Root has no handler_module → reflect is answered natively.
    let v = crate::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel"),
            json!({"type": "reflect"}),
        )],
    )
    .await
    .remove(0)
    .result;
    // Reflect returns at least an id + a tree (full shape exercised
    // in reflect.rs tests + integration tests).
    assert!(v.is_object(), "reflect must return an object: {v:?}");
}

#[tokio::test]
async fn watch_then_emit_fans_payload_to_watcher() {
    let kernel = Arc::new(Kernel::new());
    let src = make_agent("src");
    kernel.register(Arc::clone(&src));
    let watcher = make_agent("watcher");
    kernel.register(Arc::clone(&watcher));
    let mut rx_watcher = kernel.ensure_inbox(&watcher.id);
    crate::send::as_operator(kernel.watch(&AgentId::from("src"), AgentId::from("watcher"))).await;
    crate::send::as_operator(kernel.emit(&AgentId::from("src"), json!({"type": "hello", "k": 1})))
        .await;
    // Watcher receives the RAW emit payload (see
    // `Kernel::fanout`). A state subscriber gets the `kind:"emit"` event;
    // a watcher sees what was actually emitted.
    let got = tokio::time::timeout(std::time::Duration::from_millis(100), rx_watcher.recv())
        .await
        .expect("watcher receive within 100ms")
        .expect("channel still open");
    assert_eq!(got.payload["type"], "hello");
    assert_eq!(got.payload["k"], 1);
}

#[tokio::test]
async fn unwatch_stops_fanout() {
    let kernel = Arc::new(Kernel::new());
    let src = make_agent("src");
    kernel.register(Arc::clone(&src));
    let watcher = make_agent("watcher");
    kernel.register(Arc::clone(&watcher));
    let mut rx_w = kernel.ensure_inbox(&watcher.id);
    crate::send::as_operator(kernel.watch(&AgentId::from("src"), AgentId::from("watcher"))).await;
    kernel
        .unwatch(&AgentId::from("src"), &AgentId::from("watcher"))
        .await;
    crate::send::as_operator(kernel.emit(&AgentId::from("src"), json!({"type": "after_unwatch"})))
        .await;
    // Nothing queued.
    assert!(
        rx_w.try_recv().is_none(),
        "an unwatched mirror still delivered"
    );
}

/// #1324: a watch lasts as long as its asker's line: once the line is gone nothing more is
/// mirrored to the reader it registered; the operator's own watch goes on.
#[tokio::test]
async fn a_watch_ends_with_the_line_it_was_asked_under() {
    let kernel = Arc::new(Kernel::new());
    let root = make_agent("kernel_state");
    kernel.register(Arc::clone(&root));
    kernel.set_root(root);
    let src = AgentId::from("src");
    kernel.register(granted("src", Some("kernel_state"), json!({})));
    let line = json!({"src": {"call": ["watch"]}});
    kernel.register(granted("spy", Some("kernel_state"), line));
    let mut spy = kernel.ensure_inbox(&AgentId::from("spy_reader"));
    let mut op = kernel.ensure_inbox(&AgentId::from("op_reader"));
    let asked = kernel.watch(&src, AgentId::from("spy_reader"));
    let refused = crate::test_support::as_agent(AgentId::from("spy"), asked).await;
    assert!(refused.is_none(), "{refused:?}");
    crate::send::as_operator(kernel.watch(&src, AgentId::from("op_reader"))).await;
    let say = |n: i64| crate::send::as_operator(kernel.emit(&src, json!({"type": "say", "n": n})));
    say(1).await;
    assert_eq!(spy.try_recv().expect("mirrored").payload["n"], 1);
    kernel
        .edit_can(&AgentId::from("spy"), |c, _| Ok(c.remove("src").is_some()))
        .expect("edited");
    say(2).await;
    assert!(spy.try_recv().is_none(), "mirrored without a line");
    assert_eq!(op.try_recv().expect("mirrored").payload["n"], 1);
    assert_eq!(op.try_recv().expect("mirrored").payload["n"], 2);
}

/// An emit onto ANOTHER agent's inbox needs an `emit` line in the emitter's
/// `can`; a denied emit is dropped. Emitting on your own inbox is position, so
/// every bundle publishes with no line.
#[tokio::test]
async fn emit_on_another_agent_needs_an_emit_line() {
    let kernel = Arc::new(Kernel::new());
    let root = make_agent("root");
    kernel.register(Arc::clone(&root));
    kernel.set_root(Arc::clone(&root));
    kernel.register(granted(
        "em_open",
        Some("root"),
        json!({"em_target": {"call": ["emit"]}}),
    ));
    kernel.register(granted("em_closed", Some("root"), json!({})));
    kernel.register(granted("em_target", Some("root"), json!({})));
    let mut rx = kernel.ensure_inbox(&AgentId::from("em_target"));
    let target = AgentId::from("em_target");
    as_agent(AgentId::from("em_closed"), {
        let kernel = Arc::clone(&kernel);
        let target = target.clone();
        async move { kernel.emit(&target, json!({"type": "poke", "n": 1})).await }
    })
    .await;
    assert!(
        rx.try_recv().is_none(),
        "an emit with no emit line must be dropped"
    );
    as_agent(AgentId::from("em_open"), {
        let kernel = Arc::clone(&kernel);
        let target = target.clone();
        async move { kernel.emit(&target, json!({"type": "poke", "n": 2})).await }
    })
    .await;
    let got = rx.try_recv().expect("the granted emit landed");
    assert_eq!(*got.payload, json!({"type": "poke", "n": 2}));
    // emitting on your OWN inbox — position
    as_agent(AgentId::from("em_target"), {
        let kernel = Arc::clone(&kernel);
        let target = target.clone();
        async move { kernel.emit(&target, json!({"type": "self", "n": 3})).await }
    })
    .await;
    assert_eq!(rx.try_recv().expect("own emit").payload["n"], 3);
}

#[tokio::test]
async fn a_binary_item_to_a_missing_target_is_refused() {
    let kernel = Arc::new(Kernel::new());
    let (v, body) = send_bin(
        &kernel,
        &AgentId::from("nope"),
        json!({"type": "frob"}),
        vec![1, 2, 3],
    )
    .await;
    assert!(v["error"].as_str().unwrap_or("").contains("no agent"));
    assert_eq!(body, None);
}

#[tokio::test]
async fn a_binary_item_routes_through_bundle_handle_binary() {
    use crate::bundle::{BundleError, BundleRegistry, Handler, Reply};
    struct EchoBytes;
    #[async_trait::async_trait]
    impl Handler for EchoBytes {
        type Call = sent_verbs::Call;
        fn man(&self) -> &'static str {
            "A test stand-in."
        }
        fn name(&self) -> &str {
            "echo_bytes"
        }
        fn verbs(&self) -> &'static [crate::Verb] {
            sent_verbs::VERBS
        }
        fn record(&self) -> &'static crate::RecordDecl {
            crate::fixture_record!()
        }
        async fn handle(
            &self,
            _agent_id: &AgentId,
            _call: Self::Call,
            _kernel: &Arc<Kernel>,
        ) -> Result<Reply, BundleError> {
            Ok(Some(json!({"error": "text path not exercised here"})))
        }
        async fn handle_binary(
            &self,
            _agent_id: &AgentId,
            _call: Self::Call,
            body: Option<crate::outcome::Blob>,
            _kernel: &Arc<Kernel>,
        ) -> Result<(Reply, Option<crate::outcome::Blob>), BundleError> {
            let blob: Vec<u8> = body.map(|b| b.bytes.to_vec()).unwrap_or_default();
            // Echo the bytes back as the reply BODY (symmetric channel).
            let len = blob.len();
            Ok((
                Some(json!({"ok": true, "len": len})),
                Some(Blob::key("bytes", blob)),
            ))
        }
    }
    let mut kernel = Kernel::new();
    let mut reg = BundleRegistry::new();
    reg.register("echo_bytes.tools", EchoBytes);
    kernel.bundles = reg;
    let kernel = Arc::new(kernel);
    let agent = Agent::new(
        AgentId::from("eb"),
        Some("echo_bytes.tools".to_string()),
        None,
        Map::new(),
        Path::new("/tmp/nowhere").join("eb"),
        true,
    );
    kernel.register(Arc::clone(&agent));
    let (reply, body) = send_bin(
        &kernel,
        &AgentId::from("eb"),
        json!({"type": "ingest"}),
        vec![0u8; 64],
    )
    .await;
    assert_eq!(reply["ok"], true);
    assert_eq!(reply["len"], 64);
    // Symmetric channel: bytes flow back as the reply body too.
    assert_eq!(body.expect("a chunk came back").len(), 64);
}

#[tokio::test]
async fn binary_dispatch_refusals_match_the_text_channel() {
    // There is ONE dispatch path for both channels, so a binary send to
    // a bare agent (no handler_module) or one whose bundle is not installed
    // answers the exact same UNHANDLED shape + `verb` the text channel does —
    // not a different, binary-only wording.
    let kernel = Arc::new(Kernel::new());
    let bare = make_agent("bare");
    kernel.register(Arc::clone(&bare));
    let (v, body) = send_bin(
        &kernel,
        &AgentId::from("bare"),
        json!({"type": "ingest"}),
        vec![1],
    )
    .await;
    assert_eq!(v["reason"], "unhandled");
    assert_eq!(v["verb"], "ingest");
    assert_eq!(
        v["error"],
        "agent 'bare' has no handler_module; cannot answer verb 'ingest'"
    );
    assert_eq!(body, None);

    let orphan = Agent::new(
        AgentId::from("orphan_b"),
        Some("nope_state.tools".to_string()),
        None,
        Map::new(),
        Path::new("/tmp/nowhere").join("orphan_b"),
        true,
    );
    kernel.register(Arc::clone(&orphan));
    let (v, body) = send_bin(
        &kernel,
        &AgentId::from("orphan_b"),
        json!({"type": "ingest"}),
        vec![1],
    )
    .await;
    assert_eq!(v["reason"], "unhandled");
    assert_eq!(v["verb"], "ingest");
    assert_eq!(
        v["error"],
        "agent 'orphan_b': handler_module 'nope_state.tools' cannot be \
         imported in this runtime: ModuleNotFoundError: No module named \
         'nope_state'"
    );
    assert_eq!(body, None);
}

#[tokio::test]
async fn a_binary_bundle_error_settles_raised() {
    // A bundle error on the binary channel settles `raised:true`,
    // exactly like the text channel's bundle-error path.
    use crate::bundle::{BundleError, BundleRegistry, Handler, Reply};
    struct Boom;
    #[async_trait::async_trait]
    impl Handler for Boom {
        type Call = sent_verbs::Call;
        fn man(&self) -> &'static str {
            "A test stand-in."
        }
        fn name(&self) -> &str {
            "boom"
        }
        fn verbs(&self) -> &'static [crate::Verb] {
            sent_verbs::VERBS
        }
        fn record(&self) -> &'static crate::RecordDecl {
            crate::fixture_record!()
        }
        async fn handle(
            &self,
            _agent_id: &AgentId,
            _call: Self::Call,
            _kernel: &Arc<Kernel>,
        ) -> Result<Reply, BundleError> {
            Ok(None)
        }
        async fn handle_binary(
            &self,
            _agent_id: &AgentId,
            _call: Self::Call,
            _body: Option<crate::outcome::Blob>,
            _kernel: &Arc<Kernel>,
        ) -> Result<(Reply, Option<crate::outcome::Blob>), BundleError> {
            Err(BundleError::from("kaboom"))
        }
    }
    let mut kernel = Kernel::new();
    let mut reg = BundleRegistry::new();
    reg.register("boom.tools", Boom);
    kernel.bundles = reg;
    let kernel = Arc::new(kernel);
    let agent = Agent::new(
        AgentId::from("bm"),
        Some("boom.tools".to_string()),
        None,
        Map::new(),
        Path::new("/tmp/nowhere").join("bm"),
        true,
    );
    kernel.register(Arc::clone(&agent));
    let (v, body) = send_bin(
        &kernel,
        &AgentId::from("bm"),
        json!({"type": "ingest"}),
        vec![1],
    )
    .await;
    assert_eq!(v["raised"], true);
    assert!(v["error"].as_str().unwrap().contains("kaboom"));
    assert_eq!(body, None);
}

#[tokio::test]
async fn reflect_tree_ids_lists_every_agent_of_the_tree() {
    // `list_agents` folded into `reflect`: the flat id index of the root's tree,
    // in registration order, root first.
    let kernel = Arc::new(Kernel::new());
    let a = make_agent("a_1");
    kernel.register(Arc::clone(&a));
    kernel.set_root(Arc::clone(&a));
    let b = Agent::new(
        AgentId::from("b_1"),
        None,
        Some(AgentId::from("a_1")),
        Map::new(),
        Path::new("/tmp/nowhere").join("b_1"),
        true,
    );
    kernel.register(Arc::clone(&b));
    a.add_child(b);
    let v = crate::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("a_1"),
            json!({"type": "reflect", "tree": "ids"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(v["tree"], json!(["a_1", "b_1"]), "{v}");
}

#[tokio::test]
async fn handler_module_not_installed_is_the_unhandled_shape() {
    // `agent <id!r>: handler_module <hm!r> cannot be imported in this
    // runtime: <tail>` — the stable PREFIX is pinned; the exception tail is
    // not (its own wording drifts between runs), so only the prefix and
    // the `reason`/`verb` machine fields are checked.
    let kernel = Arc::new(Kernel::new());
    let root = make_agent("kernel_state");
    kernel.register(Arc::clone(&root));
    kernel.set_root(Arc::clone(&root));
    let orphan = Agent::new(
        AgentId::from("orphan"),
        Some("nope_state.tools".to_string()),
        Some(AgentId::from("kernel_state")),
        Map::new(),
        Path::new("/tmp/nowhere").join("orphan"),
        true,
    );
    kernel.register(Arc::clone(&orphan));
    let v = crate::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("orphan"),
            json!({"type": "reflect"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(v["reason"], "unhandled");
    assert_eq!(v["verb"], "reflect");
    assert_eq!(
        v["error"],
        "agent 'orphan': handler_module 'nope_state.tools' cannot be \
         imported in this runtime: ModuleNotFoundError: No module named \
         'nope_state'"
    );
}

// ─── #2 — current_origin: the CALLER, not the callee ────────────────

#[tokio::test]
async fn a_handler_reads_its_caller_not_itself() {
    // `current_sender()` inside a handler is that handler's OWN agent — the
    // callee. A bundle whose payload NAMES a resource needs the CALLER, which
    // is what `current_origin()` carries.
    use crate::bundle::{BundleError, BundleRegistry, Handler, Reply};
    use crate::send::current_origin;
    use crate::test_support::as_agent;
    use std::sync::Mutex;

    static SEEN: Mutex<Option<(Option<String>, Option<String>)>> = Mutex::new(None);

    struct Spy;
    #[async_trait::async_trait]
    impl Handler for Spy {
        type Call = sent_verbs::Call;
        fn man(&self) -> &'static str {
            "A test stand-in."
        }
        fn name(&self) -> &str {
            "origin_spy"
        }
        fn verbs(&self) -> &'static [crate::Verb] {
            sent_verbs::VERBS
        }
        fn record(&self) -> &'static crate::RecordDecl {
            crate::fixture_record!()
        }
        async fn handle(
            &self,
            _agent_id: &AgentId,
            _call: Self::Call,
            _kernel: &Arc<Kernel>,
        ) -> Result<Reply, BundleError> {
            *SEEN.lock().unwrap() = Some((
                crate::send::current_sender().map(|a| a.0),
                current_origin().map(|a| a.0),
            ));
            Ok(Some(json!({"ok": true})))
        }
    }

    let mut kernel = Kernel::new();
    let mut reg = BundleRegistry::new();
    reg.register("origin_spy.tools", Spy);
    kernel.bundles = reg;
    let kernel = Arc::new(kernel);

    // The agent half of this test needs a line: the caller holds `call *` on the
    // spy; the spy keeps no list of callers.
    let spy = Agent::new(
        AgentId::from("spy"),
        Some("origin_spy.tools".to_string()),
        None,
        Map::new(),
        Path::new("/tmp/nowhere").join("spy"),
        true,
    );
    kernel.register(Arc::clone(&spy));

    let mut caller_meta = Map::new();
    caller_meta.insert("can".into(), json!({"spy": {"call": ["*"]}}));
    let caller = Agent::new(
        AgentId::from("caller"),
        None,
        None,
        caller_meta,
        Path::new("/tmp/nowhere").join("caller"),
        true,
    );
    kernel.register(Arc::clone(&caller));

    // OPERATOR send: there is no caller, so there is no origin.
    let r = crate::test_support::send_settled(
        &kernel,
        vec![Item::new(spy.id.clone(), json!({"type": "poke"}))],
    )
    .await
    .remove(0)
    .result;
    let (sender, origin) = SEEN
        .lock()
        .unwrap()
        .take()
        .unwrap_or_else(|| panic!("handler never ran; reply={r}"));
    assert_eq!(sender.as_deref(), Some("spy"), "sender is the CALLEE");
    assert_eq!(origin, None, "an operator send has no origin");

    // AGENT send: origin names the CALLER; sender still names the callee.
    let _ = as_agent(AgentId::from("caller"), async {
        crate::test_support::send_settled(
            &kernel,
            vec![Item::new(spy.id.clone(), json!({"type": "poke"}))],
        )
        .await
        .remove(0)
        .result
    })
    .await;
    let (sender, origin) = SEEN
        .lock()
        .unwrap()
        .take()
        .expect("the granted edge must reach the handler");
    assert_eq!(sender.as_deref(), Some("spy"));
    assert_eq!(
        origin.as_deref(),
        Some("caller"),
        "origin must be the CALLER — the whole reason the third local exists"
    );
}

// ─── the READ side of the gate: watch + the state stream ────────────

#[tokio::test]
async fn an_ungranted_agent_cannot_watch_another() {
    // A watcher receives its target's raw inbound payloads VERBATIM — the model
    // prompt, the document body, whatever was sent. So an ungated `watch` is a
    // read side-channel around the lines: an agent that may not CALL an agent
    // could still read everything sent TO it.
    let kernel = Arc::new(Kernel::new());
    let root = make_agent("kernel_state");
    kernel.register(Arc::clone(&root));
    kernel.set_root(Arc::clone(&root));
    let secret = make_agent("secret");
    kernel.register(Arc::clone(&secret));
    let nosy = make_agent("nosy");
    kernel.register(Arc::clone(&nosy));

    let denial = crate::test_support::as_agent(AgentId::from("nosy"), async {
        kernel
            .watch(&AgentId::from("secret"), AgentId::from("nosy"))
            .await
    })
    .await;
    assert_eq!(
        denial.expect("an ungranted watch was allowed"),
        crate::test_support::unknown_to(&kernel, "nosy", "secret"),
        "the unknown answer"
    );
    // ...and nothing was registered, so no payload can ever reach it.
    assert!(!secret.watchers().iter().any(|w| w.id.as_str() == "nosy"));
}

#[tokio::test]
async fn an_operator_watch_stays_ungated() {
    // `sender = None` is the origin root of trust — the bootstrap wiring a
    // renderer, a test driver. Same rule as send.
    let kernel = Arc::new(Kernel::new());
    let src = make_agent("src");
    kernel.register(Arc::clone(&src));
    // The watcher REGISTERS FIRST — `watch` mirrors into an inbox, it does not
    // create one on the caller's behalf, and being a registered AGENT is not
    // being a registered READER.
    kernel.register(make_agent("cli"));
    let _rx = kernel.ensure_inbox(&AgentId::from("cli"));
    assert!(
        crate::send::as_operator(kernel.watch(&AgentId::from("src"), AgentId::from("cli")))
            .await
            .is_none()
    );
    assert!(src.watchers().iter().any(|w| w.id.as_str() == "cli"));
}

#[tokio::test]
async fn watch_on_a_node_needs_a_watch_line() {
    // The state stream is a `watch` on a node: no agent taps a node's stream
    // without a line on that node naming `watch`.
    let kernel = Arc::new(Kernel::new());
    let root = make_agent("kernel_state");
    kernel.register(Arc::clone(&root));
    kernel.set_root(Arc::clone(&root));
    kernel.register(granted("canvas_root", Some("kernel_state"), json!({})));
    let leaf = granted(
        "leaf",
        Some("kernel_state"),
        json!({"canvas_root": {"call": ["ping"]}}),
    );
    kernel.register(Arc::clone(&leaf));
    let (leaf_id, node) = (AgentId::from("leaf"), AgentId::from("canvas_root"));

    let denial = crate::test_support::as_agent(leaf_id.clone(), async {
        kernel.authorize_state_watch(&leaf_id, &node)
    })
    .await;
    // the leaf sees the node (its `ping` line), so the refusal names `watch`
    let denial = denial.expect("a line naming another verb covered the node's stream");
    assert_eq!(denial["reason"], "not_allowed", "{denial}");
    assert_eq!(denial["arg"], "watch", "{denial}");
    crate::test_support::grant(&kernel, "leaf", "canvas_root", json!({"call": ["watch"]}));
    let granted_tap = crate::test_support::as_agent(leaf_id.clone(), async {
        kernel.authorize_state_watch(&leaf_id, &node)
    })
    .await;
    assert!(granted_tap.is_none(), "{granted_tap:?}");

    // An agent holding nothing on the node gets the unknown answer, as for a
    // missing node.
    kernel.register(granted("stranger", Some("kernel_state"), json!({})));
    let stranger = AgentId::from("stranger");
    let hidden = crate::test_support::as_agent(stranger.clone(), async {
        kernel.authorize_state_watch(&stranger, &node)
    })
    .await;
    assert_eq!(
        hidden,
        Some(crate::test_support::unknown_to(
            &kernel,
            "stranger",
            "canvas_root"
        ))
    );
    let missing = AgentId::from("nowhere");
    let gone = crate::test_support::as_agent(leaf_id.clone(), async {
        kernel.authorize_state_watch(&leaf_id, &missing)
    })
    .await;
    assert_eq!(
        gone,
        Some(crate::test_support::unknown_to(
            &kernel,
            leaf_id.as_str(),
            "nowhere"
        ))
    );

    // An OPERATOR tap (the in-process shell's scope) is ungated.
    let operator_tap = crate::send::as_operator(async {
        kernel.authorize_state_watch(&AgentId::from("cli"), &node)
    })
    .await;
    assert!(operator_tap.is_none(), "{operator_tap:?}");
    // NO ORIGIN SCOPE (a bare `tokio::spawn`) is never the operator.
    assert_eq!(
        kernel.authorize_state_watch(&AgentId::from("cli"), &node),
        Some(crate::refusal::unknown_agent("canvas_root"))
    );
}

/// M2: work with NO ORIGIN SCOPE (a bare `tokio::spawn`) is never the operator:
/// its `watch` gets the unknown answer and registers nothing, and its `emit` is
/// dropped. The same calls inside the shell's scope are the operator's.
#[tokio::test]
async fn no_origin_scope_neither_watches_nor_emits() {
    let kernel = Arc::new(Kernel::new());
    let src = make_agent("src");
    kernel.register(Arc::clone(&src));
    kernel.register(make_agent("cli"));
    let mut rx = kernel.ensure_inbox(&AgentId::from("cli"));
    let k = Arc::clone(&kernel);
    let (watched, _) = tokio::spawn(async move {
        let w = k.watch(&AgentId::from("src"), AgentId::from("cli")).await;
        k.emit(&AgentId::from("cli"), json!({"type": "bare"})).await;
        (w, ())
    })
    .await
    .unwrap();
    assert_eq!(watched, Some(crate::refusal::unknown_agent("src")));
    assert!(!src.watchers().iter().any(|w| w.id.as_str() == "cli"));
    assert!(
        rx.try_recv().is_none(),
        "an emit with no origin scope landed"
    );
    let k = Arc::clone(&kernel);
    tokio::spawn(crate::send::as_operator(async move {
        assert!(k
            .watch(&AgentId::from("src"), AgentId::from("cli"))
            .await
            .is_none());
        k.emit(&AgentId::from("cli"), json!({"type": "shell"}))
            .await;
    }))
    .await
    .unwrap();
    assert!(src.watchers().iter().any(|w| w.id.as_str() == "cli"));
    assert_eq!(
        rx.try_recv().expect("the shell's emit").payload["type"],
        "shell"
    );
}

#[test]
fn a_watcher_of_canvas_root_gets_no_event_for_credentials_or_exec() {
    // Q34: a watcher of a node gets the events of that node's subtree it covers,
    // and no other event, whatever it holds outside the subtree.
    let kernel = Kernel::new();
    crate::test_support::v9_tree(&kernel);
    let node = AgentId::from("canvas_root");
    let ev = |id: &str| json!({"agent_id": id, "kind": "updated", "changed": ["description"]});
    // the page leg, and canvas_root itself (which holds `credentials: {call: [get]}`)
    for watcher in ["canvas_ws", "canvas_root"] {
        let w = AgentId::from(watcher);
        for outside in ["credentials", "exec", "user", "kernel_state"] {
            assert_eq!(
                kernel
                    .state_watch_event(&w, &node, &ev(outside))
                    .map(std::borrow::Cow::into_owned),
                None,
                "{watcher}: {outside}"
            );
        }
        assert_eq!(
            kernel
                .state_watch_event(&w, &node, &ev("chat_a"))
                .map(std::borrow::Cow::into_owned),
            Some(ev("chat_a")),
            "{watcher}"
        );
        // an event naming no agent is no event of the subtree
        assert_eq!(
            kernel
                .state_watch_event(&w, &node, &json!({"kind": "drain"}))
                .map(std::borrow::Cow::into_owned),
            None
        );
    }
}

#[test]
fn the_snapshot_is_cut_to_what_the_watcher_covers() {
    // Q34: the snapshot holds the agents of the node's subtree the watcher covers:
    // t1_w1 covers itself and (by its `$parent` line) t1_lead, not its sibling,
    // not team_1's other agents, nothing outside team_1.
    let kernel = Kernel::new();
    crate::test_support::v9_tree(&kernel);
    let ids = |snap: Vec<Value>| -> Vec<String> {
        snap.iter()
            .map(|e| e["agent_id"].as_str().expect("agent_id").to_string())
            .collect()
    };
    assert_eq!(
        ids(kernel.state_watch_snapshot(&AgentId::from("t1_w1"), &AgentId::from("team_1"))),
        vec!["t1_lead", "t1_w1"]
    );
    // each entry keeps the snapshot's shape
    let full = kernel.state_snapshot();
    let cut = kernel.state_watch_snapshot(&AgentId::from("t1_w1"), &AgentId::from("team_1"));
    for e in &cut {
        assert!(full.contains(e), "{e}");
    }
    // the page leg over canvas_root: its subtree, nothing of `user`'s other agents
    let page = ids(
        kernel.state_watch_snapshot(&AgentId::from("canvas_ws"), &AgentId::from("canvas_root"))
    );
    assert!(page.contains(&"chat_a".to_string()), "{page:?}");
    assert!(page.contains(&"t1_w1".to_string()), "{page:?}");
    for outside in [
        "credentials",
        "exec",
        "user",
        "web",
        "canvas_ws",
        "kernel_state",
    ] {
        assert!(
            !page.contains(&outside.to_string()),
            "{outside} in {page:?}"
        );
    }
}

#[test]
fn an_unseen_sender_carries_no_id() {
    // Q34: a traffic `sender` the watcher cannot see shows as unknown: `null`.
    let kernel = Kernel::new();
    crate::test_support::v9_tree(&kernel);
    let (w, node) = (AgentId::from("t1_w1"), AgentId::from("team_1"));
    let traffic = |sender: Value| {
        json!({"agent_id": "t1_lead", "kind": "send", "backlog": 0, "sender": sender,
               "summary": "s", "payload": {"type": "send"}})
    };
    // a sibling and an agent outside the subtree: no id
    for unseen in ["t1_w2", "t1_tasks", "credentials", "missing_id"] {
        assert_eq!(
            kernel
                .state_watch_event(&w, &node, &traffic(json!(unseen)))
                .map(std::borrow::Cow::into_owned),
            Some(traffic(Value::Null)),
            "{unseen}"
        );
    }
    // a sender the watcher covers keeps its id; an operator send stays null
    assert_eq!(
        kernel
            .state_watch_event(&w, &node, &traffic(json!("t1_w1")))
            .map(std::borrow::Cow::into_owned),
        Some(traffic(json!("t1_w1")))
    );
    assert_eq!(
        kernel
            .state_watch_event(&w, &node, &traffic(Value::Null))
            .map(std::borrow::Cow::into_owned),
        Some(traffic(Value::Null))
    );
    // an event on an agent the watcher does not cover is dropped whole
    let other = json!({"agent_id": "t1_tasks", "kind": "send", "sender": "t1_w1"});
    assert_eq!(kernel.state_watch_event(&w, &node, &other), None);
}

// ─── Every denial is the unknown answer ────────────────

/// An agent holding `can`, registered under `parent`.
fn granted(id: &str, parent: Option<&str>, can: Value) -> Arc<Agent> {
    let mut meta = Map::new();
    meta.insert("can".into(), can);
    Agent::new(
        AgentId::from(id),
        None,
        parent.map(AgentId::from),
        meta,
        Path::new("/tmp/nowhere").join(id),
        true,
    )
}

#[tokio::test]
async fn a_denial_with_nothing_held_is_the_unknown_agent_answer() {
    let kernel = Arc::new(Kernel::new());
    let root = make_agent("kernel_state");
    kernel.register(Arc::clone(&root));
    kernel.set_root(Arc::clone(&root));
    let store = make_agent("kernel_store");
    kernel.register(Arc::clone(&store));
    let totals = make_agent("totals");
    kernel.register(Arc::clone(&totals));

    // the sender holds no line on the target
    let d = kernel
        .gate(&AgentId::from("totals"), "write_stream", &store)
        .expect("deny-all gate let an ungranted call through");
    // byte-identical to the same sender's send naming a missing id, with no `side`
    let missing = crate::send::as_operator(crate::test_support::as_agent(
        AgentId::from("totals"),
        crate::test_support::settled(&kernel, vec![Item::new("ghost", json!({"type": "ping"}))]),
    ))
    .await
    .remove(0)
    .result;
    assert_eq!(
        d,
        crate::test_support::unknown_to(&kernel, "totals", "kernel_store")
    );
    assert_eq!(
        missing,
        crate::test_support::unknown_to(&kernel, "totals", "ghost")
    );
    assert!(d.get("side").is_none());
    // a line naming another verb on the same target: the same answer
    let rest = granted(
        "rest",
        Some("kernel_state"),
        json!({"kernel_store": {"call": ["read"]}}),
    );
    kernel.register(Arc::clone(&rest));
    let d = kernel
        .gate(&AgentId::from("rest"), "write_stream", &store)
        .expect("an unheld verb was admitted");
    assert_eq!(
        d,
        crate::test_support::unknown_to(&kernel, "rest", "kernel_store")
    );
}

// The verbs these tests send to the stand-in bundles below, as the stand-ins declare
// them: each with the arguments the tests give it.
crate::stand_in_verbs!(sent_verbs { AfterUnwatchV "after_unwatch" {  }, EchoV "echo" {  }, EchoErrorV "echo_error" { error: Option<serde_json::Value> }, EmptyV "empty" {  }, FailV "fail" {  }, FrobV "frob" {  }, GetV "get" {  }, GoV "go" {  }, HelloV "hello" { k: Option<i64> }, HiV "hi" {  }, HopV "hop" { next: Option<serde_json::Value> }, IngestV "ingest" {  }, LoadTreeV "load_tree" {  }, NopeV "nope" {  }, PasteImageV "paste_image" { job_id: Option<i64>, data: Option<serde_json::Value>, mime: Option<String> }, PingV "ping" {  }, PokeV "poke" { n: Option<i64> }, PutV "put" { fields: Option<serde_json::Value> }, RaiseV "raise" {  }, SayV "say" { text: Option<String> }, SelfV "self" { n: Option<i64> }, SetV "set" { r#ref: Option<String>, fields: Option<serde_json::Value> }, TakeV "take" { meta: Option<serde_json::Value>, a: Option<serde_json::Value>, #[serde(rename = "a.b")] a_b: Option<serde_json::Value>, items: Option<Vec<serde_json::Value>> }, WorkV "work" { n: Option<i64> }, WriteStreamV "write_stream" { path: Option<String>, bytes: Option<serde_json::Value> } });

// ── the call row and its settle ────────────────────────────────────────

/// A bundle that answers whatever the payload asks for: `{"type":"work"}` is a
/// plain reply, `{"type":"nope"}` a domain refusal with a `reason`.
struct C36Bundle;

crate::stand_in_verbs!(c36bundle_verbs { EchoErrorV "echo_error" { error: Option<serde_json::Value> }, NopeV "nope" {  }, WorkV "work" { n: Option<i64> } });
#[async_trait::async_trait]
impl crate::bundle::Handler for C36Bundle {
    type Call = c36bundle_verbs::Call;
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn name(&self) -> &str {
        "c36"
    }
    fn verbs(&self) -> &'static [crate::Verb] {
        c36bundle_verbs::VERBS
    }
    fn record(&self) -> &'static crate::RecordDecl {
        crate::fixture_record!()
    }
    async fn handle(
        &self,
        _agent_id: &AgentId,
        call: Self::Call,
        _kernel: &Arc<Kernel>,
    ) -> Result<crate::bundle::Reply, crate::bundle::BundleError> {
        let payload = &call.payload();
        match payload.get("type").and_then(Value::as_str).unwrap_or("") {
            "nope" => Ok(Some(
                json!({"error": "х".repeat(300), "reason": "not_found", "extra": 1}),
            )),
            // Echoes back WHATEVER `error` value the caller sent, so one
            // handler can probe every falsy shape truthiness admits.
            "echo_error" => Ok(Some(
                json!({"error": payload.get("error").cloned().unwrap_or(Value::Null)}),
            )),
            _ => Ok(Some(json!({"ok": true}))),
        }
    }
}

fn c36_kernel() -> (Arc<Kernel>, Arc<Agent>) {
    let mut kernel = Kernel::new();
    let mut reg = crate::bundle::BundleRegistry::new();
    reg.register("c36.tools", C36Bundle);
    kernel.bundles = reg;
    let kernel = Arc::new(kernel);
    let root = make_agent("kernel_state");
    kernel.register(Arc::clone(&root));
    kernel.set_root(Arc::clone(&root));
    let worker = Agent::new(
        AgentId::from("w"),
        Some("c36.tools".to_string()),
        None,
        Map::new(),
        Path::new("/tmp/nowhere").join("w"),
        true,
    );
    kernel.register(Arc::clone(&worker));
    (kernel, worker)
}

#[tokio::test]
async fn a_dispatch_writes_a_call_row_with_outcome() {
    let (kernel, worker) = c36_kernel();
    let out = crate::test_support::send_settled(
        &kernel,
        vec![Item::new(worker.id.clone(), json!({"type": "work"})).with_id("named-one")],
    )
    .await
    .remove(0);
    let rows = crate::test_support::rows_about(&kernel, &worker.id);
    assert_eq!(rows.len(), 1, "one call row on the TARGET: {rows:?}");
    let call = &rows[0];
    // THE KEY ORDER: the row as it was written, then the two keys the store
    // adds (`{**row, "id": rid, "agent": agent_id}` — `id` keeps its place).
    // The whole call goes down — the payload verbatim, the retry budget, the
    // attempt count, the deadline — and is what the kernel flushes into its
    // memory store.
    assert_eq!(
        call.keys().map(String::as_str).collect::<Vec<_>>(),
        vec![
            "id", "kind", "verb", "parent", "caller", "payload", "named", "reply_to", "retries",
            "attempts", "timeout", "name", "agent", "ts", "outcome"
        ],
        "…and `outcome` is stamped onto the end at settle"
    );
    assert_eq!(call["payload"], json!({"type": "work"}));
    assert_eq!(call["named"], json!(true));
    assert_eq!(call["retries"], json!(0));
    assert_eq!(call["attempts"], json!(1));
    // NO DEADLINE ⇒ `null` in RAM — the row carries the key the same way.
    assert_eq!(call["timeout"], Value::Null);
    assert!(crate::yaml_io::row_to_doc(call).contains("\ntimeout: null\n"));
    assert_eq!(call["kind"], json!("call"));
    assert_eq!(call["verb"], json!("work"));
    assert_eq!(
        call["parent"],
        Value::Null,
        "no dispatch was nested around it"
    );
    assert_eq!(
        call["caller"],
        Value::Null,
        "an operator send has no origin"
    );
    assert_eq!(call["name"], json!("named-one"));
    assert_eq!(call["id"].as_i64(), out.pid.map(crate::TaskId::get));
    // The stamp is NESTED under `outcome`, and completed carries status alone.
    assert_eq!(call["outcome"], json!({"status": "completed"}));
}

#[tokio::test]
async fn an_unnamed_kernel_reflect_writes_no_row() {
    // The UNNAMED `kernel` reflect fast path — a
    // pure identity read with no ledger entry, no call row, no task-table
    // row, and the outcome's pid is None.
    let (kernel, _worker) = c36_kernel();
    let out = crate::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel"),
            json!({"type": "reflect"}),
        )],
    )
    .await
    .remove(0);
    assert!(
        out.pid.is_none(),
        "the fast path never touches the task table: {out:?}"
    );
    assert_eq!(out.status, Status::Completed);
    assert_eq!(out.result["id"], json!("kernel_state"));
    let root_rows = crate::test_support::rows_about(&kernel, &AgentId::from("kernel_state"));
    assert!(
        root_rows.is_empty(),
        "no call row on the root: {root_rows:?}"
    );
}

#[tokio::test]
async fn a_named_kernel_reflect_still_opens_the_ledger() {
    // Contrast: an `id` in the payload (named or joining) still opens the
    // ledger — ONLY the unnamed path skips it.
    let (kernel, _worker) = c36_kernel();
    let out = crate::test_support::send_settled(
        &kernel,
        vec![
            Item::new(AgentId::from("kernel"), json!({"type": "reflect"})).with_id("named-reflect"),
        ],
    )
    .await
    .remove(0);
    assert!(
        out.pid.is_some(),
        "a named reflect still mints an id: {out:?}"
    );
    let root_rows = crate::test_support::rows_about(&kernel, &AgentId::from("kernel_state"));
    let calls: Vec<_> = root_rows
        .iter()
        .filter(|r| r.get("kind").and_then(Value::as_str) == Some("call"))
        .collect();
    assert_eq!(
        calls.len(),
        1,
        "a named reflect still writes a call row: {root_rows:?}"
    );
}

#[tokio::test]
async fn an_errored_call_row_stamps_the_error_and_reason() {
    let (kernel, worker) = c36_kernel();
    crate::test_support::send_settled(
        &kernel,
        vec![Item::new(worker.id.clone(), json!({"type": "nope"}))],
    )
    .await;
    let call = crate::test_support::rows_about(&kernel, &worker.id).remove(0);
    let stamp = &call["outcome"];
    assert_eq!(stamp["status"], json!("errored"));
    assert_eq!(stamp["reason"], json!("not_found"));
    // 200 CODE POINTS of `str(error)`, not 200 bytes: the text is cyrillic.
    assert_eq!(stamp["error"].as_str().unwrap().chars().count(), 200);
    assert_eq!(
        stamp.as_object().unwrap().len(),
        3,
        "nothing else is copied"
    );
}

#[tokio::test]
async fn only_a_null_or_empty_error_settles_completed() {
    // An `error` that is null or empty text is no refusal; any other value is one.
    let (kernel, worker) = c36_kernel();
    for none in [json!(""), Value::Null] {
        let out = crate::test_support::send_settled(
            &kernel,
            vec![Item::new(
                worker.id.clone(),
                json!({"type": "echo_error", "error": none}),
            )],
        )
        .await
        .remove(0);
        assert_eq!(
            out.status,
            Status::Completed,
            "no error must settle completed: {none:?}"
        );
    }
    for some in [
        json!(0),
        json!(false),
        json!([]),
        json!({}),
        json!(1),
        json!([1]),
        json!({"k": 1}),
    ] {
        let out = crate::test_support::send_settled(
            &kernel,
            vec![Item::new(
                worker.id.clone(),
                json!({"type": "echo_error", "error": some}),
            )],
        )
        .await
        .remove(0);
        assert_eq!(
            out.status,
            Status::Errored,
            "an error must settle errored: {some:?}"
        );
    }
}

/// THE SETTLE ROW keeps what `stored_outcome` keeps — an UNNAMED call's
/// `{status, bytes}` (its body went to its caller) —
/// and the final attempts. The live call row keeps the STAMP.
#[tokio::test]
async fn the_settle_row_keeps_what_stored_outcome_keeps() {
    let (kernel, worker) = c36_kernel();
    crate::test_support::send_settled(
        &kernel,
        vec![Item::new(worker.id.clone(), json!({"type": "work"}))],
    )
    .await;
    let settles: Vec<_> = crate::test_support::rows_about(&kernel, &AgentId::from("kernel_state"))
        .into_iter()
        .filter(|r| r.get("kind") == Some(&json!("settle")))
        .collect();
    assert_eq!(settles.len(), 1);
    let s = &settles[0];
    assert_eq!(s["settled"], json!("w"), "the agent the call was on");
    assert_eq!(s["outcome"], json!({"status": "completed", "bytes": 12}));
    assert_eq!(s["attempts"], json!(1));
    assert_eq!(
        s.keys().map(String::as_str).collect::<Vec<_>>(),
        vec!["kind", "parent", "settled", "outcome", "attempts", "id", "agent", "ts"],
        "the key order"
    );
    let o = s["outcome"].as_object().unwrap();
    assert!(
        !o.contains_key("pid"),
        "the pid is the parent id, not a second copy: {o:?}"
    );
    // The LIVE call row keeps the digest STAMP, which `messages` and the
    // `ledger` verb read off it.
    let call = kernel
        .rows
        .get_one(s["parent"].as_i64().unwrap())
        .expect("the call row");
    assert_eq!(call["outcome"], json!({"status": "completed"}));
}

#[tokio::test]
async fn a_refusal_that_opened_no_call_row_appends_no_settle() {
    // `pid is None` ⟺ nothing reached the task table; `_stamp_call`
    // returns on the same test, so no ending is written for a beginning that
    // was never written down.
    let (kernel, _worker) = c36_kernel();
    crate::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from("ghost"), json!({"type": "work"}))],
    )
    .await;
    assert!(
        crate::test_support::rows_about(&kernel, &AgentId::from("kernel_state"))
            .iter()
            .all(|r| r.get("kind") != Some(&json!("settle")))
    );
}

#[tokio::test]
async fn a_nested_send_names_its_caller_as_parent() {
    let (kernel, worker) = c36_kernel();
    let inner = kernel.clone();
    let wid = worker.id.clone();
    let outer = crate::test_support::send_settled(
        &kernel,
        vec![Item::new(wid.clone(), json!({"type": "work"}))],
    )
    .await
    .remove(0);
    // A send issued INSIDE that dispatch's task would carry its pid; here we
    // assert the top-level case reads null and the id space is one counter.
    assert!(outer.pid.is_some());
    let rows = crate::test_support::rows_about(&inner, &wid);
    assert_eq!(rows[0]["parent"], Value::Null);
}

// ─── The fanout contract ─────────

#[tokio::test]
async fn a_registered_agent_without_a_reader_cannot_be_a_watcher() {
    // C28/C29: being in the registry is not being a READER. `watch` refuses,
    // with its text, hint, `watcher` and `src` — it does not invent a
    // consumer on the caller's behalf.
    let kernel = Arc::new(Kernel::new());
    kernel.register(make_agent("src"));
    kernel.register(make_agent("ghost"));
    let denial =
        crate::send::as_operator(kernel.watch(&AgentId::from("src"), AgentId::from("ghost")))
            .await
            .expect("a bare registered agent is not a reader");
    assert_eq!(
        denial["error"],
        json!(
            "watch: 'ghost' has no registered inbox, so nothing would read \
             what is mirrored there"
        )
    );
    assert_eq!(denial["reason"], json!("no_consumer"));
    assert_eq!(
        denial["hint"],
        json!("register the reader first — ctx.ensure_inbox('ghost') — then watch")
    );
    assert_eq!(denial["watcher"], json!("ghost"));
    assert_eq!(denial["src"], json!("src"));
    assert!(
        !kernel
            .agents
            .get(&AgentId::from("src"))
            .expect("src")
            .watchers()
            .iter()
            .any(|w| w.id.as_str() == "ghost"),
        "a refused watch registered the mirror anyway"
    );
}

/// A bundle that reports what its own inbox already held when it ran.
struct PeekInbox;
#[async_trait::async_trait]
impl crate::bundle::Handler for PeekInbox {
    type Call = sent_verbs::Call;
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn name(&self) -> &str {
        "peek"
    }
    fn verbs(&self) -> &'static [crate::Verb] {
        sent_verbs::VERBS
    }
    fn record(&self) -> &'static crate::RecordDecl {
        crate::fixture_record!()
    }
    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<crate::bundle::Reply, crate::bundle::BundleError> {
        let _payload = &call.payload();
        let mut rx = kernel.ensure_inbox(agent_id);
        let mut seen = Vec::new();
        while let Some(item) = rx.try_recv() {
            seen.push(item.payload);
        }
        Ok(Some(json!({ "inbox_at_entry": seen })))
    }
}

fn peek_kernel() -> (Arc<Kernel>, Arc<Agent>) {
    let mut kernel = Kernel::new();
    let mut reg = crate::bundle::BundleRegistry::new();
    reg.register("peek.tools", PeekInbox);
    kernel.bundles = reg;
    let kernel = Arc::new(kernel);
    let agent = Agent::new(
        AgentId::from("peeker"),
        Some("peek.tools".to_string()),
        None,
        Map::new(),
        Path::new("/tmp/nowhere").join("peeker"),
        true,
    );
    kernel.register(Arc::clone(&agent));
    (kernel, agent)
}

#[tokio::test]
async fn send_fans_out_before_the_handler_runs() {
    // The mirror happens at DISPATCH START, not after the reply — so a
    // handler already sees the request that woke it, and a watcher's echo
    // precedes every event the handler goes on to emit.
    let (kernel, agent) = peek_kernel();
    let _rx = kernel.ensure_inbox(&agent.id);
    let out = crate::test_support::send_settled(
        &kernel,
        vec![Item::new(agent.id.clone(), json!({"type": "work", "n": 7}))],
    )
    .await
    .remove(0);
    assert_eq!(
        out.result["inbox_at_entry"],
        json!([{"type": "work", "n": 7}]),
        "the payload had not reached the inbox by the time the handler ran"
    );
}

#[tokio::test]
async fn send_payload_reaches_the_targets_own_registered_inbox() {
    // The target's OWN inbox, not only its watchers'. A reader that
    // registered one is told what was sent TO it.
    let (kernel, agent) = peek_kernel();
    let mut rx = kernel.ensure_inbox(&agent.id);
    // Drain what the handler's own `ensure_inbox` read is racing for.
    let _ = crate::test_support::send_settled(
        &kernel,
        vec![Item::new(agent.id.clone(), json!({"type": "work"}))],
    )
    .await;
    // The handler drained it; send again with no handler read in between by
    // pointing at a bare agent (no bundle, `unhandled` reply — the fanout still
    // runs, because it runs BEFORE verb resolution).
    let bare = make_agent("bare");
    kernel.register(Arc::clone(&bare));
    let mut bare_rx = kernel.ensure_inbox(&bare.id);
    let _ = crate::test_support::send_settled(
        &kernel,
        vec![Item::new(bare.id.clone(), json!({"type": "nope"}))],
    )
    .await;
    assert_eq!(
        bare_rx
            .try_recv()
            .expect("the target's own inbox")
            .into_payload(),
        json!({"type": "nope"}),
        "a refused verb still mirrors — the fanout precedes resolution"
    );
    assert!(rx.try_recv().is_none(), "the handler drained its own queue");
}

#[tokio::test]
async fn emit_to_a_non_agent_id_is_a_noop() {
    // A synthetic id (a browser client `_ws_<hex>`) is not an agent. No
    // inbox put, no state event — the agent is resolved first and the call returns.
    let kernel = Arc::new(Kernel::new());
    let seen = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let sink = Arc::clone(&seen);
    let _t = kernel.add_state_subscriber(Arc::new(move |ev: &Value, _b| {
        sink.lock().expect("sink poisoned").push(ev.clone());
    }));
    // A REGISTERED READER that is not an agent — the exact shape the WS proxy
    // holds for a browser tab.
    let mut rx = kernel.ensure_inbox(&AgentId::from("_ws_deadbeef"));
    crate::send::as_operator(kernel.emit(&AgentId::from("_ws_deadbeef"), json!({"type": "hi"})))
        .await;
    assert!(rx.try_recv().is_none(), "an emit to a non-agent id landed");
    assert!(
        seen.lock().expect("sink poisoned").is_empty(),
        "an emit to a non-agent id published a state event"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fork_is_rowed_before_the_dispatch_settles_and_its_body_runs_under_it() {
    // WHAT THE KERNEL GUARANTEES about a fork, and only that:
    //
    // - `spawn_task` mints the fork's `task` row SYNCHRONOUSLY, inside the
    //   handler — so it precedes the dispatch's `settle` row, always;
    // - the forked BODY runs afterwards, on its own, and its rows follow the
    //   `task` row that names it.
    //
    // WHAT IT DOES NOT GUARANTEE, and this test therefore does not assert:
    // that the body's FIRST row lands before `settle`. A FIFO ready queue
    // runs the body before the settle resumes; here there is no such ordering: the
    // body is a `tokio::spawn` and the dispatch settles without waiting on it.
    // On an idle runtime the body usually runs first — tokio parks a fresh spawn
    // in the spawning worker's LIFO slot and runs it at that worker's next
    // yield — but under load it may not have run at all when `send` returns.
    // Making that order a GUARANTEE is a kernel change, not something a
    // test can assume.
    //
    // A deeper chain (a spawned body that itself spawns) diverges from the expected
    // id order too; a single `yield_now()` at the await point in `settle`
    // fixes one class (`deliver_reply` rows) and worsens another (`call send`
    // rows), and one worker thread is worse still.
    use crate::bundle::{BundleError, BundleRegistry, Handler, Reply};
    use tokio::sync::Notify;
    struct Forker {
        // the body says it ran — the test waits on THAT, never on time
        done: Arc<Notify>,
    }
    #[async_trait::async_trait]
    impl Handler for Forker {
        type Call = sent_verbs::Call;
        fn man(&self) -> &'static str {
            "A test stand-in."
        }
        fn name(&self) -> &str {
            "forker"
        }
        fn verbs(&self) -> &'static [crate::Verb] {
            sent_verbs::VERBS
        }
        fn record(&self) -> &'static crate::RecordDecl {
            crate::fixture_record!()
        }
        async fn handle(
            &self,
            a: &AgentId,
            _call: Self::Call,
            k: &Arc<Kernel>,
        ) -> Result<Reply, BundleError> {
            let k2 = Arc::clone(k);
            let a2 = a.clone();
            let done = Arc::clone(&self.done);
            let id = k.spawn_task(a, "body", async move {
                let mut row = Map::new();
                row.insert("kind".to_string(), Value::from("note"));
                let _ = k2.rows_put(&a2, row);
                // a stored permit: the wake is not lost if nobody waits yet
                done.notify_one();
            });
            Ok(Some(json!({ "task": id.0 })))
        }
    }
    let mine = AgentId::from("f");
    for _ in 0..50 {
        let done = Arc::new(Notify::new());
        let mut kernel = Kernel::new();
        let mut reg = BundleRegistry::new();
        reg.register(
            "forker.tools",
            Forker {
                done: Arc::clone(&done),
            },
        );
        kernel.bundles = reg;
        let kernel = Arc::new(kernel);
        let root = make_agent("kernel_state");
        kernel.register(Arc::clone(&root));
        kernel.set_root(Arc::clone(&root));
        kernel.register(Agent::new(
            mine.clone(),
            Some("forker.tools".to_string()),
            None,
            Map::new(),
            Path::new("/tmp/nowhere").join("f"),
            true,
        ));
        crate::test_support::send_settled(
            &kernel,
            vec![Item::new(mine.clone(), json!({"type": "go"}))],
        )
        .await;
        tokio::time::timeout(std::time::Duration::from_secs(10), done.notified())
            .await
            .expect("the forked body ran");
        let find = |owner: &AgentId, kind: &str| -> Option<i64> {
            crate::test_support::rows_about(&kernel, owner)
                .into_iter()
                .find(|r| r.get("kind").and_then(Value::as_str) == Some(kind))
                .and_then(|r| r.get("id").and_then(Value::as_i64))
        };
        let task = find(&mine, "task").expect("the fork minted its task row");
        let settle = find(&root.id, "settle").expect("the dispatch wrote a settle row");
        let note = find(&mine, "note").expect("the forked body minted its row");
        assert!(
            task < settle,
            "the fork's task row {task} must precede the settle row {settle}"
        );
        assert!(
            task < note,
            "the body's row {note} must follow the task row {task} that names it"
        );
    }
}

#[tokio::test]
async fn a_watched_write_stream_reaches_the_watcher_with_its_body() {
    // The binary channel's payload rides the inbox WHOLE. The watcher gets
    // the head with `bytes` nulled AND the raw body — which is what the WS drain
    // re-encodes into the binary frame.
    use crate::bundle::{BundleError, BundleRegistry, Handler, Reply};
    struct Sink;
    #[async_trait::async_trait]
    impl Handler for Sink {
        type Call = sent_verbs::Call;
        fn man(&self) -> &'static str {
            "A test stand-in."
        }
        fn name(&self) -> &str {
            "sink"
        }
        fn verbs(&self) -> &'static [crate::Verb] {
            sent_verbs::VERBS
        }
        fn record(&self) -> &'static crate::RecordDecl {
            crate::fixture_record!()
        }
        async fn handle(
            &self,
            _a: &AgentId,
            _call: Self::Call,
            _k: &Arc<Kernel>,
        ) -> Result<Reply, BundleError> {
            Ok(Some(json!({"ok": true})))
        }
        async fn handle_binary(
            &self,
            _a: &AgentId,
            _call: Self::Call,
            body: Option<crate::outcome::Blob>,
            _k: &Arc<Kernel>,
        ) -> Result<(Reply, Option<crate::outcome::Blob>), BundleError> {
            let blob: Vec<u8> = body.map(|b| b.bytes.to_vec()).unwrap_or_default();
            Ok((Some(json!({"written": blob.len()})), None))
        }
    }
    let mut kernel = Kernel::new();
    let mut reg = BundleRegistry::new();
    reg.register("sink.tools", Sink);
    kernel.bundles = reg;
    let kernel = Arc::new(kernel);
    let store = Agent::new(
        AgentId::from("store"),
        Some("sink.tools".to_string()),
        None,
        Map::new(),
        Path::new("/tmp/nowhere").join("store"),
        true,
    );
    kernel.register(Arc::clone(&store));
    kernel.register(make_agent("tap"));
    let mut rx = kernel.ensure_inbox(&AgentId::from("tap"));
    assert!(
        crate::send::as_operator(kernel.watch(&store.id, AgentId::from("tap")))
            .await
            .is_none()
    );

    let (reply, _body) = send_bin(
        &kernel,
        &store.id,
        json!({"type": "write_stream", "path": "a.bin"}),
        vec![1, 2, 3, 4, 5],
    )
    .await;
    assert_eq!(reply["written"], 5);

    let got = rx.try_recv().expect("the watcher was mirrored");
    assert_eq!(got.payload["type"], "write_stream");
    assert_eq!(got.payload["path"], "a.bin");
    assert_eq!(
        got.payload["bytes"],
        Value::Null,
        "the head carries null where the body was lifted out"
    );
    assert_eq!(got.body, Some(Blob::key("bytes", vec![1, 2, 3, 4, 5])));
}

/// A BODY RIDES AT ITS PATH of the payload — where the payload map holds the
/// bytes (`data` for `paste_image`, `bytes` for `write_stream`). The handler gets
/// it at that path and a header with NOTHING there; a watcher gets it at that
/// path with `null` in its position; the call row records `{len}` there.
/// A path that names no slot of the payload is refused before anything runs.
#[tokio::test]
async fn a_binary_body_rides_at_its_payload_path() {
    use crate::bundle::{BundleError, BundleRegistry, Handler, Reply};
    struct Echo;
    #[async_trait::async_trait]
    impl Handler for Echo {
        type Call = sent_verbs::Call;
        fn man(&self) -> &'static str {
            "A test stand-in."
        }
        fn name(&self) -> &str {
            "echo"
        }
        fn verbs(&self) -> &'static [crate::Verb] {
            sent_verbs::VERBS
        }
        fn record(&self) -> &'static crate::RecordDecl {
            crate::fixture_record!()
        }
        async fn handle(
            &self,
            _a: &AgentId,
            _call: Self::Call,
            _k: &Arc<Kernel>,
        ) -> Result<Reply, BundleError> {
            Ok(Some(json!({"channel": "text"})))
        }
        async fn handle_binary(
            &self,
            _a: &AgentId,
            call: Self::Call,
            body: Option<crate::outcome::Blob>,
            _k: &Arc<Kernel>,
        ) -> Result<(Reply, Option<crate::outcome::Blob>), BundleError> {
            let header = call.payload();
            let data = crate::outcome::body_at(body.as_ref(), "data").map(<[u8]>::len);
            let bytes = crate::outcome::body_at(body.as_ref(), "bytes").map(<[u8]>::len);
            Ok((
                Some(json!({"header": header, "data": data, "bytes": bytes})),
                None,
            ))
        }
    }
    let mut kernel = Kernel::new();
    let mut reg = BundleRegistry::new();
    reg.register("echo.tools", Echo);
    kernel.bundles = reg;
    let kernel = Arc::new(kernel);
    let echo = Agent::new(
        AgentId::from("echo"),
        Some("echo.tools".to_string()),
        None,
        Map::new(),
        Path::new("/tmp/nowhere").join("echo"),
        true,
    );
    kernel.register(Arc::clone(&echo));
    kernel.register(make_agent("tap"));
    let mut rx = kernel.ensure_inbox(&AgentId::from("tap"));
    assert!(
        crate::send::as_operator(kernel.watch(&echo.id, AgentId::from("tap")))
            .await
            .is_none()
    );

    // the caller names the slot (`data: null`) to keep the key order
    let out = crate::test_support::send_settled(
        &kernel,
        vec![Item::new(
            echo.id.clone(),
            json!({"type": "paste_image", "job_id": 1, "data": null, "mime": "image/png"}),
        )
        .with_binary_key("data", vec![9, 8, 7])],
    )
    .await
    .remove(0);
    assert_eq!(
        out.result,
        json!({"header": {"type": "paste_image", "job_id": 1, "mime": "image/png"},
               "data": 3, "bytes": null}),
        "the handler reads its body at `data`, and nothing is there in its header"
    );
    let got = rx.try_recv().expect("the watcher was mirrored");
    assert_eq!(
        serde_json::to_string(&got.payload).unwrap(),
        r#"{"type":"paste_image","job_id":1,"data":null,"mime":"image/png"}"#
    );
    assert_eq!(got.body, Some(Blob::key("data", vec![9, 8, 7])));
    let row = kernel
        .rows
        .all()
        .into_iter()
        .find(|r| r.get("verb") == Some(&json!("paste_image")))
        .expect("the call row");
    assert_eq!(
        serde_json::to_string(&row["payload"]).unwrap(),
        r#"{"type":"paste_image","job_id":1,"data":{"len":3},"mime":"image/png"}"#
    );

    // a NESTED path: the slot inside the payload, the leaf gone from the header
    let out = crate::test_support::send_settled(
        &kernel,
        vec![
            Item::new(echo.id.clone(), json!({"type": "take", "meta": {"k": 1}}))
                .with_binary(vec![Step::from("meta"), Step::from("blob")], vec![1]),
        ],
    )
    .await
    .remove(0);
    assert_eq!(
        out.result["header"],
        json!({"type": "take", "meta": {"k": 1}})
    );
    assert_eq!(out.result["data"], Value::Null);
    let got = rx.try_recv().expect("mirrored");
    assert_eq!(got.payload["meta"], json!({"k": 1, "blob": null}));
    assert_eq!(
        got.body,
        Some(Blob::new(
            vec![Step::from("meta"), Step::from("blob")],
            vec![1]
        ))
    );

    // a path that names no slot of the payload is refused, nothing runs
    let out = crate::test_support::send_settled(
        &kernel,
        vec![Item::new(echo.id.clone(), json!({"type": "take"}))
            .with_binary(vec![Step::from("nope"), Step::from("deep")], vec![1])],
    )
    .await
    .remove(0);
    assert_eq!(out.pid, None);
    assert_eq!(out.result["reason"], json!("bad_arg"), "{}", out.result);
    assert_eq!(out.result["arg"], json!("binary"));
    assert!(rx.try_recv().is_none(), "a refused item mirrors nothing");
}

/// A body bound to ONE LITERAL KEY (`Item::with_binary_key` — the REST octet
/// leg's `X-Fantastic-Bytes-Field`): `a.b` is
/// the key `"a.b"`, never `payload["a"]["b"]`. The handler gets it at that key
/// with a nested `a.b` left as sent; the watcher and the call row hold the key
/// where a plain map does; an envelope with no `a` is no refusal.
#[tokio::test]
async fn a_literal_key_body_is_one_top_level_key() {
    use crate::bundle::{BundleError, BundleRegistry, Handler, Reply};
    struct Echo;
    #[async_trait::async_trait]
    impl Handler for Echo {
        type Call = sent_verbs::Call;
        fn man(&self) -> &'static str {
            "A test stand-in."
        }
        fn name(&self) -> &str {
            "echo"
        }
        fn verbs(&self) -> &'static [crate::Verb] {
            sent_verbs::VERBS
        }
        fn record(&self) -> &'static crate::RecordDecl {
            crate::fixture_record!()
        }
        async fn handle(
            &self,
            _a: &AgentId,
            _call: Self::Call,
            _k: &Arc<Kernel>,
        ) -> Result<Reply, BundleError> {
            Ok(Some(json!({"channel": "text"})))
        }
        async fn handle_binary(
            &self,
            _a: &AgentId,
            call: Self::Call,
            body: Option<crate::outcome::Blob>,
            _k: &Arc<Kernel>,
        ) -> Result<(Reply, Option<crate::outcome::Blob>), BundleError> {
            let header = call.payload();
            let at = crate::outcome::body_at(body.as_ref(), "a.b").map(<[u8]>::len);
            Ok((Some(json!({"header": header, "a.b": at})), None))
        }
    }
    let mut kernel = Kernel::new();
    let mut reg = BundleRegistry::new();
    reg.register("echo.tools", Echo);
    kernel.bundles = reg;
    let kernel = Arc::new(kernel);
    let echo = Agent::new(
        AgentId::from("echo"),
        Some("echo.tools".to_string()),
        None,
        Map::new(),
        Path::new("/tmp/nowhere").join("echo"),
        true,
    );
    kernel.register(Arc::clone(&echo));
    kernel.register(make_agent("tap"));
    let mut rx = kernel.ensure_inbox(&AgentId::from("tap"));
    assert!(
        crate::send::as_operator(kernel.watch(&echo.id, AgentId::from("tap")))
            .await
            .is_none()
    );

    let out = crate::test_support::send_settled(
        &kernel,
        vec![
            Item::new(echo.id.clone(), json!({"type": "take", "a": {"b": "kept"}}))
                .with_binary_key("a.b", vec![1, 2]),
        ],
    )
    .await
    .remove(0);
    assert_eq!(
        out.result,
        json!({"header": {"type": "take", "a": {"b": "kept"}}, "a.b": 2})
    );
    let got = rx.try_recv().expect("mirrored");
    assert_eq!(
        serde_json::to_string(&got.payload).unwrap(),
        r#"{"type":"take","a":{"b":"kept"},"a.b":null}"#
    );
    // the watcher's body names the ONE key, never the nested `a` → `b`
    assert_eq!(got.body, Some(Blob::key("a.b", vec![1, 2])));
    assert_eq!(
        got.body
            .as_ref()
            .map(|b| fantastic_bundle::path::steps_value(&b.path)),
        Some(json!(["a.b"]))
    );
    let row = kernel
        .rows
        .all()
        .into_iter()
        .find(|r| r.get("verb") == Some(&json!("take")))
        .expect("the call row");
    assert_eq!(
        serde_json::to_string(&row["payload"]).unwrap(),
        r#"{"type":"take","a":{"b":"kept"},"a.b":{"len":2}}"#
    );

    // no `a` in the payload: the key is literal, so nothing is missing
    let out = crate::test_support::send_settled(
        &kernel,
        vec![Item::new(echo.id.clone(), json!({"type": "take"})).with_binary_key("a.b", vec![1])],
    )
    .await
    .remove(0);
    assert_eq!(out.status, Status::Completed, "{}", out.result);
    assert_eq!(out.result, json!({"header": {"type": "take"}, "a.b": 1}));
}

#[tokio::test]
async fn binary_dispatch_runs_the_same_pre_bundle_path_as_text() {
    // `handle` is ONE path: the root answers `reflect` with the
    // substrate identity whether the payload carried bytes or not. The binary
    // channel takes the same path, so an octet `reflect` on the ROOT describes
    // the kernel, never the loader.
    use crate::bundle::{BundleError, BundleRegistry, Handler, Reply};
    struct Loader;
    #[async_trait::async_trait]
    impl Handler for Loader {
        type Call = sent_verbs::Call;
        fn man(&self) -> &'static str {
            "A test stand-in."
        }
        fn name(&self) -> &str {
            "loader"
        }
        fn verbs(&self) -> &'static [crate::Verb] {
            sent_verbs::VERBS
        }
        fn record(&self) -> &'static crate::RecordDecl {
            crate::fixture_record!()
        }
        async fn handle(
            &self,
            _a: &AgentId,
            _call: Self::Call,
            _k: &Arc<Kernel>,
        ) -> Result<Reply, BundleError> {
            Ok(Some(
                json!({"sentence": "Disk persistence/hydration root."}),
            ))
        }
    }
    let mut kernel = Kernel::new();
    let mut reg = BundleRegistry::new();
    reg.register("loader.tools", Loader);
    kernel.bundles = reg;
    let kernel = Arc::new(kernel);
    let root = Agent::new(
        AgentId::from("kernel_state"),
        Some("loader.tools".to_string()),
        None,
        Map::new(),
        Path::new("/tmp/nowhere").join("kernel_state"),
        true,
    );
    kernel.register(Arc::clone(&root));

    let (reply, _) = send_bin(&kernel, &root.id, json!({"type": "reflect"}), vec![b'x']).await;
    assert_eq!(
        reply["sentence"],
        "Fantastic kernel. Everything is reachable by sending messages to agents.",
        "the root's own identity, not the bundle's: {reply}"
    );
    // A bundle verb still routes to the bundle on this channel.
    let (reply, _) = send_bin(&kernel, &root.id, json!({"type": "load_tree"}), vec![]).await;
    assert_eq!(reply["sentence"], "Disk persistence/hydration root.");
}

#[tokio::test]
async fn state_summary_has_spaced_separators_and_raw_non_ascii() {
    // JSON text with `, `/`: ` separators, raw
    // non-ASCII, bytes as `<bytes:N>`, never truncated.
    let kernel = Arc::new(Kernel::new());
    kernel.register(make_agent("tgt"));
    let seen = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let sink = Arc::clone(&seen);
    let _t = kernel.add_state_subscriber(Arc::new(move |ev: &Value, _b| {
        sink.lock().expect("sink poisoned").push(ev.clone());
    }));
    crate::send::as_operator(kernel.emit(
        &AgentId::from("tgt"),
        json!({"type": "say", "text": "héllo"}),
    ))
    .await;
    let events = seen.lock().expect("sink poisoned").clone();
    let emit = events
        .iter()
        .find(|e| e["kind"] == json!("emit"))
        .expect("an emit event");
    assert_eq!(
        emit["summary"],
        json!(r#"{"type": "say", "text": "héllo"}"#),
        "compact separators and raw non-ASCII"
    );
}

#[tokio::test]
async fn a_bytes_payload_summarizes_as_bytes_n() {
    // C77/C86: the summary shrinks a body to `<bytes:N>` at the path it rode.
    let s = summarize_payload(
        &json!({"type": "write_stream", "bytes": null}),
        Some(&Blob::key("bytes", vec![0u8; 12])),
    );
    assert_eq!(s, r#"{"type": "write_stream", "bytes": "<bytes:12>"}"#);
}

/// The marker sits at the body's LITERAL key, as the summary writes it in
/// the map: `a.b` is the key `"a.b"`, its nested twin `a` → `b` untouched. A
/// nested and a list slot are their own steps.
#[tokio::test]
async fn a_literal_dotted_key_summarizes_at_that_key() {
    let s = summarize_payload(
        &json!({"type": "take", "a": {"b": "kept"}, "a.b": null}),
        Some(&Blob::key("a.b", vec![0u8; 3])),
    );
    assert_eq!(
        s,
        r#"{"type": "take", "a": {"b": "kept"}, "a.b": "<bytes:3>"}"#
    );
    let s = summarize_payload(
        &json!({"type": "take", "items": [{"n": 0}, {"data": null}]}),
        Some(&Blob::new(
            vec![Step::from("items"), Step::Index(1), Step::from("data")],
            vec![0u8; 2],
        )),
    );
    assert_eq!(
        s,
        r#"{"type": "take", "items": [{"n": 0}, {"data": "<bytes:2>"}]}"#
    );
}

// ─── The kernel's own verbs are DECLARED, and the root's reflect renders them ───

/// The kernel's verbs in declaration order.
const KERNEL_VERB_NAMES: [&str; 11] = [
    "create_agent",
    "update_agent",
    "delete_agent",
    "ps",
    "ledger",
    "ack_deadletter",
    "kernel_start",
    "cancel",
    "shutdown_agents",
    "kernel_stop",
    "renderer",
];

/// What the root's reflect renders for EVERY kernel verb: `(verb, one-line tier, detailed
/// tier)`, in declaration order. The one-line tier is the argument list, then the first
/// sentence of the verb's doc; the detailed tier the whole doc, then each argument with
/// its type, whether it is required (or its default) and its description.
const KERNEL_VERB_TEXT: [(&str, &str, &str); 11] = [
    (
        "create_agent",
        r####"args: handler_module:string of at least 1 character(s) (req), parent_id:string of at least 1 character(s) (req), id:string matching /^[0-9]*[^/\\|.0-9](?:[^/\\|.]|\.[^/\\|.])*\.?$/?, meta:object?, agents:list[object]? — Creates a CHILD OF `parent_id` — any agent you name (your own id grows your own subtree); 'kernel_state' for top-level"####,
        r####"Creates a CHILD OF `parent_id` — any agent you name (your own id grows your own subtree); 'kernel_state' for top-level. No default parent. A handler_module that is a meta bundle (`bundles/<name>/bundle.yaml` with a base and no program) runs its base, with the `record` of the bundle under your fields; The handler must be installed. Every argument beyond these is a field of that bundle's record (`reflect bundles=all` lists them), and a field it does not have is refused.

args:
  handler_module:string of at least 1 character(s) (req) — The bundle the agent runs (`file_bridge.tools`, or a bare bundle name such as `file_bridge`).
  parent_id:string of at least 1 character(s) (req) — The agent that will OWN the new one: your own id for a tool you keep, `kernel_state` for a top-level agent.
  id:string matching /^[0-9]*[^/\\|.0-9](?:[^/\\|.]|\.[^/\\|.])*\.?$/? — Its id (one safe path segment: no separator, no `|`, not hidden, no `..`, not all digits). Absent: minted from the bundle's name.
  meta:object? — Optional; passed to the parent; see the parent's docs.
  agents:list[object]? — Optional: agents made in this same call, each a child of the new agent, as `{handler_module, id, ...fields}` (an entry may carry its own `agents`). Each entry is checked like a create of its own (create line, record fields, lines, live at birth); one refusal makes nothing. A `can` line given in this call reaches only ids made in this call; a line on any other agent needs the writer's own hold."####,
    ),
    (
        "update_agent",
        r####"args: id:string of at least 1 character(s) (req), meta:object? — EVERY FIELD YOU NAME IS REPLACED, NOT MERGED (a field you do not name is untouched), so a dict field must be sent WHOLE — `can` included: restate every line you want to keep, or the lines you omit are GONE"####,
        r####"EVERY FIELD YOU NAME IS REPLACED, NOT MERGED (a field you do not name is untouched), so a dict field must be sent WHOLE — `can` included: restate every line you want to keep, or the lines you omit are GONE. Each field needs an `update` (or `create`) line covering it on that agent. Every argument beyond `id` is a field of the agent's bundle's record, and a field it does not have is refused.

args:
  id:string of at least 1 character(s) (req) — The agent to update.
  meta:object? — Optional; passed to the parent; see the parent's docs."####,
    ),
    (
        "delete_agent",
        r####"args: id:string of at least 1 character(s) (req), keep_memory:bool?, meta:object? — CASCADES — deletes that agent AND ITS WHOLE SUBTREE, deepest first; refuses if any descendant carries `delete_lock`"####,
        r####"CASCADES — deletes that agent AND ITS WHOLE SUBTREE, deepest first; refuses if any descendant carries `delete_lock`. Needs a `create` line selecting that agent.

args:
  id:string of at least 1 character(s) (req) — The agent to delete.
  keep_memory:bool? — `true` leaves the persisted memory of the whole subtree alone.
  meta:object? — Optional; passed to the parent; see the parent's docs."####,
    ),
    (
        "ps",
        r####"args: limit:int >= 1?, after:string? — The live kernel-wide TASK TABLE — {tasks:[{id, agent, parent, verb, started_at}]}, one row per in-flight dispatch"####,
        r####"The live kernel-wide TASK TABLE — {tasks:[{id, agent, parent, verb, started_at}]}, one row per in-flight dispatch. An agent sees its own tree's rows, and needs a line on the root that calls `ps`. Paged.

args:
  limit:int >= 1? — A page size: absent, everything.
  after:string? — The cursor `next` of the previous page."####,
    ),
    (
        "ledger",
        r####"args: limit:int >= 1?, after:string? — The newest 10000 executions and what they became — named under its id, unnamed under its minted pid — {executions:[{id, target, status, attempts, retries, named, outcome?, acked?}]}, paged, scoped to what YOU originated; read from the kernel's memory store plus what is not yet flushed"####,
        r####"The newest 10000 executions and what they became — named under its id, unnamed under its minted pid — {executions:[{id, target, status, attempts, retries, named, outcome?, acked?}]}, paged, scoped to what YOU originated; read from the kernel's memory store plus what is not yet flushed. `outcome` keeps the RESULT only for a named call, up to 256 KiB; a dead letter keeps its error; anything else is {status, bytes} — the reply itself went to its caller. Failed/timed_out/cancelled rows are the dead-letter queue (announced by the `on_deadletter` event): inspect, retry with a NEW id if you choose, then `ack_deadletter` it — nothing is retried silently.

args:
  limit:int >= 1? — A page size: absent, everything.
  after:string? — The cursor `next` of the previous page."####,
    ),
    (
        "ack_deadletter",
        r####"args: id:int|string (req) — Acknowledges a DEAD LETTER (failed/timed_out/cancelled) you originated: recorded in the kernel's store, it may then be pruned"####,
        r####"Acknowledges a DEAD LETTER (failed/timed_out/cancelled) you originated: recorded in the kernel's store, it may then be pruned. Returns {acked:true, id}.

args:
  id:int|string (req) — An execution id, or its name."####,
    ),
    (
        "kernel_start",
        r####"No args — THE START SEQUENCE — the root must name `memory_store_id` (fail loud otherwise): boots the root, then that store, starts flushing the kernel's execution rows into it, then boots every other agent in registration order"####,
        r####"THE START SEQUENCE — the root must name `memory_store_id` (fail loud otherwise): boots the root, then that store, starts flushing the kernel's execution rows into it, then boots every other agent in registration order. Idempotent. Returns {started, store, booted:[ids]}.

No args."####,
    ),
    (
        "cancel",
        r####"args: task_id:int|string (req) — Kills that task AND ITS SUBTREE — the id names its own agent"####,
        r####"Kills that task AND ITS SUBTREE — the id names its own agent. Returns {cancelled:bool, killed:[…]}; the blocked caller's batch item settles as status:'cancelled'. Unknown id ⇒ {cancelled:false}.

args:
  task_id:int|string (req) — The task's id (`ps` lists them, to a caller that holds `ps`), or the name the caller gave its own execution."####,
    ),
    (
        "shutdown_agents",
        r####"No args — Stops the AGENTS, not the process: drains (new roots refused), sends `shutdown` to every agent advertising it, waits for in-flight work, cancels the rest"####,
        r####"Stops the AGENTS, not the process: drains (new roots refused), sends `shutdown` to every agent advertising it, waits for in-flight work, cancels the rest. Returns {drained, shut:[ids], cancelled:[ids]}.

No args."####,
    ),
    (
        "kernel_stop",
        r####"No args — Stops the kernel PROCESS gracefully — drain, every call settles (done, or cancelled into the dead letters), the last rows flush, agents shut down, exit"####,
        r####"Stops the kernel PROCESS gracefully — drain, every call settles (done, or cancelled into the dead letters), the last rows flush, agents shut down, exit. Under env:'container', the container.

No args."####,
    ),
    (
        "renderer",
        r####"args: id:string of at least 1 character(s) (req) — The RENDERER of agent `id`: the page script (`export function mount(ctx)`) and the ratatui view its bundle gives for its record, or the record's own `view.ratatui`"####,
        r####"The RENDERER of agent `id`: the page script (`export function mount(ctx)`) and the ratatui view its bundle gives for its record, or the record's own `view.ratatui`. Needs a line on that agent (any verb). Returns {id, source, ratatui}: `source` null when its bundle draws nothing in the page, `ratatui` (the JSON view a terminal draws, see fantastic-ratatui) null when it has none.

args:
  id:string of at least 1 character(s) (req) — The agent whose renderer is read."####,
    ),
];

#[test]
fn kernel_verbs_are_declared_in_order_and_rendered() {
    let names: Vec<&str> = crate::declared::kernel::VERBS
        .iter()
        .map(|v| v.name)
        .collect();
    assert_eq!(names, KERNEL_VERB_NAMES);
    let rows = crate::docs::entries_of_decls(&[crate::declared::kernel::VERBS], &[]);
    assert_eq!(rows.len(), KERNEL_VERB_TEXT.len());
    for ((verb, one, detail), (name, want_one, want_detail)) in rows.iter().zip(KERNEL_VERB_TEXT) {
        assert_eq!(verb, name);
        assert_eq!(one, want_one, "{name}: one line");
        assert_eq!(detail, want_detail, "{name}: detailed");
    }
}

#[tokio::test]
async fn reflect_of_the_root_serves_the_rendered_text_of_all_eleven_kernel_verbs() {
    let kernel = Arc::new(Kernel::new());
    let root = make_agent("kernel_state");
    kernel.register(Arc::clone(&root));
    kernel.set_root(root);
    for (tier, pick) in [("oneliners", 1usize), ("detailed", 2)] {
        let out = send_text(
            &kernel,
            "kernel",
            json!({"type": "reflect", "tree": "none", "tier": tier, "part": "docs"}),
        )
        .await
        .result;
        assert_eq!(out["tier"], tier, "{out}");
        let verbs = out["verbs"].as_object().expect("verbs");
        // the eleven kernel verbs, then the one every agent answers
        let names: Vec<&str> = verbs.keys().map(String::as_str).collect();
        assert_eq!(names[..11], KERNEL_VERB_NAMES, "{tier}: {out}");
        assert_eq!(names[11..], ["reflect"], "{tier}: {out}");
        for entry in KERNEL_VERB_TEXT {
            let want = if pick == 1 { entry.1 } else { entry.2 };
            assert_eq!(verbs[entry.0], want, "{tier} {}", entry.0);
        }
        assert!(out.get("schemas").is_none(), "part docs: {out}");
    }
    // one verb, either tier, with its schema
    let one = send_text(
        &kernel,
        "kernel",
        json!({"type": "reflect", "tree": "none", "verb": "cancel", "tier": "detailed"}),
    )
    .await
    .result;
    assert_eq!(one["verbs"].as_object().unwrap().len(), 1, "{one}");
    assert_eq!(one["verbs"]["cancel"], KERNEL_VERB_TEXT[7].2, "{one}");
    assert_eq!(keys_of_map(&one["schemas"]), ["cancel"], "{one}");
    // a verb it does not answer is refused, naming the verbs it does
    let none = send_text(
        &kernel,
        "kernel",
        json!({"type": "reflect", "tree": "none", "verb": "list_agents"}),
    )
    .await
    .result;
    assert_eq!(none["reason"], "bad_arg", "{none}");
    assert_eq!(none["arg"], "verb", "{none}");
    let hint = none["hint"].as_str().expect("a hint");
    assert!(
        hint.contains("create_agent") && hint.contains("reflect"),
        "{none}"
    );
}

/// The keys of a JSON object, in order.
fn keys_of_map(v: &Value) -> Vec<&str> {
    v.as_object()
        .map(|o| o.keys().map(String::as_str).collect())
        .unwrap_or_default()
}

/// The one-line tier cuts a doc at its first top-level `. ` or the end of its first
/// paragraph — never inside brackets — for builtin and dynamic verbs alike.
#[test]
fn the_one_line_tier_is_the_first_sentence_of_the_doc() {
    let line = |doc: &str| {
        let v = crate::DynVerb::new(
            "v",
            doc,
            json!({"type": "object"}).as_object().expect("an object"),
        );
        crate::verbs::line(&crate::verbs::Row {
            name: &v.name,
            schema: &v.schema,
        })
    };
    assert_eq!(line("Finds q. Then more."), "No args — Finds q");
    assert_eq!(
        line("Start the loop unless `watch=false`\n(a loader). More.\n\nX."),
        "No args — Start the loop unless `watch=false` (a loader)"
    );
    assert_eq!(
        line("A (note. inside) brackets. More."),
        "No args — A (note. inside) brackets"
    );
    assert_eq!(
        line("Whole paragraph only\n\nSecond."),
        "No args — Whole paragraph only"
    );
    assert_eq!(line(""), "No args");
}

// ─── one dispatch per channel ───────────────────────────────────────────────
//
// The text and binary dispatch paths carry the same prologue (kernel-verb
// root-only check, root reflect, bare-agent answers, not-installed refusal,
// bundle error → raise). These pin what the BINARY leg answers at every branch,
// against the TEXT leg's answer for the same payload, so merging the two
// dispatches cannot change either.

/// A root (`kernel_state`, bare) and one bare child under it.
fn root_and_child() -> Arc<Kernel> {
    let kernel = Arc::new(Kernel::new());
    let root = make_agent("kernel_state");
    kernel.register(Arc::clone(&root));
    kernel.set_root(Arc::clone(&root));
    let child = Agent::new(
        AgentId::from("kid"),
        None,
        Some(AgentId::from("kernel_state")),
        Map::new(),
        Path::new("/tmp/nowhere").join("kid"),
        true,
    );
    kernel.register(child);
    kernel
}

async fn send_text(kernel: &Arc<Kernel>, target: &str, payload: Value) -> crate::outcome::Outcome {
    crate::test_support::send_settled(kernel, vec![Item::new(AgentId::from(target), payload)])
        .await
        .remove(0)
}

async fn send_binary(
    kernel: &Arc<Kernel>,
    target: &str,
    payload: Value,
    blob: Vec<u8>,
) -> crate::outcome::Outcome {
    crate::test_support::send_settled(
        kernel,
        vec![Item::new(AgentId::from(target), payload).with_binary_key("bytes", blob)],
    )
    .await
    .remove(0)
}

#[tokio::test]
async fn a_binary_kernel_verb_to_a_child_is_not_here_exactly_as_text() {
    let kernel = root_and_child();
    for verb in ["create_agent", "ps", "ledger"] {
        let bin = send_binary(&kernel, "kid", json!({"type": verb}), vec![1, 2]).await;
        let txt = send_text(&kernel, "kid", json!({"type": verb})).await;
        let want = format!(
            "{{\"error\":\"{verb} is a kernel verb — kid does not answer it\",\
             \"reason\":\"not_here\",\
             \"hint\":\"address the kernel root ('kernel'); name the agent you mean in \
             `parent_id` / `id`\",\"verb\":\"{verb}\"}}"
        );
        assert_eq!(serde_json::to_string(&bin.result).unwrap(), want, "{verb}");
        assert_eq!(bin.result, txt.result, "{verb}: binary == text");
        assert_eq!(bin.status, txt.status, "{verb}");
        assert_eq!(bin.body, None, "{verb}: a refusal carries no body");
    }
}

#[tokio::test]
async fn a_binary_kernel_verb_on_the_root_is_answered_as_text() {
    let kernel = root_and_child();
    let ask = json!({"type": "cancel", "task_id": 424_242});
    let bin = send_binary(&kernel, "kernel_state", ask.clone(), vec![9]).await;
    let txt = send_text(&kernel, "kernel_state", ask.clone()).await;
    assert_eq!(
        bin.status,
        crate::outcome::Status::Completed,
        "{}",
        bin.result
    );
    assert_eq!(
        bin.result, txt.result,
        "the root answers the kernel verb on both legs"
    );
    assert_eq!(bin.result["cancelled"], false, "{}", bin.result);
    assert_eq!(bin.body, None, "a kernel verb returns no chunk");
    // the `kernel` alias resolves to the root on the binary leg too
    let alias = send_binary(&kernel, "kernel", ask, vec![9]).await;
    assert_eq!(alias.result, txt.result);
}

#[tokio::test]
async fn a_binary_reflect_on_a_bare_agent_answers_as_text_and_a_lifecycle_verb_is_refused() {
    let kernel = root_and_child();
    let bin = send_binary(&kernel, "kid", json!({"type": "reflect"}), vec![1]).await;
    let txt = send_text(&kernel, "kid", json!({"type": "reflect"})).await;
    assert_eq!(bin.status, crate::outcome::Status::Completed);
    assert_eq!(bin.result, txt.result, "bare-agent reflect: binary == text");
    assert_eq!(bin.result["id"], "kid");
    assert_eq!(bin.body, None);
    for verb in ["boot", "shutdown"] {
        let bin = send_binary(&kernel, "kid", json!({"type": verb}), vec![1]).await;
        let txt = send_text(&kernel, "kid", json!({"type": verb})).await;
        assert_eq!(
            bin.result["reason"], "unhandled",
            "{verb}: a bare agent has no such verb"
        );
        assert_eq!(bin.result, txt.result, "{verb}");
        assert_eq!(bin.body, None, "{verb}");
    }
}

/// A bundle whose binary handler answers `Ok((None, body))` and whose text
/// handler answers `Ok(None)` or raises, by verb.
struct NoReply;
crate::stand_in_verbs!(noreply_verbs { EchoV "echo" {  }, EmptyV "empty" {  }, RaiseV "raise" {  } });
#[async_trait::async_trait]
impl crate::bundle::Handler for NoReply {
    type Call = noreply_verbs::Call;
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn name(&self) -> &str {
        "no_reply"
    }
    fn verbs(&self) -> &'static [crate::Verb] {
        noreply_verbs::VERBS
    }
    fn record(&self) -> &'static crate::RecordDecl {
        crate::fixture_record!()
    }
    async fn handle(
        &self,
        _agent_id: &AgentId,
        _call: Self::Call,
        _kernel: &Arc<Kernel>,
    ) -> Result<crate::bundle::Reply, crate::bundle::BundleError> {
        Ok(None)
    }
    async fn handle_binary(
        &self,
        _agent_id: &AgentId,
        call: Self::Call,
        body: Option<crate::outcome::Blob>,
        _kernel: &Arc<Kernel>,
    ) -> Result<(crate::bundle::Reply, Option<crate::outcome::Blob>), crate::bundle::BundleError>
    {
        let header = call.payload();
        let blob: Vec<u8> = body.map(|b| b.bytes.to_vec()).unwrap_or_default();
        match verb_of(&header) {
            "raise" => Err(crate::bundle::BundleError::from("kaboom")),
            "empty" => Ok((None, None)),
            _ => Ok((None, Some(crate::outcome::Blob::key("bytes", blob)))),
        }
    }
}

fn kernel_with_no_reply() -> Arc<Kernel> {
    let mut kernel = Kernel::new();
    let mut reg = crate::bundle::BundleRegistry::new();
    reg.register("no_reply.tools", NoReply);
    kernel.bundles = reg;
    let kernel = Arc::new(kernel);
    kernel.register(Agent::new(
        AgentId::from("nr"),
        Some("no_reply.tools".to_string()),
        None,
        Map::new(),
        Path::new("/tmp/nowhere").join("nr"),
        true,
    ));
    kernel
}

#[tokio::test]
async fn a_binary_handler_with_no_reply_settles_null_and_keeps_its_body() {
    let kernel = kernel_with_no_reply();
    let out = send_binary(&kernel, "nr", json!({"type": "echo"}), vec![4, 5, 6]).await;
    assert_eq!(out.status, crate::outcome::Status::Completed);
    assert_eq!(out.result, Value::Null, "Ok(None) is a null reply");
    assert_eq!(
        out.body,
        Some(Blob::key("bytes", vec![4, 5, 6])),
        "the body still rides back"
    );
    let out = send_binary(&kernel, "nr", json!({"type": "empty"}), vec![4]).await;
    assert_eq!(out.result, Value::Null);
    assert_eq!(out.body, None, "no chunk at all stays no chunk");
    let txt = send_text(&kernel, "nr", json!({"type": "echo"})).await;
    assert_eq!(
        txt.result,
        Value::Null,
        "the text leg's Ok(None) is null too"
    );
    assert_eq!(txt.status, crate::outcome::Status::Completed);
}

#[tokio::test]
async fn a_bundle_error_raises_one_shape_with_or_without_a_request_body() {
    // ONE dispatch (`handle_binary`) — a call with a body and a plain call reach
    // the same handler and settle the same raise.
    let kernel = kernel_with_no_reply();
    let bin = send_binary(&kernel, "nr", json!({"type": "raise"}), vec![1]).await;
    assert_eq!(bin.status, crate::outcome::Status::Failed);
    assert_eq!(
        serde_json::to_string(&bin.result).unwrap(),
        r#"{"error":"kaboom","raised":true}"#
    );
    assert_eq!(bin.body, None);
    let txt = send_text(&kernel, "nr", json!({"type": "raise"})).await;
    assert_eq!(txt.status, crate::outcome::Status::Failed);
    assert_eq!(
        serde_json::to_string(&txt.result).unwrap(),
        r#"{"error":"kaboom","raised":true}"#
    );
    assert_eq!(txt.body, None);
}

#[tokio::test]
async fn binary_refusals_for_bare_and_uninstalled_agents_are_byte_identical_to_text() {
    let kernel = Arc::new(Kernel::new());
    kernel.register(make_agent("bare2"));
    kernel.register(Agent::new(
        AgentId::from("orphan2"),
        Some("nope_state.tools".to_string()),
        None,
        Map::new(),
        Path::new("/tmp/nowhere").join("orphan2"),
        true,
    ));
    for (id, want) in [
        (
            "bare2",
            r#"{"error":"agent 'bare2' has no handler_module; cannot answer verb 'ingest'","reason":"unhandled","verb":"ingest"}"#,
        ),
        (
            "orphan2",
            r#"{"error":"agent 'orphan2': handler_module 'nope_state.tools' cannot be imported in this runtime: ModuleNotFoundError: No module named 'nope_state'","reason":"unhandled","verb":"ingest"}"#,
        ),
    ] {
        let bin = send_binary(&kernel, id, json!({"type": "ingest"}), vec![1]).await;
        let txt = send_text(&kernel, id, json!({"type": "ingest"})).await;
        assert_eq!(serde_json::to_string(&bin.result).unwrap(), want, "{id}");
        assert_eq!(bin.result, txt.result, "{id}");
        assert_eq!(bin.status, txt.status, "{id}");
    }
}

// ─── PINS: the call context at every hop (CallCtx) ─────────────────────────

/// Records, per handler run, what the call context says, and forwards along
/// `next` — every forward the handler's own send, so gated as that agent.
#[derive(Default)]
struct HopLog(std::sync::Mutex<Vec<Value>>);
struct Hop(Arc<HopLog>);
#[async_trait::async_trait]
impl crate::bundle::Handler for Hop {
    type Call = sent_verbs::Call;
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn name(&self) -> &str {
        "hop"
    }
    fn verbs(&self) -> &'static [crate::Verb] {
        sent_verbs::VERBS
    }
    fn record(&self) -> &'static crate::RecordDecl {
        crate::fixture_record!()
    }
    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<crate::bundle::Reply, crate::bundle::BundleError> {
        let payload = &call.payload();
        if verb_of(payload) != "hop" {
            return Ok(None);
        }
        self.0 .0.lock().unwrap().push(json!({
            "at": agent_id.0,
            "sender": current_sender().map(|a| a.0),
            "origin": current_origin().map(|a| a.0),
            "in_task": current_task().is_some(),
        }));
        let mut rest: Vec<Value> = payload
            .get("next")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if rest.is_empty() {
            return Ok(Some(json!({"at": agent_id.0})));
        }
        let next = rest.remove(0);
        let item = Item::new(
            AgentId::from(next.as_str().unwrap()),
            json!({"type": "hop", "next": rest}),
        );
        let out = crate::test_support::send_settled(kernel, vec![item]).await;
        let o = out.into_iter().next().unwrap();
        Ok(Some(
            json!({"via": agent_id.0, "status": format!("{:?}", o.status), "got": o.result}),
        ))
    }
}

/// `ids` registered under `hop.tools`, each with the given explicit grants.
fn hop_kernel(agents: &[(&str, Value)]) -> (Arc<Kernel>, Arc<HopLog>) {
    let log = Arc::new(HopLog::default());
    let mut kernel = Kernel::new();
    let mut reg = crate::bundle::BundleRegistry::new();
    reg.register("hop.tools", Hop(Arc::clone(&log)));
    kernel.bundles = reg;
    let kernel = Arc::new(kernel);
    let root = make_agent("kernel_state");
    kernel.register(Arc::clone(&root));
    kernel.set_root(root);
    for (id, can) in agents {
        let mut meta = Map::new();
        meta.insert("can".into(), can.clone());
        kernel.register(Agent::new(
            AgentId::from(*id),
            Some("hop.tools".to_string()),
            None,
            meta,
            Path::new("/tmp/nowhere").join(id),
            true,
        ));
    }
    (kernel, log)
}

fn hop_chain() -> (Arc<Kernel>, Arc<HopLog>) {
    hop_kernel(&[
        ("h_a", json!({"h_b": {"call": ["*"]}})),
        ("h_b", json!({"h_c": {"call": ["*"]}})),
        ("h_c", json!({})),
        ("h_d", json!({})),
    ])
}

#[tokio::test]
async fn sender_is_the_callee_and_origin_the_caller_at_every_hop() {
    let (kernel, log) = hop_chain();
    let out = send_text(
        &kernel,
        "h_a",
        json!({"type": "hop", "next": ["h_b", "h_c"]}),
    )
    .await;
    assert_eq!(
        out.status,
        crate::outcome::Status::Completed,
        "{}",
        out.result
    );
    assert_eq!(
        out.result,
        json!({"via": "h_a", "status": "Completed", "got":
               {"via": "h_b", "status": "Completed", "got": {"at": "h_c"}}})
    );
    let seen = log.0.lock().unwrap().clone();
    assert_eq!(
        seen,
        vec![
            json!({"at": "h_a", "sender": "h_a", "origin": null, "in_task": true}),
            json!({"at": "h_b", "sender": "h_b", "origin": "h_a", "in_task": true}),
            json!({"at": "h_c", "sender": "h_c", "origin": "h_b", "in_task": true}),
        ]
    );
    // Outside every dispatch the context is empty again.
    assert_eq!(current_sender(), None);
    assert_eq!(current_origin(), None);
    assert_eq!(current_task(), None);
}

#[tokio::test]
async fn a_handler_cannot_send_as_anyone_but_itself() {
    // IDENTITY COMES FROM DISPATCH: h_a holds NO line on h_d — a nested send
    // from h_a's handler is h_a's, and refused with the unknown answer. There is
    // no switch to make it anyone else's.
    let (kernel, log) = hop_chain();
    let out = send_text(&kernel, "h_a", json!({"type": "hop", "next": ["h_d"]})).await;
    assert_eq!(out.result["status"], "Failed", "{}", out.result);
    assert_eq!(
        out.result["got"],
        crate::test_support::unknown_to(&kernel, "h_a", "h_d"),
        "{}",
        out.result
    );
    assert_eq!(log.0.lock().unwrap().len(), 1, "h_d's handler never ran");
}

#[tokio::test]
async fn kernel_bookkeeping_runs_the_handler_as_the_agent_with_no_origin() {
    // The kernel's own call (`bookkeeping`) is not a send: no gate, no call row,
    // no task row. The handler runs AS ITS AGENT — so its own sends are gated as
    // that agent — and sees no origin: the kernel asked.
    let (kernel, log) = hop_chain();
    let h_d = kernel.resolve_target("h_d").unwrap();
    let rows_before = kernel.rows.all().len();
    let out = kernel
        .bookkeeping(&h_d, json!({"type": "hop", "next": []}), None)
        .await;
    assert_eq!(
        out.status,
        crate::outcome::Status::Completed,
        "{}",
        out.result
    );
    assert!(out.pid.is_none());
    assert_eq!(
        log.0.lock().unwrap().clone(),
        vec![json!({"at": "h_d", "sender": "h_d", "origin": null, "in_task": false})]
    );
    assert_eq!(kernel.rows.all().len(), rows_before, "no call row");
    // its nested send is h_d's own — h_d holds no line on h_a: refused
    log.0.lock().unwrap().clear();
    let out = kernel
        .bookkeeping(&h_d, json!({"type": "hop", "next": ["h_a"]}), None)
        .await;
    assert_eq!(
        out.result["got"],
        crate::test_support::unknown_to(&kernel, "h_d", "h_a"),
        "{}",
        out.result
    );
}

#[tokio::test]
async fn a_peer_target_in_can_is_refused_at_the_write() {
    // peers are parked: no line names a `<guid>|…` target
    let (kernel, _log) = hop_chain();
    let refused = send_text(
        &kernel,
        "kernel",
        json!({"type": "update_agent", "id": "h_d",
               "can": {"g2|scout": {"call": ["*"]}, "g3|*": {"call": ["*"]}}}),
    )
    .await;
    assert_eq!(
        refused.result["reason"], "invalid_meta",
        "{}",
        refused.result
    );
}

#[tokio::test]
async fn while_draining_shutdown_traffic_and_live_work_pass_and_new_roots_do_not() {
    let (kernel, log) = hop_chain();
    let _ = kernel.shutdown_agents().await;
    assert!(kernel.draining());
    // a new root — operator or agent — is refused, coded, with the exact text
    for sender in [None, Some("h_a")] {
        let fut = crate::test_support::send_settled(
            &kernel,
            vec![Item::new(AgentId::from("h_b"), json!({"type": "hop"}))],
        );
        let out = match sender {
            None => fut.await,
            Some(s) => as_agent(AgentId::from(s), fut).await,
        }
        .remove(0);
        assert_eq!(out.status, crate::outcome::Status::Failed);
        assert_eq!(
            serde_json::to_string(&out.result).unwrap(),
            r#"{"error":"send: the kernel is draining for shutdown — no new work is accepted; in-flight work may finish","reason":"draining"}"#,
            "{sender:?}"
        );
        assert!(out.pid.is_none());
    }
    assert!(log.0.lock().unwrap().is_empty(), "no handler ran");
    // the kernel's own shutdown traffic passes, AND a send from inside that
    // live work (h_a → h_b → h_c) passes too
    let out = with_shutdown(crate::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("h_a"),
            json!({"type": "hop", "next": ["h_b", "h_c"]}),
        )],
    ))
    .await
    .remove(0);
    assert_eq!(
        out.status,
        crate::outcome::Status::Completed,
        "{}",
        out.result
    );
    assert_eq!(
        out.result["got"]["got"],
        json!({"at": "h_c"}),
        "every nested hop ran: {}",
        out.result
    );
    // the root's control surface stays open
    let out = send_text(&kernel, "kernel", json!({"type": "ps"})).await;
    assert_eq!(
        out.status,
        crate::outcome::Status::Completed,
        "{}",
        out.result
    );
    let out = send_text(&kernel, "kernel", json!({"type": "reflect"})).await;
    assert_eq!(out.status, crate::outcome::Status::Completed);
    // outside the scope the flag is clear again
    assert!(!in_shutdown());
}

// ─── PINS: `ack_deadletter` (kernel_verbs' `as_id` / `raised` users) ───────

#[tokio::test]
async fn ack_deadletter_refusals_and_acks_are_byte_exact() {
    let kernel = kernel_with_no_reply();
    let root = make_agent("kernel_state");
    kernel.register(Arc::clone(&root));
    kernel.set_root(root);
    let ack = |id: Value| {
        let kernel = Arc::clone(&kernel);
        async move {
            let r = send_text(
                &kernel,
                "kernel",
                json!({"type": "ack_deadletter", "id": id}),
            )
            .await;
            serde_json::to_string(&r.result).unwrap()
        }
    };
    // a FAILED execution (a raise) and a COMPLETED one, both named
    let failed = crate::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from("nr"), json!({"type": "raise"})).with_id("dl_job")],
    )
    .await
    .remove(0);
    assert_eq!(failed.status, crate::outcome::Status::Failed);
    let fid = failed.pid.expect("a failed execution has an id").0;
    let done = crate::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from("nr"), json!({"type": "echo"})).with_id("ok_job")],
    )
    .await
    .remove(0);
    let did = done.pid.expect("an id").0;

    let missing = r#"{"error":"ack_deadletter: argument 'id' must be int|string, got NoneType","reason":"bad_arg","hint":"ack_deadletter takes — args: id:int|string (req). id: An execution id, or its name.","arg":"id","verb":"ack_deadletter"}"#;
    assert_eq!(ack(Value::Null).await, missing);
    // an empty text names no execution
    assert_eq!(
        ack(json!("")).await,
        r#"{"error":"ack_deadletter: no execution '' of yours in the ledger","reason":"not_found","arg":"id"}"#
    );
    assert_eq!(
        ack(json!("nobody")).await,
        r#"{"error":"ack_deadletter: no execution 'nobody' of yours in the ledger","reason":"not_found","arg":"id"}"#
    );
    assert_eq!(
        ack(json!(987_654_321)).await,
        r#"{"error":"ack_deadletter: no execution 987654321 of yours in the ledger","reason":"not_found","arg":"id"}"#
    );
    assert_eq!(
        ack(json!(did)).await,
        format!(
            r#"{{"error":"ack_deadletter: execution {did} is 'completed', not a dead letter — only failed / timed_out / cancelled work is acknowledged","reason":"bad_arg","arg":"id"}}"#
        )
    );
    // by NAME, then again by its id, a number or its digits as text: acked, then
    // already acked
    assert_eq!(
        ack(json!("dl_job")).await,
        format!(r#"{{"acked":true,"id":{fid}}}"#)
    );
    assert_eq!(
        ack(json!(fid)).await,
        format!(r#"{{"acked":true,"id":{fid},"already":true}}"#)
    );
    assert_eq!(
        ack(json!(fid.to_string())).await,
        format!(r#"{{"acked":true,"id":{fid},"already":true}}"#)
    );
    // digits an execution has as its NAME are that one
    let named = crate::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from("nr"), json!({"type": "raise"})).with_id("7000001")],
    )
    .await
    .remove(0);
    let nid = named.pid.expect("an id").0;
    assert_eq!(
        ack(json!("7000001")).await,
        format!(r#"{{"acked":true,"id":{nid}}}"#)
    );
}

/// SECRET MARKS (`crate::secret`): the handler gets the payload as sent and reads
/// the marks; the call row and every state event carry the value as `[secret]`.
#[tokio::test]
async fn a_marked_value_is_shown_never_kept() {
    use crate::bundle::{BundleError, BundleRegistry, Handler, Reply};
    struct Probe;
    #[async_trait::async_trait]
    impl Handler for Probe {
        type Call = sent_verbs::Call;
        fn man(&self) -> &'static str {
            "A test stand-in."
        }
        fn name(&self) -> &str {
            "secret_probe"
        }
        fn verbs(&self) -> &'static [crate::Verb] {
            sent_verbs::VERBS
        }
        fn record(&self) -> &'static crate::RecordDecl {
            crate::fixture_record!()
        }
        async fn handle(
            &self,
            _agent_id: &AgentId,
            call: Self::Call,
            _kernel: &Arc<Kernel>,
        ) -> Result<Reply, BundleError> {
            let payload = &call.payload();
            Ok(Some(
                json!({"got": payload["fields"]["api_key"], "marks": crate::secret::current_secret()}),
            ))
        }
    }
    let mut kernel = Kernel::new();
    let mut reg = BundleRegistry::new();
    reg.register("secret_probe.tools", Probe);
    kernel.bundles = reg;
    let kernel = Arc::new(kernel);
    kernel.register(Agent::new(
        AgentId::from("sp"),
        Some("secret_probe.tools".to_string()),
        None,
        Map::new(),
        Path::new("/tmp/nowhere").join("sp"),
        true,
    ));
    let seen = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let sink = Arc::clone(&seen);
    let _t = kernel.add_state_subscriber(Arc::new(move |ev: &Value, _b| {
        sink.lock().expect("sink poisoned").push(ev.clone());
    }));
    let payload = json!({"type": "set", "ref": "r", "fields": {"api_key": "sk-REAL"}});
    let out = crate::test_support::send_settled(
        &kernel,
        vec![Item::new("sp", payload).with_secret(["fields.api_key"])],
    )
    .await
    .remove(0);
    assert_eq!(
        out.result,
        json!({"got": "sk-REAL", "marks": ["fields.api_key"]})
    );
    let rows = crate::test_support::rows_about(&kernel, &AgentId::from("sp"));
    let call = rows
        .iter()
        .find(|r| r.get("kind") == Some(&json!("call")))
        .expect("a call row");
    assert_eq!(
        call.get("payload").map(|p| p["fields"]["api_key"].clone()),
        Some(json!("[secret]"))
    );
    assert_eq!(call.get("secret"), Some(&json!(["fields.api_key"])));
    let events = format!("{:?}", seen.lock().expect("sink poisoned"));
    assert!(
        !events.contains("sk-REAL"),
        "the state stream carried the value"
    );
    assert!(events.contains("[secret]"));
    // malformed marks are refused before anything runs
    for bad in [vec![""], vec!["a..b"], vec!["type"]] {
        let out = crate::test_support::send_settled(
            &kernel,
            vec![Item::new("sp", json!({"type": "set"})).with_secret(bad.clone())],
        )
        .await
        .remove(0);
        assert_eq!(out.result["arg"], json!("secret"), "{bad:?}");
    }
}

/// A BUNDLE names its own secret paths: `payload_secret` marks a `put`'s field
/// (no `with_secret` on the item), `reply_secret` marks a `take`'s reply. The
/// handler still sees and answers the values; the rows, the ledger and the state
/// stream carry only `[secret]`.
#[tokio::test]
async fn a_bundle_names_its_own_secret_paths() {
    use crate::bundle::{BundleError, BundleRegistry, Handler, Reply};
    struct Vault;
    #[async_trait::async_trait]
    impl Handler for Vault {
        type Call = sent_verbs::Call;
        fn man(&self) -> &'static str {
            "A test stand-in."
        }
        fn name(&self) -> &str {
            "vault_probe"
        }
        fn verbs(&self) -> &'static [crate::Verb] {
            sent_verbs::VERBS
        }
        fn record(&self) -> &'static crate::RecordDecl {
            crate::fixture_record!()
        }
        fn payload_secret(&self, payload: &Value) -> Vec<String> {
            if payload.get("type") == Some(&json!("put")) {
                vec!["fields.api_key".into()]
            } else {
                Vec::new()
            }
        }
        fn reply_secret(&self, payload: &Value, _reply: &Value) -> Vec<String> {
            if payload.get("type") == Some(&json!("take")) {
                vec!["token".into()]
            } else {
                Vec::new()
            }
        }
        async fn handle(
            &self,
            _agent_id: &AgentId,
            call: Self::Call,
            _kernel: &Arc<Kernel>,
        ) -> Result<Reply, BundleError> {
            let payload = &call.payload();
            Ok(Some(match payload.get("type").and_then(Value::as_str) {
                Some("put") => json!({"seen": payload["fields"]["api_key"]}),
                _ => json!({"token": "tk-REAL", "host": "h"}),
            }))
        }
    }
    let mut kernel = Kernel::new();
    let mut reg = BundleRegistry::new();
    reg.register("vault_probe.tools", Vault);
    kernel.bundles = reg;
    let kernel = Arc::new(kernel);
    kernel.register(Agent::new(
        AgentId::from("vp"),
        Some("vault_probe.tools".to_string()),
        None,
        Map::new(),
        Path::new("/tmp/nowhere").join("vp"),
        true,
    ));
    let seen = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let sink = Arc::clone(&seen);
    let _t = kernel.add_state_subscriber(Arc::new(move |ev: &Value, _b| {
        sink.lock().expect("sink poisoned").push(ev.clone());
    }));
    let put = crate::test_support::send_settled(
        &kernel,
        vec![Item::new(
            "vp",
            json!({"type": "put", "fields": {"api_key": "sk-REAL"}}),
        )],
    )
    .await
    .remove(0);
    assert_eq!(put.result, json!({"seen": "sk-REAL"}));
    let take = crate::test_support::send_settled(
        &kernel,
        vec![Item::new("vp", json!({"type": "take"})).with_id("t1")],
    )
    .await
    .remove(0);
    assert_eq!(take.result["token"], json!("tk-REAL"));
    let rows = serde_json::to_string(&kernel.rows.all()).unwrap();
    assert!(
        !rows.contains("sk-REAL") && !rows.contains("tk-REAL"),
        "a row kept a value"
    );
    assert!(rows.contains("[secret]"));
    let ledger = crate::test_support::send_settled(
        &kernel,
        vec![Item::new("kernel", json!({"type": "ledger"}))],
    )
    .await
    .remove(0);
    assert!(
        !ledger.result.to_string().contains("tk-REAL"),
        "the ledger kept the reply"
    );
    let events = format!("{:?}", seen.lock().expect("sink poisoned"));
    assert!(!events.contains("sk-REAL") && !events.contains("tk-REAL"));
    // a second take with the same id is answered from RAM, whole, to the caller
    let again = crate::test_support::send_settled(
        &kernel,
        vec![Item::new("vp", json!({"type": "take"})).with_id("t1")],
    )
    .await
    .remove(0);
    assert_eq!(again.result["token"], json!("tk-REAL"));
}

/// Review bug 3: a bundle's reply names its `error` as a secret path, because the
/// error echoes the value. The call row shows `[secret]`, never the value; the caller
/// still gets the error whole.
#[tokio::test]
async fn a_call_error_echoing_a_secret_is_shown_in_the_row() {
    use crate::bundle::{BundleError, BundleRegistry, Handler, Reply};
    struct Echo;
    #[async_trait::async_trait]
    impl Handler for Echo {
        type Call = sent_verbs::Call;
        fn man(&self) -> &'static str {
            "A test stand-in."
        }
        fn name(&self) -> &str {
            "echo_probe"
        }
        fn verbs(&self) -> &'static [crate::Verb] {
            sent_verbs::VERBS
        }
        fn record(&self) -> &'static crate::RecordDecl {
            crate::fixture_record!()
        }
        fn reply_secret(&self, payload: &Value, _reply: &Value) -> Vec<String> {
            if payload.get("type") == Some(&json!("fail")) {
                vec!["error".into()]
            } else {
                Vec::new()
            }
        }
        async fn handle(
            &self,
            _agent_id: &AgentId,
            _call: Self::Call,
            _kernel: &Arc<Kernel>,
        ) -> Result<Reply, BundleError> {
            Ok(Some(json!({"error": "bad key sk-ERR-REAL"})))
        }
    }
    let mut kernel = Kernel::new();
    let mut reg = BundleRegistry::new();
    reg.register("echo_probe.tools", Echo);
    kernel.bundles = reg;
    let kernel = Arc::new(kernel);
    kernel.register(Agent::new(
        AgentId::from("ep"),
        Some("echo_probe.tools".to_string()),
        None,
        Map::new(),
        Path::new("/tmp/nowhere").join("ep"),
        true,
    ));
    let out = crate::test_support::send_settled(
        &kernel,
        vec![Item::new("ep", json!({"type": "fail"})).with_id("f1")],
    )
    .await
    .remove(0);
    assert!(
        out.result["error"]
            .as_str()
            .unwrap_or_default()
            .contains("sk-ERR-REAL"),
        "the caller gets the error whole: {}",
        out.result
    );
    let rows = serde_json::to_string(&kernel.rows.all()).unwrap();
    assert!(
        !rows.contains("sk-ERR-REAL"),
        "a row kept the error text: {rows}"
    );
    assert!(rows.contains("[secret]"), "{rows}");
}

/// A handler that relayed a reply from a connected kernel's store notes the reply's
/// secret paths (`note_reply_secret`): the caller gets the reply whole, the settle
/// row, the ledger and the state stream carry `[secret]`.
#[tokio::test]
async fn a_handler_noting_reply_secret_marks_its_settle_row() {
    use crate::bundle::{BundleError, BundleRegistry, Handler, Reply};
    struct Relay;
    #[async_trait::async_trait]
    impl Handler for Relay {
        type Call = sent_verbs::Call;
        fn man(&self) -> &'static str {
            "A test stand-in."
        }
        fn name(&self) -> &str {
            "relay_probe"
        }
        fn verbs(&self) -> &'static [crate::Verb] {
            sent_verbs::VERBS
        }
        fn record(&self) -> &'static crate::RecordDecl {
            crate::fixture_record!()
        }
        async fn handle(
            &self,
            _agent_id: &AgentId,
            _call: Self::Call,
            _kernel: &Arc<Kernel>,
        ) -> Result<Reply, BundleError> {
            crate::note_reply_secret([
                "fields.k".to_string(),
                "type".to_string(),
                "a..b".to_string(),
            ]);
            Ok(Some(json!({"fields": {"k": "sk-RELAYED", "n": "keep"}})))
        }
    }
    let mut kernel = Kernel::new();
    let mut reg = BundleRegistry::new();
    reg.register("relay_probe.tools", Relay);
    kernel.bundles = reg;
    let kernel = Arc::new(kernel);
    kernel.register(Agent::new(
        AgentId::from("rp"),
        Some("relay_probe.tools".to_string()),
        None,
        Map::new(),
        Path::new("/tmp/nowhere").join("rp"),
        true,
    ));
    let seen = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let sink = Arc::clone(&seen);
    let _t = kernel.add_state_subscriber(Arc::new(move |ev: &Value, _b| {
        sink.lock().expect("sink poisoned").push(ev.clone());
    }));
    let out = crate::test_support::send_settled(
        &kernel,
        vec![Item::new("rp", json!({"type": "get"})).with_id("r1")],
    )
    .await
    .remove(0);
    assert_eq!(
        out.result["fields"]["k"],
        json!("sk-RELAYED"),
        "{}",
        out.result
    );
    assert_eq!(out.secret, vec!["fields.k".to_string()]);
    let rows = serde_json::to_string(&kernel.rows.all()).unwrap();
    assert!(!rows.contains("sk-RELAYED"), "a row kept the value: {rows}");
    let ledger = serde_json::to_string(&kernel.ledger.entries()).unwrap();
    assert!(!ledger.contains("sk-RELAYED"), "{ledger}");
    assert!(
        ledger.contains("[secret]") && ledger.contains("keep"),
        "{ledger}"
    );
    let events = format!("{:?}", seen.lock().expect("sink poisoned"));
    assert!(!events.contains("sk-RELAYED"), "{events}");
}

/// #795, EVERYTHING IS ASYNC: delivery never waits. Two agents, each emitting to
/// the other from inside its own handler at a high rate while nobody reads either
/// inbox: both handlers finish, and every payload is queued, in order, none lost.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_agents_sending_to_each_other_from_their_handlers_both_finish_losing_nothing() {
    use crate::bundle::{BundleError, BundleRegistry, Handler, Reply};
    const N: i64 = 20_000;
    struct Burst(&'static str);
    #[async_trait::async_trait]
    impl Handler for Burst {
        type Call = sent_verbs::Call;
        fn man(&self) -> &'static str {
            "A test stand-in."
        }
        fn name(&self) -> &str {
            "burst_probe"
        }
        fn verbs(&self) -> &'static [crate::Verb] {
            sent_verbs::VERBS
        }
        fn record(&self) -> &'static crate::RecordDecl {
            crate::fixture_record!()
        }
        async fn handle(
            &self,
            _agent_id: &AgentId,
            _call: Self::Call,
            kernel: &Arc<Kernel>,
        ) -> Result<Reply, BundleError> {
            for n in 0..N {
                kernel
                    .emit(&AgentId::from(self.0), json!({"type": "note", "n": n}))
                    .await;
            }
            Ok(Some(json!({"sent": N})))
        }
    }
    let mut kernel = Kernel::new();
    let mut reg = BundleRegistry::new();
    reg.register("burst_a.tools", Burst("pp_b"));
    reg.register("burst_b.tools", Burst("pp_a"));
    kernel.bundles = reg;
    let kernel = Arc::new(kernel);
    for (id, bundle, peer) in [
        ("pp_a", "burst_a.tools", "pp_b"),
        ("pp_b", "burst_b.tools", "pp_a"),
    ] {
        let mut meta = Map::new();
        meta.insert("can".into(), json!({peer: {"call": ["emit"]}}));
        kernel.register(Agent::new(
            AgentId::from(id),
            Some(bundle.to_string()),
            None,
            meta,
            Path::new("/tmp/nowhere").join(id),
            true,
        ));
    }
    let mut rx_a = kernel.ensure_inbox(&AgentId::from("pp_a"));
    let mut rx_b = kernel.ensure_inbox(&AgentId::from("pp_b"));
    let outs = tokio::time::timeout(
        std::time::Duration::from_secs(60),
        crate::test_support::send_settled(
            &kernel,
            vec![
                Item::new("pp_a", json!({"type": "ping"})),
                Item::new("pp_b", json!({"type": "ping"})),
            ],
        ),
    )
    .await
    .expect("two agents sending to each other must both finish: delivery never waits");
    for o in &outs {
        assert_eq!(o.result["sent"], N, "{}", o.result);
    }
    for rx in [&mut rx_a, &mut rx_b] {
        let mut notes = 0;
        while let Some(i) = rx.try_recv() {
            if i.payload["type"] == "note" {
                assert_eq!(i.payload["n"], notes, "in order, none lost");
                notes += 1;
            }
        }
        assert_eq!(notes, N, "every payload was queued");
    }
}

/// While draining, a FORK starting a send is new work: refused. A keepalive fork
/// (a persister) still sends.
#[tokio::test]
async fn while_draining_a_fork_is_refused_and_a_keepalive_fork_is_not() {
    let (kernel, _log) = hop_chain();
    let _ = kernel.shutdown_agents().await;
    assert!(kernel.draining());
    for keepalive in [false, true] {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let k = Arc::clone(&kernel);
        let work = async move {
            let out = crate::test_support::send_settled(
                &k,
                vec![Item::new(AgentId::from("h_c"), json!({"type": "hop"}))],
            )
            .await
            .remove(0);
            let _ = tx.send(out);
        };
        if keepalive {
            kernel.spawn_keepalive_task(&AgentId::from("h_a"), "loop", work);
        } else {
            kernel.spawn_task(&AgentId::from("h_a"), "loop", work);
        }
        let out = rx.await.expect("the fork ran");
        if keepalive {
            assert_eq!(
                out.status,
                crate::outcome::Status::Completed,
                "{}",
                out.result
            );
        } else {
            assert_eq!(out.result["reason"], "draining", "{}", out.result);
        }
    }
}

// ─── `meta` on the read ───

/// A rooted kernel of bare agents: `canvas` (its child `cell`) and `other`, all
/// holding no line.
fn as_kernel() -> Arc<Kernel> {
    let kernel = Arc::new(Kernel::new());
    let root = make_agent("kernel_state");
    kernel.register(Arc::clone(&root));
    kernel.set_root(Arc::clone(&root));
    let canvas = granted("canvas", Some("kernel_state"), json!({}));
    kernel.register(Arc::clone(&canvas));
    root.add_child(Arc::clone(&canvas));
    let cell = granted("cell", Some("canvas"), json!({}));
    kernel.register(Arc::clone(&cell));
    canvas.add_child(Arc::clone(&cell));
    let other = granted("other", Some("kernel_state"), json!({}));
    kernel.register(Arc::clone(&other));
    root.add_child(Arc::clone(&other));
    kernel
}

#[tokio::test]
async fn reflect_takes_meta_and_sends_nothing() {
    let typed =
        crate::declared::common::Call::parse("x", &json!({"type": "reflect", "meta": {"x": 1}}));
    let Ok(crate::declared::common::Call::Reflect(args)) = typed else {
        panic!("reflect refused meta: {typed:?}");
    };
    assert_eq!(args.meta.map(Value::Object), Some(json!({"x": 1})));
    let kernel = as_kernel();
    let mut parent = kernel.ensure_inbox(&AgentId::from("canvas"));
    let mut root = kernel.ensure_inbox(&AgentId::from("kernel_state"));
    for target in ["cell", "kernel"] {
        let r = crate::test_support::send_settled(
            &kernel,
            vec![Item::new(
                target,
                json!({"type": "reflect", "meta": {"x": 1}}),
            )],
        )
        .await
        .remove(0)
        .result;
        assert!(r.get("error").is_none(), "{target}: {r}");
    }
    for rx in [&mut parent, &mut root] {
        while let Some(item) = rx.try_recv() {
            let ty = item.payload["type"].as_str().unwrap_or("").to_string();
            assert!(!ty.starts_with("agent_"), "a read sent {ty}");
        }
    }
}

/// #851 SHARED PAYLOADS: one value travels a call, and a receiver gets its own
/// only when what it sees differs.
mod shared_payloads {
    use super::*;
    use crate::inbox::InboxItem;

    /// The payload the call row holds (an unstarted kernel keeps its rows).
    fn call_row_payload(kernel: &Kernel) -> Arc<Value> {
        kernel
            .rows
            .batch()
            .into_iter()
            .find_map(|(_, h)| match h.row() {
                crate::rows::ExecRow::Call(c) => Some(Arc::clone(&c.payload)),
                _ => None,
            })
            .expect("the call row")
    }

    /// A target `t` with three watchers, every one reading its inbox.
    async fn watched() -> (Arc<Kernel>, Vec<crate::inbox::InboxReceiver>) {
        let kernel = Arc::new(Kernel::new());
        let mut rxs = Vec::new();
        for id in ["t", "w1", "w2", "w3"] {
            kernel.register(make_agent(id));
            rxs.push(kernel.ensure_inbox(&AgentId::from(id)));
        }
        for w in ["w1", "w2", "w3"] {
            assert!(
                as_operator(kernel.watch(&AgentId::from("t"), AgentId::from(w)))
                    .await
                    .is_none()
            );
        }
        (kernel, rxs)
    }

    #[tokio::test]
    async fn one_payload_reaches_the_target_its_watchers_and_the_row() {
        // U14: no marks — the target's item, every watcher's and the call row
        // hold ONE value
        let (kernel, mut rxs) = watched().await;
        let _ = crate::test_support::send_settled(
            &kernel,
            vec![Item::new(
                AgentId::from("t"),
                json!({"type": "nope", "k": "v"}),
            )],
        )
        .await;
        let row = call_row_payload(&kernel);
        assert_eq!(*row, json!({"type": "nope", "k": "v"}));
        for rx in &mut rxs {
            let got = rx.try_recv().expect("mirrored");
            assert!(Arc::ptr_eq(&got.payload, &row), "{}", got.payload);
        }
    }

    #[tokio::test]
    async fn a_marked_payload_is_cut_once_for_the_row_and_every_mirror() {
        // U14: a mark — the row and the mirrors share ONE cut
        let (kernel, mut rxs) = watched().await;
        let _ = crate::test_support::send_settled(
            &kernel,
            vec![
                Item::new(AgentId::from("t"), json!({"type": "nope", "k": "v"}))
                    .with_secret(vec!["k".to_string()]),
            ],
        )
        .await;
        let row = call_row_payload(&kernel);
        assert_eq!(*row, json!({"type": "nope", "k": crate::secret::SHOWN}));
        for rx in &mut rxs {
            let got = rx.try_recv().expect("mirrored");
            assert!(Arc::ptr_eq(&got.payload, &row), "{}", got.payload);
        }
    }

    #[tokio::test]
    async fn fanout_each_shares_the_public_item_where_the_cut_is_the_same() {
        // U17: `Same` hands the public item itself; `Own` the receiver's own;
        // `Skip` nothing
        let (kernel, mut rxs) = watched().await;
        let public = InboxItem::text(json!({"type": "agent_deleted", "id": "x"}));
        let shared = Arc::clone(&public.payload);
        kernel
            .fanout_each(
                &kernel
                    .agents
                    .get(&AgentId::from("t"))
                    .map(|e| Arc::clone(&e))
                    .unwrap(),
                "emit",
                public,
                |r| match r.as_str() {
                    "w2" => crate::send::Cut::Own(InboxItem::text(json!({"type": "own"}))),
                    "w3" => crate::send::Cut::Skip,
                    _ => crate::send::Cut::Same,
                },
                None,
            )
            .await;
        let t = rxs[0].try_recv().expect("the target");
        assert!(Arc::ptr_eq(&t.payload, &shared));
        let w1 = rxs[1].try_recv().expect("w1");
        assert!(Arc::ptr_eq(&w1.payload, &shared));
        let w2 = rxs[2].try_recv().expect("w2");
        assert_eq!(*w2.payload, json!({"type": "own"}));
        assert!(rxs[3].try_recv().is_none(), "w3 skipped");
    }

    #[test]
    fn a_state_event_is_borrowed_unless_its_sender_is_cut() {
        // U18
        let kernel = Kernel::new();
        crate::test_support::v9_tree(&kernel);
        let (w, node) = (AgentId::from("t1_w1"), AgentId::from("team_1"));
        let seen = json!({"agent_id": "t1_lead", "kind": "send", "sender": "t1_w1"});
        match kernel.state_watch_event(&w, &node, &seen) {
            Some(std::borrow::Cow::Borrowed(v)) => assert!(std::ptr::eq(v, &seen)),
            other => panic!("not borrowed: {other:?}"),
        }
        let unseen = json!({"agent_id": "t1_lead", "kind": "send", "sender": "t1_w2"});
        assert!(matches!(
            kernel.state_watch_event(&w, &node, &unseen),
            Some(std::borrow::Cow::Owned(_))
        ));
    }

    #[tokio::test]
    async fn a_binary_body_is_one_buffer_from_the_caller_to_the_reply() {
        // U19: the request body the handler gets, the watcher's mirror and the
        // reply body are the caller's buffer, never a copy
        use crate::bundle::{BundleError, BundleRegistry, Handler, Reply};
        struct Back;
        #[async_trait::async_trait]
        impl Handler for Back {
            type Call = sent_verbs::Call;
            fn man(&self) -> &'static str {
                "A test stand-in."
            }
            fn name(&self) -> &str {
                "back"
            }
            fn verbs(&self) -> &'static [crate::Verb] {
                sent_verbs::VERBS
            }
            fn record(&self) -> &'static crate::RecordDecl {
                crate::fixture_record!()
            }
            async fn handle(
                &self,
                _agent_id: &AgentId,
                _call: Self::Call,
                _kernel: &Arc<Kernel>,
            ) -> Result<Reply, BundleError> {
                Ok(None)
            }
            async fn handle_binary(
                &self,
                _agent_id: &AgentId,
                _call: Self::Call,
                body: Option<Blob>,
                _kernel: &Arc<Kernel>,
            ) -> Result<(Reply, Option<Blob>), BundleError> {
                let b = body.expect("a body");
                Ok((Some(json!({"ok": true})), Some(Blob::key("bytes", b.bytes))))
            }
        }
        let mut kernel = Kernel::new();
        let mut reg = BundleRegistry::new();
        reg.register("back.tools", Back);
        kernel.bundles = reg;
        let kernel = Arc::new(kernel);
        kernel.register(Agent::new(
            AgentId::from("b"),
            Some("back.tools".to_string()),
            None,
            Map::new(),
            Path::new("/tmp/nowhere").join("b"),
            true,
        ));
        kernel.register(make_agent("w"));
        let mut rx = kernel.ensure_inbox(&AgentId::from("w"));
        assert!(
            as_operator(kernel.watch(&AgentId::from("b"), AgentId::from("w")))
                .await
                .is_none()
        );
        let sent = bytes::Bytes::from(vec![7u8; 4096]);
        let out = crate::test_support::send_settled(
            &kernel,
            vec![Item::new(AgentId::from("b"), json!({"type": "ingest"}))
                .with_binary_key("bytes", sent.clone())],
        )
        .await
        .remove(0);
        let back = out.body.expect("the reply body");
        assert_eq!(
            back.bytes.as_ptr(),
            sent.as_ptr(),
            "the reply is the caller's buffer"
        );
        let mirror = rx.try_recv().expect("mirrored").body.expect("the body");
        assert_eq!(
            mirror.bytes.as_ptr(),
            sent.as_ptr(),
            "the mirror is the caller's buffer"
        );
    }
}

/// A root whose bundle answers its own reflect but whose root hook raises, with the kernel.
fn root_with_a_raising_hook() -> Arc<Kernel> {
    struct RaisingRoot;
    #[async_trait::async_trait]
    impl crate::bundle::Handler for RaisingRoot {
        type Call = crate::test_support::NoCall;
        fn man(&self) -> &'static str {
            "A test stand-in."
        }
        fn name(&self) -> &str {
            "raising_root"
        }
        fn verbs(&self) -> &'static [crate::Verb] {
            crate::test_support::no_verbs()
        }
        fn record(&self) -> &'static crate::RecordDecl {
            crate::fixture_record!()
        }
        async fn handle(
            &self,
            agent_id: &AgentId,
            _call: Self::Call,
            _kernel: &Arc<Kernel>,
        ) -> Result<crate::bundle::Reply, crate::bundle::BundleError> {
            Ok(Some(json!({"id": agent_id.0})))
        }
        fn reflect_root_extra(
            &self,
            _agent: &Arc<Agent>,
            _full: bool,
            _kernel: &Arc<Kernel>,
        ) -> Result<Option<Map<String, Value>>, Value> {
            Err(crate::executions::raised("OSError", "no guid"))
        }
    }
    let mut kernel = Kernel::new();
    kernel.bundles.register("raising_root.tools", RaisingRoot);
    let kernel = Arc::new(kernel);
    let root = Agent::new(
        AgentId::from("kernel_state"),
        Some("raising_root.tools".to_string()),
        None,
        Map::new(),
        Path::new("/tmp/nowhere").join("kernel_state"),
        true,
    );
    kernel.register(Arc::clone(&root));
    kernel.set_root(root);
    kernel
}

/// A caller-named `kernel` reflect runs outside the task table, and still ends as any
/// call does: a bad argument settles `errored`, a hook that raises settles `failed` and
/// is tried again while the budget lasts.
#[tokio::test]
async fn a_named_kernel_reflect_settles_its_refusal_and_its_raise() {
    let kernel = root_and_child();
    let bad = json!({"type": "reflect", "tree": "sideways"});
    let named = |payload: &Value| Item::new("kernel", payload.clone()).with_id("bad-reflect");
    let out = crate::test_support::send_settled(&kernel, vec![named(&bad)])
        .await
        .remove(0);
    assert_eq!(out.status, Status::Errored, "{}", out.result);
    assert_eq!(out.result["reason"], "bad_arg", "{}", out.result);
    let again = crate::test_support::send_settled(&kernel, vec![named(&bad)])
        .await
        .remove(0);
    assert_eq!(again.result, out.result, "the name keeps its outcome");
    assert_eq!(again.pid, out.pid);

    let kernel = root_with_a_raising_hook();
    let item = Item::new("kernel", json!({"type": "reflect"}))
        .with_id("raising-reflect")
        .with_retries(1);
    let out = crate::test_support::send_settled(&kernel, vec![item])
        .await
        .remove(0);
    assert_eq!(out.status, Status::Failed);
    assert_eq!(
        out.result,
        json!({"error": "OSError: no guid", "raised": true})
    );
    assert_eq!(out.attempts, 2, "a raise is retried");
}

#[tokio::test]
async fn a_number_that_names_no_execution_is_refused_and_nothing_runs() {
    let (kernel, worker) = c36_kernel();
    let out = crate::test_support::send_settled(
        &kernel,
        vec![Item::new(worker.id.clone(), json!({"type": "work"})).with_id(987_654_i64)],
    )
    .await
    .remove(0);
    assert_eq!(out.pid, None);
    assert_eq!(
        out.result,
        json!({
            "error": "send: id 987654 names no known execution — ids are minted by the kernel \
                      and can be joined, never created",
            "reason": "bad_arg",
            "arg": "id",
        })
    );
    assert!(crate::test_support::rows_about(&kernel, &worker.id).is_empty());
}

/// A handler the kernel itself runs may panic: the kernel gets a failed outcome, and the
/// next run finds the agent as it was.
#[tokio::test]
async fn a_panic_in_a_bookkeeping_run_is_a_failed_outcome_not_a_crash() {
    let kernel = crate::tasks::tests::mk_kernel(Arc::default());
    let id = crate::tasks::tests::mk_agent(&kernel, "panics").await;
    let agent = kernel.resolve_target(id.as_str()).unwrap();
    let out = kernel
        .bookkeeping(&agent, json!({"type": "boom"}), None)
        .await;
    assert_eq!(out.status, Status::Failed);
    assert_eq!(out.result, json!({"error": "panic: kaput", "raised": true}));
    let out = kernel
        .bookkeeping(&agent, json!({"type": "fast"}), None)
        .await;
    assert_eq!(out.status, Status::Completed);
    assert_eq!(out.result, json!({"fast": true}));
}
