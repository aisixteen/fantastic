//! Pause / resume (#219): a paused agent holds its messages in its memory store
//! and runs none; resume writes a resumed row, then runs the held ones in order.
//! Self-contained: `tests.rs`'s harness is private to that module.
//!
//! The agent may serve other passes too (a context recall after boot), so each
//! assertion finds the request that CONTAINS the held text, not a fixed pass index.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use crate::agent_loop::BackendConfig;
use crate::provider::{Provider, ProviderError, ProviderEvent, ProviderStream};
use crate::tests_decl::chat_decls;
use async_trait::async_trait;
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::{Agent, AgentId, Item, Kernel};
use serde_json::{json, Map, Value};
use tempfile::TempDir;

const HANDLER: &str = "pause_mock.tools";

const CFG: BackendConfig = BackendConfig {
    name: "pause_mock",
    model_window: crate::constants::DEFAULT_CONTEXT_WINDOW,
};

/// Every model request one agent was served, in order.
#[derive(Default)]
struct Served {
    requests: Mutex<Vec<Vec<Value>>>,
    /// fired (one permit) per request, so a waiter wakes on the event
    arrived: tokio::sync::Notify,
}

static SERVED: OnceLock<Mutex<HashMap<String, Arc<Served>>>> = OnceLock::new();

fn served_for(agent: &AgentId) -> Arc<Served> {
    let map = SERVED.get_or_init(|| Mutex::new(HashMap::new()));
    Arc::clone(
        map.lock()
            .unwrap()
            .entry(agent.as_str().to_string())
            .or_default(),
    )
}

struct Mock {
    served: Arc<Served>,
}

#[async_trait]
impl Provider for Mock {
    async fn chat(
        &self,
        messages: &[Value],
        _max_tokens: Option<i64>,
    ) -> Result<ProviderStream, ProviderError> {
        if let Some(stream) = crate::tests::about(messages) {
            return Ok(stream);
        }
        self.served.requests.lock().unwrap().push(messages.to_vec());
        self.served.arrived.notify_one();
        let ev: Vec<Result<ProviderEvent, ProviderError>> =
            vec![Ok(ProviderEvent::Token("answer".to_string()))];
        Ok(Box::pin(futures_util::stream::iter(ev)))
    }
    fn model(&self) -> String {
        "pause-model".to_string()
    }
}

struct PauseBundle;

#[async_trait]
impl Handler for PauseBundle {
    chat_decls!();
    fn name(&self) -> &str {
        CFG.name
    }
    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        let served = served_for(agent_id);
        let reply = crate::verbs::handle(
            agent_id,
            call,
            kernel,
            CFG,
            move |_| {
                Arc::new(Mock {
                    served: Arc::clone(&served),
                }) as Arc<dyn Provider>
            },
            || json!({"id": "pause_mock"}),
        )
        .await?;
        Ok(Some(reply))
    }
}

/// A kernel with the mock backend and the ram memory store, and one agent on it.
async fn setup(tmp: &TempDir, tag: &str) -> (Arc<Kernel>, AgentId) {
    setup_with(tmp, tag, json!({})).await
}

/// Calls the registry stub received: `(agent, verb)`.
static ASKED: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

/// A registry that would refuse every `get_count` with `limit`, and records what it
/// is asked.
struct LimitRegistry;

/// The registry's one verb, `get_count`: it takes no arguments.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct GetCount {}

mod registry_verbs {
    use super::GetCount;
    fantastic_kernel::verbs! { texts: fantastic_kernel::test_support::NO_TEXTS; "get_count" => GetCount }
}

#[async_trait]
impl Handler for LimitRegistry {
    type Call = registry_verbs::Call;
    fn name(&self) -> &str {
        "limit_registry"
    }
    fn man(&self) -> &'static str {
        "A registry stub that refuses every count with `limit`."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        registry_verbs::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        &crate::tests_decl::any::RECORD
    }
    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        _kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        let registry_verbs::Call::GetCount(_) = call else {
            return Ok(None);
        };
        ASKED
            .lock()
            .unwrap()
            .push((agent_id.as_str().to_string(), "get_count".to_string()));
        Ok(Some(json!({"error": "limit", "running": 9, "max": 1})))
    }
}

async fn setup_with(tmp: &TempDir, tag: &str, extra: Value) -> (Arc<Kernel>, AgentId) {
    let mut kernel = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
        state_dir: tmp.path().join(".fantastic"),
        work_dir: tmp.path().to_path_buf(),
    });
    kernel.bundles.register(HANDLER, PauseBundle);
    kernel
        .bundles
        .register("limit_registry.tools", LimitRegistry);
    kernel.bundles.register(
        fantastic_ram_store::HANDLER_MODULE,
        fantastic_ram_store::RamStoreBundle::default(),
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
    fantastic_ram_store::test_support::ensure_memory(&kernel).await;

    let id = format!("pause_{tag}");
    let memory = fantastic_ram_store::test_support::memory_meta(
        &kernel,
        &id,
        json!({"cli": {"call": ["*"]}}),
    )
    .await;
    let mut create = json!({
        "type": "create_agent",
        "parent_id": "kernel",
        "handler_module": HANDLER,
        "id": id,
        "model": "pause-model",
        "context_window": 32768,
    });
    for (k, v) in memory {
        create[k] = v;
    }
    for (k, v) in extra.as_object().unwrap() {
        create[k.as_str()] = v.clone();
    }
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from("kernel_state"), create)],
    )
    .await
    .remove(0)
    .result;
    let agent = AgentId::from(id.as_str());
    (kernel, agent)
}

async fn send(kernel: &Arc<Kernel>, to: &AgentId, payload: Value) -> Value {
    fantastic_kernel::test_support::send_settled(kernel, vec![Item::new(to.clone(), payload)])
        .await
        .remove(0)
        .result
}

/// Poll until a served request contains `needle`; return that request rendered.
/// Failing after the poll budget beats waiting out the send ceiling.
async fn await_request(served: &Arc<Served>, needle: &str) -> Option<String> {
    // woken by each served request; the timeout is only the failure bound
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let found = served
                .requests
                .lock()
                .unwrap()
                .iter()
                .map(|r| Value::Array(r.clone()).to_string())
                .find(|s| s.contains(needle));
            if found.is_some() {
                return found;
            }
            served.arrived.notified().await;
        }
    })
    .await
    .unwrap_or(None)
}

#[tokio::test]
async fn pause_stops_the_generation_and_holds_a_send() {
    let tmp = TempDir::new().unwrap();
    let (kernel, id) = setup(&tmp, "hold").await;
    let served = served_for(&id);
    let p = send(&kernel, &id, json!({"type": "pause"})).await;
    assert_eq!(p["paused"], true);
    let r = send(
        &kernel,
        &id,
        json!({"type": "send", "client_id": "cli", "text": "held-probe"}),
    )
    .await;
    assert_eq!(r["held"], 1, "{r}");
    // a paused agent holds the message unread, so it never goes quiet: `settle` cannot
    // end this window, and "no pass ran" has no event, so a short wait is all there is
    // absence window: no event can show nothing happened
    tokio::time::sleep(Duration::from_millis(200)).await;
    let ran = served
        .requests
        .lock()
        .unwrap()
        .iter()
        .any(|r| Value::Array(r.clone()).to_string().contains("held-probe"));
    assert!(!ran, "a held send ran");
}

/// RESUME = ONE PASS (#795): the messages held during the pause were stored as they
/// arrived, the resumed row after them; one pass reads them all, nothing is re-sent.
#[tokio::test]
async fn resume_runs_one_pass_over_the_held_and_the_resumed_row() {
    let tmp = TempDir::new().unwrap();
    let (kernel, id) = setup(&tmp, "resume").await;
    let served = served_for(&id);
    send(&kernel, &id, json!({"type": "pause"})).await;
    send(
        &kernel,
        &id,
        json!({"type": "send", "client_id": "cli", "text": "held-probe"}),
    )
    .await;
    let r = send(&kernel, &id, json!({"type": "resume"})).await;
    assert_eq!(r["resumed"], true, "{r}");
    assert_eq!(r["released"], 1, "{r}");
    let s = await_request(&served, "held-probe")
        .await
        .expect("the held pass never reached the model");
    let resumed_at = s
        .find("resumed after a pause")
        .expect("no resumed row in that request");
    let held_at = s.find("held-probe").expect("held text vanished");
    assert!(
        held_at < resumed_at,
        "the held message, as it arrived, then the resumed row"
    );
    assert_eq!(
        served.requests.lock().unwrap().len(),
        1,
        "one pass, nothing re-sent"
    );
}

/// #1153: a notice alone on the unread list (the restart notice of a call cut while the
/// agent was paused) is not a message, so the resume releases none, but it still wakes the
/// pass that reads it; the agent does not go idle on it.
#[tokio::test]
async fn a_resume_with_only_a_notice_unread_wakes_the_pass_that_reads_it() {
    let tmp = TempDir::new().unwrap();
    let (kernel, id) = setup(&tmp, "noticewake").await;
    let served = served_for(&id);
    let mut rx = kernel.ensure_inbox(&id);
    send(&kernel, &id, json!({"type": "pause"})).await;
    // stored as a notice and put on the unread list; the pause holds its pass
    let m = crate::life::Incoming {
        text: "notice-wake-probe".to_string(),
        client_id: "cli".to_string(),
        origin: id.as_str().to_string(),
        notice: true,
        attached: None,
    };
    fantastic_kernel::test_support::as_agent(
        id.clone(),
        crate::life::arrived(&kernel, &id, m, true),
    )
    .await
    .expect("the notice is stored");
    assert_eq!(
        crate::life::unread_count(&kernel, &id),
        0,
        "a notice is not a message"
    );
    assert!(
        crate::life::has_unread(&kernel, &id),
        "the notice is unread"
    );
    let _ = phases(&mut rx);
    let r = send(&kernel, &id, json!({"type": "resume"})).await;
    assert_eq!(r["resumed"], true, "{r}");
    assert_eq!(r["released"], 0, "no message was held: {r}");
    assert!(
        !phases(&mut rx).iter().any(|p| p == "idle"),
        "a resume with a notice unread is not idle"
    );
    await_request(&served, "notice-wake-probe")
        .await
        .expect("the notice was never read: the resume did not wake a pass");
}

#[tokio::test]
async fn held_messages_keep_their_order() {
    let tmp = TempDir::new().unwrap();
    let (kernel, id) = setup(&tmp, "order").await;
    let served = served_for(&id);
    send(&kernel, &id, json!({"type": "pause"})).await;
    for t in ["m1-probe", "m2-probe", "m3-probe"] {
        send(
            &kernel,
            &id,
            json!({"type": "send", "client_id": "cli", "text": t}),
        )
        .await;
    }
    let r = send(&kernel, &id, json!({"type": "resume"})).await;
    assert_eq!(r["released"], 3, "{r}");
    let s = await_request(&served, "m3-probe")
        .await
        .expect("not all held passes reached the model");
    let a = s.find("m1-probe").expect("m1 missing");
    let b = s.find("m2-probe").expect("m2 missing");
    let c = s.find("m3-probe").expect("m3 missing");
    assert!(a < b && b < c, "held passes out of order");
}

#[tokio::test]
async fn pause_twice_and_resume_twice_are_noops() {
    let tmp = TempDir::new().unwrap();
    let (kernel, id) = setup(&tmp, "twice").await;
    let p1 = send(&kernel, &id, json!({"type": "pause"})).await;
    let p2 = send(&kernel, &id, json!({"type": "pause"})).await;
    assert_eq!(p1["paused"], true);
    assert_eq!(p2["paused"], true);
    let r1 = send(&kernel, &id, json!({"type": "resume"})).await;
    let r2 = send(&kernel, &id, json!({"type": "resume"})).await;
    assert_eq!(r1["resumed"], true, "{r1}");
    assert_eq!(r2["resumed"], false, "{r2}");
    assert_eq!(r2["released"], 0, "{r2}");
}

#[test]
fn pause_and_resume_are_declared_like_every_other_verb() {
    use crate::declared::chat::VERBS;
    for (verb, reply) in [
        ("pause", "{paused, held}"),
        ("resume", "{resumed, released}"),
    ] {
        let v = VERBS
            .iter()
            .find(|v| v.name == verb)
            .unwrap_or_else(|| panic!("{verb} is not declared"));
        assert!(v.doc().contains(reply), "{verb}: {}", v.doc());
        assert!(
            v.schema()["properties"].is_object(),
            "{verb} declares its arguments"
        );
    }
}

#[tokio::test]
async fn resume_has_no_registry_gate() {
    let tmp = TempDir::new().unwrap();
    let (kernel, id) = setup_with(&tmp, "nogate", json!({"spawned_by": "reg_nogate"})).await;
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "create_agent", "parent_id": "kernel",
                   "handler_module": "limit_registry.tools", "id": "reg_nogate"}),
        )],
    )
    .await;
    send(&kernel, &id, json!({"type": "pause"})).await;
    let r = send(&kernel, &id, json!({"type": "resume"})).await;
    assert_eq!(r["resumed"], true, "{r}");
    assert!(r.get("error").is_none(), "{r}");
    assert!(
        !ASKED
            .lock()
            .unwrap()
            .iter()
            .any(|(a, v)| a == "reg_nogate" && v == "get_count"),
        "the registry was asked"
    );
}

#[tokio::test]
async fn status_has_no_paused_field() {
    let tmp = TempDir::new().unwrap();
    let (kernel, id) = setup(&tmp, "nopausedkey").await;
    send(&kernel, &id, json!({"type": "pause"})).await;
    let st = send(&kernel, &id, json!({"type": "status"})).await;
    assert!(st.get("error").is_none(), "{st}");
    assert!(st.get("paused").is_none(), "{st}");
}

/// The phases of the `status` events the agent published on its own inbox so far.
fn phases(rx: &mut fantastic_kernel::inbox::InboxReceiver) -> Vec<String> {
    let mut out = Vec::new();
    while let Some(v) = rx.try_recv() {
        let p = v.into_payload();
        if p.get("type").and_then(Value::as_str) == Some("status") {
            if let Some(ph) = p.get("phase").and_then(Value::as_str) {
                out.push(ph.to_string());
            }
        }
    }
    out
}

#[tokio::test]
async fn pause_says_paused_and_an_empty_resume_says_idle() {
    let tmp = TempDir::new().unwrap();
    let (kernel, id) = setup(&tmp, "phases").await;
    let mut rx = kernel.ensure_inbox(&id);
    let _ = phases(&mut rx);
    send(&kernel, &id, json!({"type": "pause"})).await;
    assert_eq!(phases(&mut rx), ["paused"]);
    // already paused: a no-op, nothing said
    send(&kernel, &id, json!({"type": "pause"})).await;
    assert!(phases(&mut rx).is_empty());
    // resumed with nothing held: the chat is at rest
    send(&kernel, &id, json!({"type": "resume"})).await;
    assert_eq!(phases(&mut rx), ["idle"]);
    // not paused: a no-op, nothing said
    send(&kernel, &id, json!({"type": "resume"})).await;
    assert!(phases(&mut rx).is_empty());
}

#[tokio::test]
async fn a_resume_with_held_messages_moves_through_their_call_not_idle() {
    let tmp = TempDir::new().unwrap();
    let (kernel, id) = setup(&tmp, "heldphases").await;
    let served = served_for(&id);
    let mut rx = kernel.ensure_inbox(&id);
    send(&kernel, &id, json!({"type": "pause"})).await;
    send(
        &kernel,
        &id,
        json!({"type": "send", "client_id": "cli", "text": "held-phase-probe"}),
    )
    .await;
    let _ = phases(&mut rx);
    send(&kernel, &id, json!({"type": "resume"})).await;
    await_request(&served, "held-phase-probe")
        .await
        .expect("the held call never reached the model");
    let mut seen = Vec::new();
    // woken by each event; the timeout is only the failure bound
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(v) = rx.recv().await {
            let p = v.into_payload();
            if p.get("type").and_then(Value::as_str) == Some("status") {
                if let Some(ph) = p.get("phase").and_then(Value::as_str) {
                    seen.push(ph.to_string());
                    if ph == "done" {
                        return;
                    }
                }
            }
        }
    })
    .await;
    assert!(seen.iter().any(|p| p == "thinking"), "{seen:?}");
    assert!(seen.iter().any(|p| p == "done"), "{seen:?}");
    assert!(
        !seen.iter().any(|p| p == "idle"),
        "held messages ran: no idle {seen:?}"
    );
}

#[tokio::test]
async fn a_boot_says_paused_when_the_store_says_paused_and_loads_no_head() {
    let tmp = TempDir::new().unwrap();
    let (kernel, id) = setup(&tmp, "bootpaused").await;
    let mut rx = kernel.ensure_inbox(&id);
    // not paused: the boot says nothing
    send(&kernel, &id, json!({"type": "boot"})).await;
    assert!(phases(&mut rx).is_empty());
    send(&kernel, &id, json!({"type": "pause"})).await;
    let _ = phases(&mut rx);
    let b = send(&kernel, &id, json!({"type": "boot"})).await;
    assert!(b.get("error").is_none(), "{b}");
    assert_eq!(phases(&mut rx), ["paused"]);
    // the boot read only the pause rows: the conversation is not loaded
    assert!(crate::memory::cached_head(&id, &kernel).is_none());
    // resumed: a boot says nothing again
    send(&kernel, &id, json!({"type": "resume"})).await;
    let _ = phases(&mut rx);
    send(&kernel, &id, json!({"type": "boot"})).await;
    assert!(phases(&mut rx).is_empty());
}

/// A follower that starts after a boot said `paused` reads the pause with
/// [`crate::pause::held`] (#709): the flag is set before the status goes out, while the
/// boot's other reads are still to run.
#[tokio::test]
async fn a_boot_sets_the_pause_before_it_says_paused() {
    let tmp = TempDir::new().unwrap();
    let (kernel, id) = setup(&tmp, "bootpausedflag").await;
    send(&kernel, &id, json!({"type": "pause"})).await;
    // a new process: its state holds no pause until the boot reads the store
    crate::life::set_paused(&kernel, &id, false);
    assert!(!crate::pause::held(&kernel, &id));
    let seen: Arc<Mutex<Vec<bool>>> = Arc::default();
    let (weak, me, log) = (Arc::downgrade(&kernel), id.clone(), Arc::clone(&seen));
    let token = kernel.add_state_subscriber(Arc::new(move |ev: &Value, _| {
        let paused_said = ev["kind"] == "emit"
            && ev["agent_id"] == me.as_str()
            && ev["payload"]["type"] == "status"
            && ev["payload"]["phase"] == "paused";
        if let (true, Some(k)) = (paused_said, weak.upgrade()) {
            log.lock().unwrap().push(crate::pause::held(&k, &me));
        }
    }));
    let b = send(&kernel, &id, json!({"type": "boot"})).await;
    kernel.remove_state_subscriber(token);
    assert!(b.get("error").is_none(), "{b}");
    assert_eq!(
        *seen.lock().unwrap(),
        [true],
        "the pause is held when `paused` is said"
    );
    assert!(crate::pause::held(&kernel, &id));
    // an agent with no state on this kernel: none is made by the read
    let ghost = AgentId::from("no_such_chat");
    assert!(!crate::pause::held(&kernel, &ghost));
    assert!(crate::line_summary::held(&kernel, &ghost).is_none());
    assert!(
        crate::state::existing(&kernel, &ghost).is_none(),
        "the reads made no state"
    );
}

/// THE BOOT'S READS ARE STEPS (#795): a boot of an agent whose store says paused keeps
/// it paused once they ran, a message sent after it is held (no pass), and the resume
/// runs it.
#[tokio::test]
async fn a_boot_keeps_the_stored_pause_and_holds_what_arrives() {
    let tmp = TempDir::new().unwrap();
    let (kernel, id) = setup(&tmp, "bootheld").await;
    let served = served_for(&id);
    send(&kernel, &id, json!({"type": "pause"})).await;
    let b = send(&kernel, &id, json!({"type": "boot"})).await;
    assert!(b.get("error").is_none(), "{b}");
    let r = send(
        &kernel,
        &id,
        json!({"type": "send", "client_id": "cli", "text": "after-boot-probe"}),
    )
    .await;
    assert_eq!(r["paused"], json!(true), "{r}");
    let st = send(&kernel, &id, json!({"type": "status"})).await;
    assert_eq!(
        st["generating"],
        json!(false),
        "a paused agent ran a pass: {st}"
    );
    send(&kernel, &id, json!({"type": "resume"})).await;
    await_request(&served, "after-boot-probe")
        .await
        .expect("the held message never reached the model");
}

/// A pause or a resume that comes while the agent still boots stands when the boot has run: what
/// the boot read of it in the store is older.
#[tokio::test(flavor = "multi_thread")]
async fn a_pause_or_a_resume_while_it_boots_stands() {
    let tmp = TempDir::new().unwrap();
    let (kernel, id) = setup(&tmp, "bootrace").await;
    for round in 0..20 {
        for (verb, paused) in [("pause", true), ("resume", false)] {
            let both = ["boot", verb].map(|v| Item::new(id.clone(), json!({"type": v})));
            for r in fantastic_kernel::test_support::send_settled(&kernel, both.to_vec()).await {
                assert!(r.result.get("error").is_none(), "{}", r.result);
            }
            let held = crate::pause::held(&kernel, &id);
            assert_eq!(held, paused, "{verb}, round {round}");
        }
    }
}

/// #1424: a fold or a clear another agent asks for ends in no pass, so the chat says its state once
/// the row is stored: a view reads the shorter conversation then. A paused chat says `paused`.
#[tokio::test]
async fn a_fold_or_a_clear_outside_a_pass_is_told_once_it_is_stored() {
    for (n, paused) in [(0, false), (1, true)] {
        let tmp = TempDir::new().unwrap();
        let (kernel, id) = setup(&tmp, &format!("told{n}")).await;
        let served = served_for(&id);
        send(
            &kernel,
            &id,
            json!({"type": "send", "client_id": "cli", "text": "fold me"}),
        )
        .await;
        await_request(&served, "fold me").await.expect("its pass");
        crate::tests::settle(&kernel).await;
        if paused {
            send(&kernel, &id, json!({"type": "pause"})).await;
        }
        let mut rx = kernel.ensure_inbox(&id);
        for verb in ["context_fold", "context_clear"] {
            let _ = phases(&mut rx);
            let mut call = json!({"type": verb});
            if verb == "context_fold" {
                call["summary"] = json!("what it was");
            }
            let r = send(&kernel, &id, call).await;
            assert!(r.get("error").is_none(), "{verb}: {r}");
            let says = if paused { "paused" } else { "idle" };
            assert_eq!(phases(&mut rx), [says], "{verb}");
        }
    }
}

/// #1441: a chat says of a `send` whether it still holds it unread: asked by its sender, about the
/// same text, from the moment it is stored until a pass's request took it.
#[tokio::test]
async fn a_message_is_unread_until_a_pass_asks_with_it() {
    let tmp = TempDir::new().unwrap();
    let (kernel, id) = setup(&tmp, "unread").await;
    let served = served_for(&id);
    let job = json!({"type": "send", "client_id": "job", "text": "line one\nline two"});
    let (me, other) = (AgentId::from("kernel_state"), AgentId::from("other"));
    let unread = |from: &AgentId, p: &Value| {
        crate::chat::unread(&id, from, p, &kernel).expect("it has booted")
    };
    assert!(!unread(&me, &job), "nothing was sent yet");
    send(&kernel, &id, json!({"type": "pause"})).await;
    let r =
        fantastic_kernel::test_support::as_agent(me.clone(), send(&kernel, &id, job.clone())).await;
    assert_eq!(r["held"], 1, "{r}");
    assert!(unread(&me, &job), "held by the pause, it is unread");
    assert!(!unread(&other, &job), "another sender's");
    let mut changed = job.clone();
    changed["text"] = json!("line two");
    assert!(!unread(&me, &changed), "another text");
    send(&kernel, &id, json!({"type": "resume"})).await;
    await_request(&served, "line two").await.expect("its pass");
    assert!(!unread(&me, &job), "a request went out with it");
}
