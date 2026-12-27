//! THE CALLS WITH NO REPLY YET (#1327): a `done` status carries `detail.calls_out`, how many
//! calls of the agent's answers, whose reply comes back to it, have no reply yet. The pass's
//! own `done` is said before its calls go out, so the `done` is said again once they are out,
//! and again wherever the count falls with no pass to say it: a reply that wakes nothing, a
//! clear, a new incarnation. A reply that wakes a pass, a call past its deadline and a
//! stopped pass each end in a status of their own, which says the count that holds then.

use super::*;

const DONE: &str = r#"{"name":"done","arguments":{}}"#;
const ACKER: &str = "acker";

fantastic_kernel::stand_in_verbs!(acker_verbs { SendV "send" { text: Option<String>, client_id: Option<String>, ms: Option<i64>, msg: Option<i64>, stream_id: Option<String> } });

/// A NON-AI agent whose `send` acks after `ms`, with the ack of a stored message: a reply
/// that wakes no pass of its sender.
struct Acker;

#[async_trait]
impl fantastic_kernel::bundle::Handler for Acker {
    type Call = acker_verbs::Call;
    fn man(&self) -> &'static str {
        "A slow acking test stand-in."
    }
    fn name(&self) -> &str {
        "acker"
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        acker_verbs::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        _kernel: &Arc<Kernel>,
    ) -> Result<fantastic_kernel::bundle::Reply, fantastic_kernel::bundle::BundleError> {
        Ok(Some(match call {
            acker_verbs::Call::SendV(a) => {
                tokio::time::sleep(Duration::from_millis(a.ms.unwrap_or(300) as u64)).await;
                json!({"accepted": true})
            }
            acker_verbs::Call::Reflect(_) => json!({"id": agent_id.as_str(), "sentence": "acks"}),
        }))
    }
}

/// The mock AI, the slow `sleeper` and the slow `acker`, both callable by it.
async fn with_slow(tmp: &TempDir, tag: &str) -> (Arc<Kernel>, AgentId) {
    let kernel = base_kernel(tmp, |k| {
        k.bundles.register("sleeper.tools", Sleeper);
        k.bundles.register("acker.tools", Acker);
    })
    .await;
    let backend_id = id_for(tmp, tag);
    let file_id = format!("ff_{backend_id}");
    add_file_bridge(&kernel, &file_id, &tmp.path().join(".fantastic")).await;
    let backend = add_backend(&kernel, &backend_id, &file_id).await;
    for (module, id) in [("sleeper.tools", "sleeper"), ("acker.tools", ACKER)] {
        let _ = op(
            &kernel,
            &AgentId::from("kernel_state"),
            json!({"type": "create_agent", "parent_id": "kernel", "handler_module": module, "id": id}),
        )
        .await;
    }
    let r = op(
        &kernel,
        &AgentId::from("kernel_state"),
        json!({
            "type": "update_agent",
            "id": backend.as_str(),
            "can": {"$parent": {"call": ["*"]}, file_id: {"call": ["*"]}, "cli": {"call": ["*"]}, MEMORY: {"call": ["*"]}, "sleeper": {"call": ["*"]}, ACKER: {"call": ["*"]}},
        }),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
    (kernel, backend)
}

/// One operator call to `target`, its reply.
async fn op(kernel: &Arc<Kernel>, target: &AgentId, payload: Value) -> Value {
    fantastic_kernel::test_support::send_settled(kernel, vec![Item::new(target.clone(), payload)])
        .await
        .remove(0)
        .result
}

/// A call to `target` that answers after `ms`, its reply coming back to the caller.
fn slow(target: &str, ms: i64) -> String {
    call_envelope(
        target,
        json!({"type": "send", "text": "nap", "ms": ms}),
        Some("self"),
    )
}

/// Every status of `rx` that ends a pass, as `reason:calls_out`, in order.
fn ends(rx: &mut fantastic_kernel::inbox::InboxReceiver) -> Vec<String> {
    let mut out = Vec::new();
    while let Some(v) = rx.try_recv() {
        let p = v.into_payload();
        if p["type"] == json!("status") && p["phase"] == json!("done") {
            out.push(format!(
                "{}:{}",
                p["detail"]["reason"].as_str().unwrap_or("-"),
                p["detail"]["calls_out"]
            ));
        }
    }
    out
}

/// The count the agent holds now.
fn out_now(kernel: &Kernel, agent: &AgentId) -> usize {
    let st = crate::state::state_for(kernel, agent);
    let life = st.life.lock().unwrap();
    crate::life::calls_out_of(&life)
}

/// The agent's first pass ended and its `done` said one call out.
async fn until_one_out(kernel: &Arc<Kernel>, agent: &AgentId) {
    op(
        kernel,
        agent,
        json!({"type": "send", "client_id": "cli", "text": "call it"}),
    )
    .await;
    let st = crate::state::state_for(kernel, agent);
    let said = || {
        let life = st.life.lock().unwrap();
        !life.running && life.calls_said.as_ref().map(|s| s.0) == Some(1)
    };
    let wait = async {
        while !said() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), wait)
        .await
        .expect("the done never said one call out");
}

/// A slow call: the pass's `done` says none (its calls have not gone out), the `done` said
/// again says one, and the pass its reply wakes ends with none.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_done_says_the_call_that_is_out_and_the_pass_its_reply_wakes_says_none() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = with_slow(&tmp, "co_slow").await;
    let s = script(
        &backend,
        vec![pass(slow("sleeper", 300)), pass(DONE)],
        Duration::ZERO,
    );
    let mut rx = kernel.ensure_inbox(&backend);
    until_one_out(&kernel, &backend).await;
    assert_eq!(out_now(&kernel, &backend), 1);
    assert_eq!(s.passes_served(), 1, "the reply is not back yet");
    assert!(settle(&kernel).await, "the agent never went quiet");
    assert_eq!(s.passes_served(), 2);
    assert_eq!(ends(&mut rx), ["ok:0", "ok:1", "ok:0"]);
    assert_eq!(out_now(&kernel, &backend), 0);
}

/// Two calls, one fast: each is counted until its own reply, and the count ends at none.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_call_is_counted_until_its_own_reply() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = with_slow(&tmp, "co_two").await;
    let fast = call_envelope("kernel_state", json!({"type": "list_agents"}), Some("self"));
    let _s = script(
        &backend,
        vec![
            pass(format!("{fast}\n{}", slow("sleeper", 400))),
            pass(DONE),
            pass(DONE),
        ],
        Duration::ZERO,
    );
    let mut rx = kernel.ensure_inbox(&backend);
    op(
        &kernel,
        &backend,
        json!({"type": "send", "client_id": "cli", "text": "call both"}),
    )
    .await;
    assert!(settle(&kernel).await, "the agent never went quiet");
    let said = ends(&mut rx);
    assert!(
        said.iter().all(|e| ["ok:0", "ok:1", "ok:2"].contains(&e.as_str())),
        "{said:?}"
    );
    // the fast call's reply woke a pass while the slow one was out: its `done` says one
    assert!(said.iter().any(|e| e == "ok:1"), "{said:?}");
    assert_eq!(said.last().map(String::as_str), Some("ok:0"), "{said:?}");
    assert_eq!(out_now(&kernel, &backend), 0);
}

/// A call past its deadline: its dead letter is its reply, and the pass it wakes says none.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_call_past_its_deadline_is_out_no_more() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = with_slow(&tmp, "co_dead").await;
    set_root_timeout(&kernel, json!(0.3));
    let s = script(
        &backend,
        vec![pass(slow("sleeper", 1500)), pass(DONE)],
        Duration::ZERO,
    );
    let mut rx = kernel.ensure_inbox(&backend);
    until_one_out(&kernel, &backend).await;
    assert!(until_passes(&s, 2).await, "the dead letter woke no pass");
    assert!(settle(&kernel).await, "the agent never went quiet");
    assert!(s.request(1).contains("dead letter"), "{}", s.request(1));
    assert_eq!(ends(&mut rx), ["ok:0", "ok:1", "ok:0"]);
    assert_eq!(out_now(&kernel, &backend), 0);
}

/// A reply that wakes no pass (the ack of a stored message): the `done` is said again with
/// none out, and no pass ran.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reply_that_wakes_no_pass_says_the_done_again() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = with_slow(&tmp, "co_ack").await;
    let s = script(&backend, vec![pass(slow(ACKER, 300)), pass(DONE)], Duration::ZERO);
    let mut rx = kernel.ensure_inbox(&backend);
    until_one_out(&kernel, &backend).await;
    assert!(settle(&kernel).await, "the agent never went quiet");
    assert_eq!(s.passes_served(), 1, "an ack woke a pass");
    assert_eq!(ends(&mut rx), ["ok:0", "ok:1", "ok:0"]);
    assert_eq!(out_now(&kernel, &backend), 0);
}

/// A `stop` of a pass that runs while an earlier call is out: its status says none, and the
/// reply that comes after it takes nothing from the count.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_ends_the_calls_that_are_out() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = with_slow(&tmp, "co_stop").await;
    let s = script(
        &backend,
        vec![pass(slow("sleeper", 600)), vec![ScriptEvent::Hang], pass(DONE)],
        Duration::ZERO,
    );
    let mut rx = kernel.ensure_inbox(&backend);
    until_one_out(&kernel, &backend).await;
    op(
        &kernel,
        &backend,
        json!({"type": "send", "client_id": "cli", "text": "two"}),
    )
    .await;
    assert!(until_passes(&s, 2).await, "the second pass never started");
    let r = op(&kernel, &backend, json!({"type": "stop"})).await;
    assert_eq!(r["stopped"], json!(true), "{r}");
    assert_eq!(out_now(&kernel, &backend), 0);
    assert!(settle(&kernel).await, "the agent never went quiet");
    assert_eq!(s.passes_served(), 2, "the stopped work's reply woke a pass");
    assert_eq!(ends(&mut rx), ["ok:0", "ok:1", "cancelled:0"]);
    assert_eq!(out_now(&kernel, &backend), 0, "the late reply took one more");
}

/// A clear while a call is out: the call is the old thread's, and the `done` is said again
/// with none.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_clear_ends_the_calls_that_are_out() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = with_slow(&tmp, "co_clear").await;
    let s = script(
        &backend,
        vec![pass(slow("sleeper", 600)), pass(DONE)],
        Duration::ZERO,
    );
    let mut rx = kernel.ensure_inbox(&backend);
    until_one_out(&kernel, &backend).await;
    let r = op(
        &kernel,
        &backend,
        json!({"type": "context_clear", "why": "next task"}),
    )
    .await;
    assert!(r.get("cleared").is_some(), "{r}");
    assert_eq!(ends(&mut rx), ["ok:0", "ok:1", "ok:0"]);
    assert!(settle(&kernel).await, "the agent never went quiet");
    assert_eq!(s.passes_served(), 1, "the old thread's reply woke a pass");
    assert_eq!(ends(&mut rx), Vec::<String>::new());
    assert_eq!(out_now(&kernel, &backend), 0);
}

/// A new incarnation while a call is out: the call is the previous one's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_incarnation_ends_the_calls_that_are_out() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = with_slow(&tmp, "co_boot").await;
    let s = script(
        &backend,
        vec![pass(slow("sleeper", 600)), pass(DONE)],
        Duration::ZERO,
    );
    let mut rx = kernel.ensure_inbox(&backend);
    until_one_out(&kernel, &backend).await;
    let _ = op(&kernel, &backend, json!({"type": "boot"})).await;
    assert_eq!(ends(&mut rx), ["ok:0", "ok:1", "ok:0"]);
    assert!(settle(&kernel).await, "the agent never went quiet");
    assert_eq!(s.passes_served(), 1, "the previous incarnation's reply woke a pass");
    assert_eq!(out_now(&kernel, &backend), 0);
}

/// A way back (a `context_fold` from an earlier message, #1355) ends no call: the call stays
/// out, its reply wakes the agent as before, and that pass says none.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_way_back_keeps_the_call_out_until_its_reply() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = with_slow(&tmp, "co_back").await;
    let s = script(
        &backend,
        vec![pass(slow("sleeper", 600)), pass(DONE)],
        Duration::ZERO,
    );
    let mut rx = kernel.ensure_inbox(&backend);
    until_one_out(&kernel, &backend).await;
    let rows = history_of(&kernel, &backend).await.expect("the history reads");
    let from = rows
        .iter()
        .find(|r| r["role"] == "user")
        .and_then(|r| r["id"].as_i64())
        .expect("the message");
    let r = op(
        &kernel,
        &backend,
        json!({"type": "context_fold", "from": from, "summary": "went back"}),
    )
    .await;
    assert!(r.get("folded").is_some(), "{r}");
    assert_eq!(out_now(&kernel, &backend), 1);
    assert!(settle(&kernel).await, "the agent never went quiet");
    assert_eq!(s.passes_served(), 2, "the reply woke no pass");
    assert_eq!(ends(&mut rx), ["ok:0", "ok:1", "ok:0"]);
}
