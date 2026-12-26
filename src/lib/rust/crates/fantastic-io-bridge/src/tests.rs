//! Unit tests of the inbound half: the transport's hand-in ([`crate::inbound`]) and what
//! the leg does with it ([`crate::leg`]), on a kernel holding one leg and one plain agent.

use crate::{inbound, leg};
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::test_support::{adopt, as_agent, grant, register, send_settled, unknown_to};
use fantastic_kernel::{Agent, AgentId, Blob, Item, Kernel, Outcome, Status, Step, TaskId};
use serde_json::{json, Map, Value};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

/// What a handler of the kernel answers, boxed.
type Handled<'a, T> = Pin<Box<dyn Future<Output = Result<T, BundleError>> + Send + 'a>>;

/// A wire leg: the four inbound verbs, served as `web_ws` serves them.
struct Leg;

mod leg_verbs {
    pub use crate::leg::{InboundCall, InboundEmit, InboundStateSubscribe, InboundWatch};
    fantastic_kernel::verbs! {
        texts: fantastic_kernel::test_support::NO_TEXTS;
        "inbound_call" => InboundCall,
        "inbound_emit" => InboundEmit,
        "inbound_watch" => InboundWatch,
        "inbound_state_subscribe" => InboundStateSubscribe,
    }
}

impl Handler for Leg {
    type Call = leg_verbs::Call;
    fn name(&self) -> &str {
        "leg.tools"
    }
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        leg_verbs::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    fn handle<'a, 'b, 'c, 'r>(
        &'a self,
        id: &'b AgentId,
        call: Self::Call,
        kernel: &'c Arc<Kernel>,
    ) -> Handled<'r, Reply>
    where
        'a: 'r,
        'b: 'r,
        'c: 'r,
    {
        Box::pin(async move { Ok(self.handle_binary(id, call, None, kernel).await?.0) })
    }
    fn handle_binary<'a, 'b, 'c, 'r>(
        &'a self,
        id: &'b AgentId,
        call: Self::Call,
        body: Option<Blob>,
        kernel: &'c Arc<Kernel>,
    ) -> Handled<'r, (Reply, Option<Blob>)>
    where
        'a: 'r,
        'b: 'r,
        'c: 'r,
    {
        Box::pin(async move {
            Ok(match call {
                leg_verbs::Call::Reflect(_) => (Some(json!({"id": id.0})), None),
                leg_verbs::Call::InboundCall(a) => match leg::call(a, body, kernel).await {
                    Some((v, b)) => (Some(v), b),
                    None => (Some(Value::Null), None),
                },
                leg_verbs::Call::InboundEmit(a) => (Some(leg::emit(a, body, kernel).await), None),
                leg_verbs::Call::InboundWatch(a) => (Some(leg::watch(a, kernel).await), None),
                leg_verbs::Call::InboundStateSubscribe(a) => {
                    (Some(leg::state_subscribe(a, id, kernel)), None)
                }
            })
        })
    }
}

/// The far agent: keeps who called it, with what and which body.
#[derive(Clone, Default)]
struct Far(Arc<Mutex<Vec<Value>>>);

fantastic_kernel::stand_in_verbs!(far_verbs {
    Take "take" { n: Option<i64>, key: Option<String>, chunk: Option<serde_json::Value> },
    Refuse "refuse" {}
});

impl Handler for Far {
    type Call = far_verbs::Call;
    fn name(&self) -> &str {
        "far.tools"
    }
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        far_verbs::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    fn handle<'a, 'b, 'c, 'r>(
        &'a self,
        id: &'b AgentId,
        call: Self::Call,
        kernel: &'c Arc<Kernel>,
    ) -> Handled<'r, Reply>
    where
        'a: 'r,
        'b: 'r,
        'c: 'r,
    {
        Box::pin(async move { Ok(self.handle_binary(id, call, None, kernel).await?.0) })
    }
    fn handle_binary<'a, 'b, 'c, 'r>(
        &'a self,
        _id: &'b AgentId,
        call: Self::Call,
        body: Option<Blob>,
        _kernel: &'c Arc<Kernel>,
    ) -> Handled<'r, (Reply, Option<Blob>)>
    where
        'a: 'r,
        'b: 'r,
        'c: 'r,
    {
        Box::pin(async move {
            self.0.lock().unwrap().push(json!({
                "by": fantastic_kernel::current_sender().map(|a| a.0),
                "payload": call.payload(),
                "path": body.as_ref().map(|b| fantastic_bundle::path::steps_value(&b.path)),
                "bytes": body.as_ref().map(|b| b.bytes.to_vec()),
            }));
            Ok(match call {
                far_verbs::Call::Refuse(_) => {
                    (Some(json!({"error": "not today", "reason": "limit"})), None)
                }
                far_verbs::Call::Take(a) => {
                    fantastic_kernel::note_reply_secret(["key".to_string()]);
                    (
                        Some(json!({"key": a.key, "back": null})),
                        body.map(|b| Blob::key("back", b.bytes)),
                    )
                }
                far_verbs::Call::Reflect(_) => (Some(json!({})), None),
            })
        })
    }
}

fn agent(id: &str, module: &str, parent: Option<&str>) -> Arc<Agent> {
    Agent::new(
        AgentId::from(id),
        Some(module.into()),
        parent.map(AgentId::from),
        Map::new(),
        std::path::PathBuf::new(),
        false,
    )
}

/// A kernel holding the leg `leg` and the plain agent `far`, and what `far` got. The leg
/// holds nothing on `far` yet.
fn kernel() -> (Arc<Kernel>, Far) {
    let far = Far::default();
    let mut k = Kernel::new();
    k.bundles.register("leg.tools", Leg);
    k.bundles.register("far.tools", far.clone());
    let kernel = Arc::new(k);
    let root = agent("kernel", "root.tools", None);
    register(&kernel, Arc::clone(&root));
    kernel.set_root(root);
    adopt(&kernel, agent("leg", "leg.tools", Some("kernel")));
    adopt(&kernel, agent("far", "far.tools", Some("kernel")));
    (kernel, far)
}

/// The transport's hand-in of `payload`: the ack, and the settle its continuation got
/// (`None` when it was dropped without running).
async fn hand_in(
    kernel: &Arc<Kernel>,
    payload: Value,
    body: Option<Blob>,
) -> (Outcome, Option<Outcome>) {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let leg = AgentId::from("leg");
    let ack = fantastic_kernel::send::as_operator(inbound::hand_in(
        kernel,
        &leg,
        payload,
        body,
        move |out| async move {
            let _ = tx.send(out);
        },
    ))
    .await;
    (ack, rx.await.ok())
}

/// One verb of the leg, asked by the operator.
async fn ask(kernel: &Arc<Kernel>, payload: Value) -> Value {
    send_settled(kernel, vec![Item::new("leg", payload)])
        .await
        .remove(0)
        .result
}

/// An admitted call frame is acked at once and settles with the onward call's own reply,
/// made AS THE LEG; the raw body crosses at its slot both ways.
#[tokio::test]
async fn a_handed_in_call_is_the_legs_own_and_settles_with_its_reply() {
    let (kernel, far) = kernel();
    grant(&kernel, "leg", "far", json!({"call": ["take"]}));
    let body = Blob::new(
        ["item", "payload", "chunk"].map(Step::from).to_vec(),
        b"\x00raw\xff".to_vec(),
    );
    let (ack, out) = hand_in(
        &kernel,
        json!({"type": "inbound_call",
               "item": {"target": "far", "payload": {"type": "take", "n": 1, "chunk": null}}}),
        Some(body),
    )
    .await;
    let shown = inbound::ack_value(&ack);
    assert_eq!(
        shown,
        json!({"pid": ack.pid.expect("a pid").get(), "status": "accepted"})
    );
    assert!(inbound::is_ack(&shown));
    let out = out.expect("the settle reached the continuation");
    assert_eq!(out.pid, ack.pid, "the settle is the leg's execution");
    assert_eq!(out.status, Status::Completed);
    assert_eq!(out.result, json!({"key": null, "back": null}));
    assert_eq!(out.body, Some(Blob::key("back", b"\x00raw\xff".to_vec())));
    assert_eq!(
        *far.0.lock().unwrap(),
        [json!({"by": "leg", "payload": {"type": "take", "n": 1},
                "path": ["chunk"], "bytes": b"\x00raw\xff"})],
        "one call, the leg's, the body at its slot of the onward payload"
    );
}

/// A refusal is the answer as it came: one the far agent gives settles `errored`, one the
/// kernel gives at launch (the leg holds nothing there) runs nothing.
#[tokio::test]
async fn an_onward_refusal_is_the_legs_answer_unchanged() {
    let (kernel, far) = kernel();
    let call = |verb: &str| json!({"type": "inbound_call", "item": {"target": "far", "payload": {"type": verb}}});
    let (ack, out) = hand_in(&kernel, call("refuse"), None).await;
    assert_eq!(ack.status, Status::Accepted, "the leg's own call launched");
    let out = out.expect("a settle");
    assert_eq!(out.status, Status::Errored);
    assert_eq!(out.result, unknown_to(&kernel, "leg", "far"));
    assert!(far.0.lock().unwrap().is_empty(), "nothing ran");

    grant(&kernel, "leg", "far", json!({"call": ["refuse"]}));
    let out = hand_in(&kernel, call("refuse"), None).await.1.unwrap();
    assert_eq!(out.status, Status::Errored);
    assert_eq!(out.result, json!({"error": "not today", "reason": "limit"}));
    assert_eq!(far.0.lock().unwrap().len(), 1);
}

/// An `inbound_call` of another shape is refused before anything is sent: no execution,
/// no settle, nothing at the far agent.
#[tokio::test]
async fn a_hand_in_of_another_shape_is_refused_before_anything_is_sent() {
    let (kernel, far) = kernel();
    grant(&kernel, "leg", "far", json!({"call": ["*"]}));
    for (item, why) in [
        (json!({"target": "far"}), "missing field `payload`"),
        (
            json!({"payload": {"type": "take"}}),
            "missing field `target`",
        ),
        (
            json!({"target": "far", "payload": {"type": "take"}, "secret": "key"}),
            "invalid type: string",
        ),
    ] {
        let (ack, out) =
            hand_in(&kernel, json!({"type": "inbound_call", "item": item}), None).await;
        assert_eq!(ack.pid, None, "{item}");
        assert!(out.is_none(), "{item}: the continuation never runs");
        let shown = inbound::ack_value(&ack);
        assert_eq!(shown, ack.result, "a refusal is shown as it is");
        assert!(!inbound::is_ack(&shown), "{shown}");
        assert_eq!(shown["reason"], "bad_arg", "{shown}");
        let error = shown["error"].as_str().unwrap();
        assert!(
            error.contains("inbound_call") && error.contains(why),
            "{error}"
        );
    }
    assert!(far.0.lock().unwrap().is_empty());
    let leg = AgentId::from("leg");
    assert!(
        fantastic_kernel::test_support::rows_about(&kernel, &leg).is_empty(),
        "no call to the leg was recorded"
    );
}

/// The values a call marks secret, and those its reply marks, are `[secret]` in every row
/// of the leg and of the far agent; both ends still get them whole. A call that came as
/// its JSON text is read first, so its marks hold too.
#[tokio::test]
async fn marked_values_stay_out_of_every_row() {
    for as_text in [false, true] {
        let (kernel, far) = kernel();
        grant(&kernel, "leg", "far", json!({"call": ["take"]}));
        let mut call = json!({"type": "take", "key": "hunter2", "n": 7});
        if as_text {
            call = json!(call.to_string());
        }
        let (_, out) = hand_in(
            &kernel,
            json!({"type": "inbound_call",
                   "item": {"target": "far", "payload": call, "secret": ["key"]}}),
            None,
        )
        .await;
        assert_eq!(
            out.expect("a settle").result["key"],
            "hunter2",
            "the caller gets the reply whole"
        );
        assert_eq!(far.0.lock().unwrap()[0]["payload"]["key"], "hunter2");
        for id in ["leg", "far"] {
            let rows = fantastic_kernel::test_support::rows_about(&kernel, &AgentId::from(id));
            let text = serde_json::to_string(&rows).unwrap();
            assert!(text.contains("[secret]"), "{id}: {text}");
            assert!(!text.contains("hunter2"), "{id}: {text}");
        }
    }
}

/// The item's `id` names the onward execution: handed in twice, the far agent runs once
/// and both hand-ins get its answer.
#[tokio::test]
async fn the_same_item_id_twice_is_one_onward_call() {
    let (kernel, far) = kernel();
    grant(&kernel, "leg", "far", json!({"call": ["take"]}));
    let frame = json!({"type": "inbound_call",
        "item": {"target": "far", "id": "frame-1", "payload": {"type": "take", "key": "k"}}});
    for _ in 0..2 {
        let out = hand_in(&kernel, frame.clone(), None).await.1.unwrap();
        assert_eq!(out.status, Status::Completed, "{:?}", out.result);
        assert_eq!(out.result["key"], "k");
    }
    assert_eq!(far.0.lock().unwrap().len(), 1);
}

/// A call made where no execution can defer its settle is refused there, and nothing goes
/// onward.
#[tokio::test]
async fn a_call_outside_a_dispatch_is_refused_and_sends_nothing() {
    let (kernel, far) = kernel();
    grant(&kernel, "leg", "far", json!({"call": ["take"]}));
    let item = leg::OnwardCall {
        target: "far".into(),
        payload: json!({"type": "take"}),
        id: None,
        secret: None,
    };
    let (refused, body) = as_agent("leg", leg::call(leg::InboundCall { item }, None, &kernel))
        .await
        .expect("answered now");
    assert_eq!(refused["reason"], "bad_arg", "{refused}");
    assert!(refused["error"].is_string(), "{refused}");
    assert_eq!(body, None);
    assert!(far.0.lock().unwrap().is_empty());
}

/// An emit goes out as the leg: dropped without its line, delivered with it, the raw body
/// at its slot of the event.
#[tokio::test]
async fn an_emit_is_the_legs_and_carries_its_body() {
    let (kernel, _far) = kernel();
    let mut inbox = kernel.ensure_inbox(&AgentId::from("far"));
    let emit = |n: i64| {
        json!({"type": "inbound_emit", "target": "far",
               "payload": {"type": "note", "n": n, "data": null}})
    };
    assert_eq!(
        hand_in(&kernel, emit(1), None).await.1.unwrap().result,
        Value::Null
    );
    assert!(inbox.try_recv().is_none(), "no line, no event");

    grant(&kernel, "leg", "far", json!({"call": ["emit"]}));
    let body = Blob::new(
        ["payload", "data"].map(Step::from).to_vec(),
        b"\x01\x02".to_vec(),
    );
    hand_in(&kernel, emit(2), Some(body)).await;
    let got = inbox.try_recv().expect("the event");
    assert_eq!(*got.payload, json!({"type": "note", "n": 2, "data": null}));
    assert_eq!(got.body, Some(Blob::key("data", b"\x01\x02".to_vec())));

    hand_in(&kernel, emit(3), None).await;
    let got = inbox.try_recv().expect("the event");
    assert_eq!(got.payload["n"], 3);
    assert_eq!(got.body, None);
}

/// A watch goes by the leg's line on the source, then needs a reader; a refused one
/// registers nothing, a granted one mirrors the source's traffic.
#[tokio::test]
async fn a_watch_is_gated_as_the_leg_and_needs_a_reader() {
    let (kernel, _far) = kernel();
    let far = AgentId::from("far");
    let watch = json!({"type": "inbound_watch", "src": "far", "reader": "page"});
    assert_eq!(
        ask(&kernel, watch.clone()).await,
        unknown_to(&kernel, "leg", "far")
    );
    grant(&kernel, "leg", "far", json!({"call": ["watch"]}));
    let r = ask(&kernel, watch.clone()).await;
    assert_eq!(r["reason"], "no_consumer", "{r}");
    assert_eq!((&r["watcher"], &r["src"]), (&json!("page"), &json!("far")));
    assert!(!kernel.has_watchers(&far).await, "nothing was registered");

    let mut page = kernel.ensure_inbox(&AgentId::from("page"));
    assert_eq!(ask(&kernel, watch).await, json!({"watching": "far"}));
    fantastic_kernel::send::as_operator(kernel.emit(&far, json!({"type": "ping"}))).await;
    assert_eq!(
        *page.try_recv().expect("the mirrored event").payload,
        json!({"type": "ping"})
    );
}

/// The state stream of a node is open to the leg by its `watch` line there, and a node
/// that is no agent answers as one it may not see.
#[tokio::test]
async fn a_state_subscription_goes_by_the_legs_watch_line() {
    let (kernel, _far) = kernel();
    let ask_for = |node: &str| json!({"type": "inbound_state_subscribe", "node": node});
    for node in ["far", "nobody"] {
        assert_eq!(
            ask(&kernel, ask_for(node)).await,
            unknown_to(&kernel, "leg", node)
        );
    }
    grant(&kernel, "leg", "far", json!({"call": ["watch"]}));
    assert_eq!(
        ask(&kernel, ask_for("far")).await,
        json!({"subscribed": true})
    );
}

/// Only an accepted call's answer is an ack: a settled result, a refusal that carries the
/// word, and anything that is no object are not.
#[test]
fn only_an_accepted_call_reads_as_an_ack() {
    assert!(inbound::is_ack(&json!({"pid": 4, "status": "accepted"})));
    for other in [
        json!({"pid": 4, "status": "completed"}),
        json!({"status": "accepted", "error": "no"}),
        json!({"pid": 4}),
        json!("accepted"),
        Value::Null,
    ] {
        assert!(!inbound::is_ack(&other), "{other}");
    }
}

/// The settle a client is told names its call as the client did and carries the status
/// and the result as they are.
#[test]
fn a_settle_names_its_call_and_keeps_the_result() {
    let out = Outcome::new(
        Some(TaskId(9)),
        Status::Errored,
        json!({"error": "no", "reason": "limit"}),
    );
    for re in [json!("frame-1"), json!(9)] {
        assert_eq!(
            inbound::settle_payload(re.clone(), &out),
            json!({"type": "settle", "re": re, "status": "errored",
                   "data": {"error": "no", "reason": "limit"}})
        );
    }
}
