//! A CALL AND ITS CANCEL, against a real kernel.
//!
//! E15 (e2e) drives the binary end to end, but no shipped agent has a verb that
//! blocks, so these two paths are pinned here with a test-only bundle that
//! sleeps. A real in-memory kernel, the real gate, the real task table: the only
//! fake is the sleeper.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use fantastic_kernel::{
    bootstrap::{bootstrap, BootstrapOptions},
    bundle::{BundleError, Handler},
    AgentId, BundleRegistry, Item, Kernel, Reply,
};
use fantastic_web_mcp::{McpCore, WebMcpBundle, HANDLER_MODULE};
use serde_json::{json, Value};

fantastic_kernel::stand_in_verbs!(sleeper_verbs { Wait "wait" { ms: Option<u64> } });

/// Sleeps for `ms`, then answers. The only fake in this file.
struct Sleeper;

#[async_trait]
impl Handler for Sleeper {
    type Call = sleeper_verbs::Call;
    fn name(&self) -> &str {
        "sleeper"
    }
    fn man(&self) -> &'static str {
        "A test stand-in that sleeps."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        sleeper_verbs::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    async fn handle(
        &self,
        id: &AgentId,
        call: Self::Call,
        _k: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        match call {
            sleeper_verbs::Call::Wait(w) => {
                let ms = w.ms.unwrap_or(0);
                tokio::time::sleep(Duration::from_millis(ms)).await;
                Ok(Some(json!({"slept_ms": ms})))
            }
            sleeper_verbs::Call::Reflect(_) => {
                Ok(Some(json!({"id": id.as_str(), "sentence": "a sleeper"})))
            }
        }
    }
}

async fn op(k: &Arc<Kernel>, target: &str, payload: Value) -> Value {
    // a send outside every dispatch is the operator's
    let item = Item::new(AgentId::from(target), payload);
    fantastic_kernel::test_support::send_settled(&Arc::clone(k), vec![item])
        .await
        .remove(0)
        .result
}

/// A kernel with a leg `mcp` and a `sleeper` it may call.
async fn setup() -> (Arc<Kernel>, Arc<McpCore>) {
    let mut reg = BundleRegistry::new();
    reg.register(HANDLER_MODULE, WebMcpBundle);
    reg.register("sleeper.tools", Sleeper);
    let k = Arc::clone(
        &bootstrap(reg, BootstrapOptions::in_memory())
            .expect("boots")
            .kernel,
    );
    let root = k.root().expect("root").id.0.clone();

    let r = op(
        &k,
        &root,
        json!({"type": "create_agent", "parent_id": root, "id": "sleeper",
        "handler_module": "sleeper.tools"}),
    )
    .await;
    assert!(r.get("error").is_none(), "create sleeper: {r}");
    let r = op(
        &k,
        &root,
        json!({"type": "create_agent", "parent_id": root, "id": "mcp",
        "handler_module": HANDLER_MODULE, "can": {"sleeper": {"call": ["*"]}}}),
    )
    .await;
    assert!(r.get("error").is_none(), "create mcp: {r}");

    let core = Arc::new(McpCore::new(Arc::clone(&k), AgentId::from("mcp"), "test"));
    (k, core)
}

fn call(ms: u64) -> Value {
    json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "send",
        "arguments": {"items": [{"target": "sleeper", "payload": {"type": "wait", "ms": ms}}]}}})
}

fn body(reply: &Value) -> Value {
    let text = reply["result"]["content"][0]["text"].as_str().unwrap_or("");
    serde_json::from_str(text).unwrap_or(Value::Null)
}

/// Writing one notification on the session.
type Push = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>;

/// The settle notifications a tool call pushes on the session, as the carrier gets them.
fn session() -> (
    impl FnOnce(Value) -> Push + Send + 'static,
    tokio::sync::mpsc::UnboundedReceiver<Value>,
) {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let push = move |note: Value| -> Push {
        Box::pin(async move {
            let _ = tx.send(note);
        })
    };
    (push, rx)
}

/// The ack a tool call answered: `{pid, status}`.
fn ack(reply: &Value) -> Value {
    body(reply)
}

/// EVERYTHING ASYNC (#795): a tool call answers its ACK at once — while the work
/// still runs — and its settle comes later as the session's notification, naming the
/// ack's pid; the item's row carries the result. No wait bound either way.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_answers_its_ack_then_its_settle_as_a_notification() {
    let (_k, core) = setup().await;
    let (push, mut notes) = session();
    let started = std::time::Instant::now();
    let reply = core
        .handle(&call(1_500), |_| {}, push)
        .await
        .expect("a reply");
    assert!(
        started.elapsed() < std::time::Duration::from_millis(1_000),
        "the ack does not wait for the work"
    );
    let a = ack(&reply);
    assert_eq!(a["status"], "accepted", "{reply}");
    assert_eq!(reply["result"]["isError"], false);
    let pid = a["pid"].as_i64().expect("the ack names the call");
    assert!(notes.try_recv().is_err(), "nothing settled yet");
    let note = notes.recv().await.expect("the settle notification");
    assert_eq!(note["method"], fantastic_web_mcp::SETTLE_METHOD, "{note}");
    assert!(
        note.get("id").is_none(),
        "a notification, not a reply: {note}"
    );
    let p = &note["params"];
    assert_eq!(p["type"], "settle");
    assert_eq!(p["re"], pid, "{note}");
    assert_eq!(p["status"], "completed", "{note}");
    let row = &p["data"]["outcomes"][0];
    assert_eq!(row["status"], "completed", "{note}");
    assert_eq!(row["result"]["slept_ms"], 1_500);
    assert!(started.elapsed() >= std::time::Duration::from_millis(1_500));
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_kills_a_call_still_running() {
    let (k, core) = setup().await;
    let (push, mut notes) = session();
    let (tx, rx) = tokio::sync::oneshot::channel();
    let reply = core
        .handle(
            &call(10_000),
            move |t| {
                let _ = tx.send(t);
            },
            push,
        )
        .await
        .expect("a reply");
    let task = rx.await.expect("a task id");
    assert_eq!(ack(&reply)["pid"], task.get(), "the ack names the task");
    // the ack names a pid that is already in the task table
    assert!(
        k.tasks.contains(&task),
        "the call is registered in the task table"
    );
    let r = core.cancel(&task).await;
    assert_eq!(r["cancelled"], true, "{r}");
    assert!(!k.tasks.contains(&task), "gone from the task table");
    let note = notes.recv().await.expect("the settle notification");
    assert_eq!(note["params"]["re"], task.get(), "{note}");
    assert_eq!(
        note["params"]["status"], "cancelled",
        "a cancelled call settles cancelled: {note}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_the_leg_was_not_granted_settles_its_refusal() {
    let (k, core) = setup().await;
    let root = k.root().expect("root").id.0.clone();
    let msg = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "send",
        "arguments": {"items": [{"target": root, "payload": {"type": "delete_agent", "id": "sleeper"}}]}}});
    let (push, mut notes) = session();
    let reply = core.handle(&msg, |_| {}, push).await.expect("a reply");
    assert_eq!(
        ack(&reply)["status"],
        "accepted",
        "the hand-in is accepted: {reply}"
    );
    let note = notes.recv().await.expect("the settle notification");
    let row = &note["params"]["data"]["outcomes"][0];
    assert_ne!(row["status"], "completed", "the item is refused: {note}");
    assert!(row["result"]["error"].is_string(), "{note}");
    assert!(k.exists("sleeper"), "nothing was deleted");
}

/// One request to the leg's core that starts no call: its reply. No task is named and no
/// settle is pushed.
async fn asked(core: &McpCore, msg: Value) -> Value {
    let (push, mut notes) = session();
    let named = std::sync::atomic::AtomicBool::new(false);
    let reply = core
        .handle(
            &msg,
            |_| named.store(true, std::sync::atomic::Ordering::SeqCst),
            push,
        )
        .await
        .expect("a reply");
    assert!(
        !named.load(std::sync::atomic::Ordering::SeqCst),
        "a call was started: {reply}"
    );
    assert!(notes.recv().await.is_none(), "a settle was pushed: {reply}");
    reply
}

#[tokio::test(flavor = "multi_thread")]
async fn initialize_and_ping_answer_the_protocol_and_an_unknown_method_its_error() {
    let (_k, core) = setup().await;
    let r = asked(
        &core,
        json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {}}),
    )
    .await;
    assert_eq!((&r["jsonrpc"], &r["id"]), (&json!("2.0"), &json!(0)), "{r}");
    let said = &r["result"];
    assert_eq!(
        said["protocolVersion"],
        fantastic_web_mcp::PROTOCOL_VERSION,
        "{r}"
    );
    assert_eq!(
        said["serverInfo"],
        json!({"name": "fantastic", "version": "test"}),
        "the version the carrier gave: {r}"
    );
    assert_eq!(
        said["capabilities"],
        json!({"tools": {"listChanged": false}}),
        "{r}"
    );
    assert_eq!(said["instructions"], fantastic_web_mcp::INSTRUCTIONS, "{r}");

    // the id goes back as it came, a text one too
    let r = asked(
        &core,
        json!({"jsonrpc": "2.0", "id": "p-1", "method": "ping"}),
    )
    .await;
    assert_eq!(r, json!({"jsonrpc": "2.0", "id": "p-1", "result": {}}));

    let r = asked(
        &core,
        json!({"jsonrpc": "2.0", "id": 9, "method": "resources/list"}),
    )
    .await;
    assert_eq!(
        r,
        json!({"jsonrpc": "2.0", "id": 9, "error": {"code": -32601,
               "message": "Method not found: resources/list"}}),
        "an error, never a result"
    );
}

/// A notification and a client's own response are not answered, whatever they name.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_with_no_id_or_no_method_is_not_answered() {
    let (_k, core) = setup().await;
    for msg in [
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "method": "no/such"}),
        json!({"jsonrpc": "2.0", "id": 3, "result": {}}),
    ] {
        let (push, _notes) = session();
        assert_eq!(core.handle(&msg, |_| {}, push).await, None, "{msg}");
    }
}

/// The `reflect` tool is one reflect of its target, sent as the leg.
#[tokio::test(flavor = "multi_thread")]
async fn the_reflect_tool_settles_with_the_targets_own_answer() {
    let (_k, core) = setup().await;
    let msg = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "reflect", "arguments": {"target": "sleeper"}}});
    let (push, mut notes) = session();
    let reply = core.handle(&msg, |_| {}, push).await.expect("a reply");
    assert_eq!(ack(&reply)["status"], "accepted", "{reply}");
    let note = notes.recv().await.expect("the settle notification");
    let rows = note["params"]["data"]["outcomes"].as_array().expect("rows");
    assert_eq!(rows.len(), 1, "{note}");
    assert_eq!(rows[0]["result"]["id"], "sleeper", "{note}");
}

/// A tool this server has not, and arguments a tool refuses, are tool errors a client's
/// model reads (`isError`), not protocol errors; nothing is sent.
#[tokio::test(flavor = "multi_thread")]
async fn an_unknown_tool_and_refused_arguments_are_tool_errors() {
    let (_k, core) = setup().await;
    for (params, says) in [
        (
            json!({"name": "create_agent", "arguments": {}}),
            "unknown tool `create_agent` — this server has `reflect` and `send`",
        ),
        (
            json!({}),
            "unknown tool `` — this server has `reflect` and `send`",
        ),
        (json!({"name": "send"}), "send: missing argument 'items'"),
        (
            json!({"name": "send", "arguments": {"items": [{"target": "sleeper"}]}}),
            "send: missing argument 'items[0].payload'",
        ),
    ] {
        let r = asked(
            &core,
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": params}),
        )
        .await;
        assert!(r.get("error").is_none(), "no protocol error: {r}");
        assert_eq!(r["result"]["isError"], true, "{r}");
        assert_eq!(r["result"]["content"][0]["text"], says, "{r}");
    }
}

/// A leg that is gone takes no batch: the tool says so, and no pid is named.
#[tokio::test(flavor = "multi_thread")]
async fn a_leg_that_is_gone_takes_no_batch() {
    let (k, core) = setup().await;
    let root = k.root().expect("root").id.0.clone();
    let r = op(&k, &root, json!({"type": "delete_agent", "id": "mcp"})).await;
    assert!(r.get("error").is_none(), "{r}");
    let (push, _notes) = session();
    let mut named = false;
    let r = core
        .handle(&call(0), |_| named = true, push)
        .await
        .expect("a reply");
    assert!(!named, "no call to name: {r}");
    assert_eq!(r["result"]["isError"], true, "{r}");
    assert!(
        r["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("the leg did not take the batch: "),
        "{r}"
    );
}

fantastic_kernel::stand_in_verbs!(vault_verbs { Put "put" { key: Option<String> } });

/// Names its `put`'s key as secret, as a credential store does its `set`'s fields.
struct Vault;

#[async_trait]
impl Handler for Vault {
    type Call = vault_verbs::Call;
    fn name(&self) -> &str {
        "vault"
    }
    fn man(&self) -> &'static str {
        "A test stand-in that keeps a key."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        vault_verbs::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    fn payload_secret(&self, _payload: &Value) -> Vec<String> {
        vec!["key".into()]
    }
    async fn handle(
        &self,
        _id: &AgentId,
        call: Self::Call,
        _k: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        Ok(Some(match call {
            vault_verbs::Call::Put(p) => json!({"length": p.key.unwrap_or_default().len()}),
            vault_verbs::Call::Reflect(_) => json!({"sentence": "a vault"}),
        }))
    }
}

/// A key the target's bundle calls secret is hidden in the leg's own call too, by either
/// address of the target (its id, or this kernel's guid and its id): the call's row and the
/// state stream never hold it, and the target still gets it whole (#1325).
#[tokio::test(flavor = "multi_thread")]
async fn a_key_in_a_batch_is_hidden_in_the_legs_own_call() {
    let mut reg = BundleRegistry::new();
    reg.register(HANDLER_MODULE, WebMcpBundle);
    reg.register("vault.tools", Vault);
    let k = Arc::clone(
        &bootstrap(reg, BootstrapOptions::in_memory())
            .expect("boots")
            .kernel,
    );
    let root = k.root().expect("root").id.0.clone();
    for (id, hm) in [("vault", "vault.tools"), ("mcp", HANDLER_MODULE)] {
        let r = op(
            &k,
            &root,
            json!({"type": "create_agent", "parent_id": root, "id": id, "handler_module": hm,
                   "can": {"vault": {"call": ["*"]}}}),
        )
        .await;
        assert!(r.get("error").is_none(), "create {id}: {r}");
    }
    // set by hand: no root loader runs here to mint it
    let guid = serde_json::Map::from_iter([("guid".to_string(), json!("h0"))]);
    fantastic_kernel::test_support::update(&k, &AgentId::from(root.as_str()), guid);
    let core = McpCore::new(Arc::clone(&k), AgentId::from("mcp"), "test");
    let seen = Arc::new(std::sync::Mutex::new(String::new()));
    let sink = Arc::clone(&seen);
    let _t = k.add_state_subscriber(Arc::new(move |ev: &Value, _b| {
        sink.lock().unwrap().push_str(&ev.to_string());
    }));
    let (push, mut notes) = session();
    let send = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "send",
        "arguments": {"items": [{"target": "h0|vault", "payload": {"type": "put", "key": "sk-REAL-2"}},
                                {"target": "vault", "payload": {"type": "put", "key": "sk-REAL"}}]}}});
    core.handle(&send, |_| {}, push).await.expect("a reply");
    let note = notes.recv().await.expect("the settle notification");
    let got = |n: usize| note["params"]["data"]["outcomes"][n]["result"]["length"].clone();
    assert_eq!(
        (got(0), got(1)),
        (json!(9), json!(7)),
        "the target got each key whole: {note}"
    );
    let rows = serde_json::to_string(&k.rows.all()).unwrap();
    assert!(
        !rows.contains("sk-REAL"),
        "a call row holds the key: {rows}"
    );
    let seen = seen.lock().unwrap();
    assert!(seen.contains("inbound_send"), "the stream was read");
    assert!(
        !seen.contains("sk-REAL"),
        "the stream holds the key: {seen}"
    );
}
