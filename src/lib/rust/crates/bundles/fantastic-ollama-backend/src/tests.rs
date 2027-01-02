//! Transport-specific tests for the ollama backend: the NDJSON
//! `/api/chat` parse path, driven end-to-end through `kernel.send` with
//! `wiremock` standing in for ollama's HTTP API. The shared verb / loop
//! / state / assembly behaviour is tested in `fantastic-ai-core`.

use super::*;
use fantastic_kernel::Agent;
use fantastic_kernel::Item;
use serde_json::Map;
use std::time::Duration;
use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// [`fantastic_ai_core::pair_chat`], plus the chat's line on the
/// test memory store: in a seeded tree the chat's bundle defaults give it
/// (`memory: {call: [append, read]}`); a test kernel loads no defaults.
async fn pair_chat(
    kernel: &std::sync::Arc<fantastic_kernel::Kernel>,
    provider: &fantastic_kernel::AgentId,
) -> fantastic_kernel::AgentId {
    let chat = fantastic_ai_core::pair_chat(kernel, provider).await;
    fantastic_kernel::test_support::grant(
        kernel,
        chat.as_str(),
        fantastic_ram_store::test_support::MEMORY,
        serde_json::json!({"call": ["*"]}),
    );
    chat
}

fn backend_id_for(tmp: &TempDir, tag: &str) -> String {
    format!(
        "ob_{}_{}",
        tag,
        tmp.path()
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default()
            .replace('.', "_")
    )
}

/// Build a kernel with a file agent (rooted at tmp) and an ollama
/// backend agent bound to that file agent + the given ollama endpoint.
async fn mk_kernel(tmp: &TempDir, tag: &str, endpoint: &str) -> (Arc<Kernel>, AgentId) {
    mk_kernel_with(tmp, tag, endpoint, json!({})).await
}

/// [`mk_kernel`] with extra record fields — a stall test sets its read clock.
async fn mk_kernel_with(
    tmp: &TempDir,
    tag: &str,
    endpoint: &str,
    extra: Value,
) -> (Arc<Kernel>, AgentId) {
    let mut kernel = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
        state_dir: tmp.path().join(".fantastic"),
        work_dir: tmp.path().to_path_buf(),
    });

    kernel.bundles.register(
        fantastic_ai_core::chat_bundle::HANDLER_MODULE,
        fantastic_ai_core::chat_bundle::AiChatBundle,
    );
    kernel.bundles.register(HANDLER_MODULE, OllamaBackendBundle);
    kernel
        .bundles
        .register("file_bridge.tools", fantastic_file::FileBundle::default());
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

    let backend_id = backend_id_for(tmp, tag);
    let file_id = format!("ff_{}", backend_id);
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({
                "type": "create_agent",
                "parent_id": "kernel",
                "handler_module": "file_bridge.tools", "allow": ["."],
                "id": file_id,
                "root": tmp.path().join(".fantastic").to_string_lossy(),
            }),
        )],
    )
    .await
    .remove(0)
    .result;
    // Deny-all: its memory store (wired both ways) + its leg + `cli`.
    let memory = fantastic_ram_store::test_support::memory_meta(
        &kernel,
        &backend_id,
        json!({ file_id.clone(): {"call": ["*"]}, "cli": {"call": ["*"]} }),
    )
    .await;
    let mut create = json!({
        "type": "create_agent",
        "parent_id": "kernel",
        "handler_module": HANDLER_MODULE,
        "id": backend_id,
        "endpoint": endpoint,
        "model": "test-model",
    });
    for (k, v) in memory
        .into_iter()
        .chain(extra.as_object().cloned().unwrap_or_default())
    {
        create[k] = v;
    }
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from("kernel_state"), create)],
    )
    .await
    .remove(0)
    .result;
    (kernel, AgentId::from(backend_id.as_str()))
}

/// Replace the backend's inbox sender with a fresh channel we own. The
/// cli-round-trip route emits non-cli events on the backend's inbox.
fn rebind_backend_inbox(
    kernel: &Arc<Kernel>,
    backend: &AgentId,
) -> fantastic_kernel::inbox::InboxReceiver {
    kernel.ensure_inbox(backend)
}

/// Build an ollama-style NDJSON body from message objects.
fn ndjson_body(parts: &[Value]) -> String {
    let mut out = String::new();
    for p in parts {
        out.push_str(&serde_json::to_string(p).unwrap());
        out.push('\n');
    }
    out
}

async fn drain(rx: &mut fantastic_kernel::inbox::InboxReceiver) -> Vec<Value> {
    let mut out = Vec::new();
    for _ in 0..40 {
        while let Some(v) = rx.try_recv() {
            out.push(v.into_payload());
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
        if out.iter().any(|v| {
            v.get("type").and_then(Value::as_str) == Some("status")
                && v.get("phase").and_then(Value::as_str) == Some("done")
        }) {
            while let Some(v) = rx.try_recv() {
                out.push(v.into_payload());
            }
            break;
        }
    }
    out
}

#[tokio::test]
async fn send_streams_tokens_and_emits_done() {
    let tmp = TempDir::new().unwrap();
    let server = MockServer::start().await;
    // Three text chunks via NDJSON.
    let body = ndjson_body(&[
        json!({"message": {"content": "Hello"}}),
        json!({"message": {"content": " "}}),
        json!({"message": {"content": "world"}, "done": true}),
    ]);
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(ResponseTemplate::new(200).set_body_string(body))
        .mount(&server)
        .await;

    let (kernel, backend) = mk_kernel(&tmp, "tok", &server.uri()).await;
    // the chat holds the pass and streams to its caller; the provider completes it
    let chat = pair_chat(&kernel, &backend).await;
    let mut rx = rebind_backend_inbox(&kernel, &chat);
    let client_id = "browser_tok";

    let reply = send_once(&kernel, &backend, client_id).await;
    assert_eq!(reply["client_id"], client_id);
    assert_eq!(
        last_answer(&kernel, &backend).await,
        "Hello world"
    );

    let events = drain(&mut rx).await;
    let token_count = events
        .iter()
        .filter(|e| e.get("type").and_then(Value::as_str) == Some("token"))
        .count();
    assert!(
        token_count >= 3,
        "expected >=3 token events, got {token_count}: {events:#?}"
    );
    assert!(
        events
            .iter()
            .any(|e| e.get("type").and_then(Value::as_str) == Some("status")
                && e.get("phase").and_then(Value::as_str) == Some("done")),
        "expected a done event, got: {events:#?}"
    );
}

/// An envelope in the completion DISPATCHES, over the real NDJSON transport.
///
/// ai-core parses and dispatches this envelope, and owns the
/// parse. What the transport owes is the OTHER half — the text reaches the
/// caller verbatim, markers and all, so a mid-thought call survives the trip.
///
/// `reply_to:null` keeps it to exactly ONE HTTP pass: the wiremock stub answers
/// with the same envelope every time, so a default `reply_to` would (correctly)
/// chain forever against a mock that never says anything else.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_envelope_dispatches_and_streams_verbatim() {
    let tmp = TempDir::new().unwrap();
    let server = MockServer::start().await;
    let (kernel, backend) = mk_kernel(&tmp, "tool", &server.uri()).await;
    // Address the backend's OWN file agent: its write is observable on disk, which
    // is proof the dispatch happened and not just that nothing crashed.
    let envelope = format!(
        "{{\"name\":\"send\",\"arguments\":{{\"routing\":{{\"target_id\":\"ff_{backend}\",\"reply_to\":null}},\"type\":\"mkdir\",\"path\":\"routed\"}}}}"
    );
    let body = ndjson_body(&[json!({"message": {"content": envelope}, "done": true})]);
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(ResponseTemplate::new(200).set_body_string(body))
        .expect(1) // one pass: the call discards its reply, so nothing follows
        .mount(&server)
        .await;

    let client_id = "browser_tool";
    // the model's calls are the chat's: the chat holds its own line on the leg
    let chat = pair_chat(&kernel, &backend).await;
    fantastic_kernel::test_support::grant(
        &kernel,
        chat.as_str(),
        &format!("ff_{backend}"),
        json!({"call": ["*"]}),
    );
    let reply = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            chat,
            json!({"type": "send", "text": "go", "client_id": client_id}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(reply["accepted"], json!(true), "{reply:#?}");
    assert!(fantastic_ai::state::settle(&kernel, Duration::from_secs(20)).await);
    assert_eq!(
        last_answer(&kernel, &backend).await,
        envelope,
        "verbatim text"
    );

    let routed = tmp.path().join(".fantastic").join("routed");
    for _ in 0..250 {
        if routed.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        routed.exists(),
        "the envelope never dispatched: {routed:?} missing"
    );
}

/// Join a decoded pass into the text ai-core would see.
fn decoded_text(chunks: &[Value]) -> String {
    let mut wrap = ThinkWrap::new(fantastic_ai::grammar::Grammar::shipped());
    let mut out: VecDeque<Result<ProviderEvent, ProviderError>> = VecDeque::new();
    for c in chunks {
        decode_chunk_into(c, &mut wrap, &mut out);
    }
    if let Some(m) = wrap.close_marker() {
        out.push_back(Ok(ProviderEvent::Token(m.to_string())));
    }
    out.into_iter()
        .map(|e| match e.expect("no decode errors") {
            ProviderEvent::Token(t) => t,
        })
        .collect()
}

#[test]
fn reasoning_channel_is_wrapped_once_per_pass() {
    let think_open = fantastic_ai::grammar::Grammar::shipped().think_open();
    let think_close = fantastic_ai::grammar::Grammar::shipped().think_close();
    // ollama streams a reasoning model's tokens as `message.thinking` and only its
    // conclusion as `message.content`. THREE thinking chunks + one content chunk
    // must produce exactly ONE open and ONE close — per chunk it would be a
    // confetti of tags, and ai-core's stripper would eat the answer with it.
    let text = decoded_text(&[
        json!({"message": {"thinking": "step one "}}),
        json!({"message": {"thinking": "step two "}}),
        json!({"message": {"thinking": "step three"}}),
        json!({"message": {"content": "the answer"}, "done": true}),
    ]);
    assert_eq!(text.matches(think_open).count(), 1, "one open: {text:?}");
    assert_eq!(text.matches(think_close).count(), 1, "one close: {text:?}");
    assert_eq!(
        text,
        format!("{think_open}step one step two step three{think_close}the answer")
    );
}

#[test]
fn a_thinking_only_chunk_is_not_an_empty_completion() {
    let think_open = fantastic_ai::grammar::Grammar::shipped().think_open();
    let think_close = fantastic_ai::grammar::Grammar::shipped().think_close();
    // A model can spend every generated token on `thinking`; reading only
    // `content`, the pass would look like the server wedged. The span closes at
    // end-of-stream even though content never started.
    let text = decoded_text(&[json!({"message": {"thinking": "all of it"}, "done": true})]);
    assert_eq!(text, format!("{think_open}all of it{think_close}"));
    // An explicit `null` on either channel is shape, not content.
    let none = decoded_text(&[json!({"message": {"thinking": null, "content": null}})]);
    assert_eq!(none, "");
}

#[tokio::test]
async fn thinking_streams_wrapped_and_persists_stripped() {
    // End-to-end over the real NDJSON transport: the caller gets the answer, the
    // durable message keeps only the conclusion.
    let tmp = TempDir::new().unwrap();
    let server = MockServer::start().await;
    let body = ndjson_body(&[
        json!({"message": {"thinking": "deliberating"}}),
        json!({"message": {"content": "ack"}, "done": true}),
    ]);
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(ResponseTemplate::new(200).set_body_string(body))
        .mount(&server)
        .await;

    let (kernel, backend) = mk_kernel(&tmp, "think", &server.uri()).await;
    let _rx = rebind_backend_inbox(&kernel, &backend);
    send_once(&kernel, &backend, "c_think").await;
    // the stored answer: thinking never leaves the agent
    assert_eq!(
        last_answer(&kernel, &backend).await,
        "ack"
    );
    let h = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            pair_chat(&kernel, &backend).await,
            json!({"type": "history"}),
        )],
    )
    .await
    .remove(0)
    .result;
    let rows = h["rows"].as_array().expect("rows array");
    assert_eq!(
        rows.last().unwrap()["head"],
        "ack"
    );
}

/// Set the provider's request knobs (#632: they are the provider's, sent with each pass).
async fn provider_knobs(kernel: &Arc<Kernel>, backend: &AgentId, knobs: Value) {
    let mut payload = json!({"type": "update_agent", "id": backend.as_str()});
    payload
        .as_object_mut()
        .unwrap()
        .extend(knobs.as_object().cloned().unwrap_or_default());
    let r = fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(AgentId::from("kernel_state"), payload)],
    )
    .await
    .remove(0)
    .result;
    assert!(r.get("error").is_none(), "{r}");
}

#[tokio::test]
async fn sends_no_temperature_unless_the_chat_names_one() {
    // No client default (owner 2026-12-02): a chat that names no `temperature`
    // sends none and the server's own applies; the provider's knob is sent as named (#632).
    let tmp = TempDir::new().unwrap();
    let server = MockServer::start().await;
    let body = ndjson_body(&[json!({"message": {"content": "ok"}, "done": true})]);
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(ResponseTemplate::new(200).set_body_string(body))
        .mount(&server)
        .await;
    let (kernel, backend) = mk_kernel(&tmp, "temp", &server.uri()).await;
    let _rx = rebind_backend_inbox(&kernel, &backend);

    // default: the request carries no temperature.
    let _ = send_once(&kernel, &backend, "c").await;
    let reqs = server.received_requests().await.unwrap();
    let sent: Value = serde_json::from_slice(&reqs[0].body).unwrap();
    assert!(sent["options"].get("temperature").is_none(), "{sent}");

    // the provider's knob: the next request carries it.
    provider_knobs(&kernel, &backend, json!({"temperature": 0.15})).await;
    let _ = send_once(&kernel, &backend, "c").await;
    let reqs = server.received_requests().await.unwrap();
    let last: Value = serde_json::from_slice(&reqs.last().unwrap().body).unwrap();
    assert_eq!(last["options"]["temperature"], json!(0.15));
}

/// The `num_predict` a request carries when the provider's knobs are `knobs` (#495, #632).
/// The answer ends the pass (it holds no call), so no later pass of it reaches a port
/// that another case's server has since taken.
async fn sent_num_predict(tag: &str, knobs: Value) -> Value {
    let tmp = TempDir::new().unwrap();
    let server = MockServer::start().await;
    let body = ndjson_body(&[
        json!({"message": {"content": "finished"}, "done": true}),
    ]);
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(ResponseTemplate::new(200).set_body_string(body))
        .mount(&server)
        .await;
    let (kernel, backend) = mk_kernel_with(&tmp, tag, &server.uri(), json!({})).await;
    let _rx = rebind_backend_inbox(&kernel, &backend);
    provider_knobs(&kernel, &backend, knobs).await;
    send_once(&kernel, &backend, "c_np").await;
    let reqs = server.received_requests().await.unwrap();
    let sent: Value = serde_json::from_slice(&reqs[0].body).unwrap();
    sent["options"]["num_predict"].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_with_no_max_tokens_sends_the_bounded_num_predict() {
    assert_eq!(sent_num_predict("npd", json!({})).await, json!(260_000));
    // the chat's own max_tokens is ollama's num_predict, above or below the default
    assert_eq!(
        sent_num_predict("npw", json!({"max_tokens": 200})).await,
        json!(200)
    );
    assert_eq!(
        sent_num_predict("npx", json!({"max_tokens": 40000})).await,
        json!(40000)
    );
}

#[tokio::test]
async fn list_models_is_unknown_type() {
    // `list_models` is not a verb of this backend, so a model that read it off
    // `reflect` would be taught a probe that does not exist — it is an unknown
    // type like any other.
    let tmp = TempDir::new().unwrap();
    let server = MockServer::start().await;
    let (kernel, backend) = mk_kernel(&tmp, "lm", &server.uri()).await;
    let reply = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(backend.clone(), json!({"type": "list_models"}))],
    )
    .await
    .remove(0)
    .result;
    assert!(
        reply["error"]
            .as_str()
            .is_some_and(|e| e.starts_with("unknown verb 'list_models'")),
        "{reply}"
    );
    assert_eq!(reply["reason"], json!("unhandled"));
    assert!(reply.get("models").is_none());
    // And it is gone from the verb menu the model reads.
    let reflect = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(backend, json!({"type": "reflect"}))],
    )
    .await
    .remove(0)
    .result;
    assert!(
        reflect["verbs"].get("list_models").is_none(),
        "{reflect:#?}"
    );
}

#[tokio::test]
async fn history_persists_and_round_trips() {
    let tmp = TempDir::new().unwrap();
    let server = MockServer::start().await;
    // An answer with no call is re-asked (#795), so the mock's answer ends with `done`.
    let ack = ndjson_body(&[
        json!({"message": {"content": "ack"}, "done": true}),
    ]);
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(ResponseTemplate::new(200).set_body_string(ack))
        .mount(&server)
        .await;

    let (kernel, backend) = mk_kernel(&tmp, "hist", &server.uri()).await;
    let chat_id = pair_chat(&kernel, &backend).await;
    let mut rx = rebind_backend_inbox(&kernel, &chat_id);
    let client_id = "browser_hist";
    let _reply = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            pair_chat(&kernel, &backend).await,
            json!({"type": "send", "text": "ping", "client_id": client_id}),
        )],
    )
    .await
    .remove(0)
    .result;
    // One generation, so one status `done` event; it is emitted before the pass's
    // rows are saved, so then wait for the store itself to hold both rows.
    let chat = pair_chat(&kernel, &backend).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let mut dones = 0;
    let mut events: Vec<Value> = Vec::new();
    let mut rows = Vec::new();
    loop {
        while let Some(v) = rx.try_recv() {
            if v.payload.get("type").and_then(Value::as_str) == Some("status")
                && v.payload.get("phase").and_then(Value::as_str) == Some("done")
            {
                dones += 1;
            }
            events.push(v.into_payload());
        }
        if dones >= 1 {
            rows = fantastic_kernel::test_support::as_agent(
                chat.clone(),
                fantastic_ai::memory::load_history(&chat, &kernel, true),
            )
            .await
            .expect("store read");
            if rows.len() >= 2 {
                break;
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the chain did not end: {dones} done events, {} rows in the store: {events:#?} {rows:#?}",
            rows.len()
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    let h = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            pair_chat(&kernel, &backend).await,
            json!({"type": "history"}),
        )],
    )
    .await
    .remove(0)
    .result;
    let digest = h["rows"].as_array().expect("rows array");
    assert!(digest.len() >= 2, "expected >=2 rows, got {digest:#?}");
    assert_eq!(digest[0]["role"], "user");
    assert_eq!(digest[0]["head"], "ping");
    assert_eq!(digest[1]["role"], "assistant");
    assert_eq!(
        digest[1]["head"],
        "ack"
    );

    // The rows live in the CHAT's memory store (`memory_store_id`) — the chat's id IS
    // the conversation's; the provider and the kernel keep none.
    let none = fantastic_kernel::test_support::as_agent(
        backend.clone(),
        fantastic_ai::memory::load_history(&backend, &kernel, true),
    )
    .await
    .expect("store read");
    assert!(
        none.is_empty(),
        "the provider holds no conversation: {none:#?}"
    );
    // two rows: the ping and the answer
    assert_eq!(rows.len(), 2, "one row per message: {rows:#?}");
    assert_eq!(rows[0]["content"], "ping");
    assert_eq!(
        rows[1]["content"],
        "ack"
    );
    assert!(
        !tmp.path()
            .join(".fantastic")
            .join(format!("agents/{backend}"))
            .exists(),
        "the backend wrote a conversation sidecar on its own leg"
    );
    assert!(
        !kernel.exists(format!("{backend}_chat").as_str()),
        "the `<self>_chat` child must be gone"
    );
}

/// A connection that never opens is the link failing, not the model: it must be
/// marked transport so the retry loop can take it.
#[tokio::test]
async fn an_unreachable_endpoint_is_a_transport_failure() {
    let p = OllamaProvider {
        endpoint: "http://127.0.0.1:1/api/chat".to_string(),
        model: "test-model".to_string(),
        temperature: None,
        sampling: Default::default(),
        num_ctx: None,
        num_predict: None,
        effort: None,
        key: Arc::new(crate::tests_server::NoKey),
        report: Default::default(),
        usage: Default::default(),
        stream_idle: fantastic_ai::provider::stream_idle_of(&serde_json::Map::new()),
    };
    let err = match p
        .chat(&[json!({"role": "user", "content": "hi"})], None)
        .await
    {
        Ok(_) => panic!("chat must fail against a closed port"),
        Err(e) => e,
    };
    assert!(err.is_transient(), "expected transport: {}", err.message);
}

/// NO guessy default: an empty model never
/// reaches the wire — the request path fails loud, naming `model`.
#[tokio::test]
async fn an_empty_model_fails_loud_in_chat() {
    for m in [String::new()] {
        let p = OllamaProvider {
            endpoint: "http://127.0.0.1:1/api/chat".to_string(),
            model: m,
            temperature: None,
            sampling: Default::default(),
            num_ctx: None,
            num_predict: None,
            effort: None,
            key: Arc::new(crate::tests_server::NoKey),
            report: Default::default(),
            usage: Default::default(),
            stream_idle: fantastic_ai::provider::stream_idle_of(&serde_json::Map::new()),
        };
        let err = match p
            .chat(&[json!({"role": "user", "content": "hi"})], None)
            .await
        {
            Ok(_) => panic!("chat must refuse an unset/sentinel model"),
            Err(e) => e.message,
        };
        assert!(
            err.contains("ollama_backend: no `model` set") && err.contains("model=..."),
            "unexpected error: {err}"
        );
    }
}

#[tokio::test]
async fn reflect_extras_are_null_unless_set() {
    // `num_ctx`/`think` are null unless SET on the record
    // (the sampling is each chat's, #632). They
    // land AFTER `generating`, exactly as `out.update(extra)` does.
    let tmp = TempDir::new().unwrap();
    let server = MockServer::start().await;
    let (kernel, backend) = mk_kernel(&tmp, "rx", &server.uri()).await;
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(backend.clone(), json!({"type": "reflect"}))],
    )
    .await
    .remove(0)
    .result;
    let keys: Vec<String> = r.as_object().unwrap().keys().take(10).cloned().collect();
    assert_eq!(
        keys,
        vec![
            "id",
            "sentence",
            "model",
            "endpoint",
            "context_window",
            "context_strategy",
            "memory_store_id",
            "credentials",
            "generating",
            "num_ctx",
        ]
        .into_iter()
        .map(String::from)
        .collect::<Vec<_>>(),
        "{r:#?}"
    );
    assert_eq!(r["sentence"], crate::MAN);
    assert_eq!(r["num_ctx"], Value::Null);

    // Set them: what the record names is shown as it is.
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "update_agent", "id": backend.as_str(),
                   "num_ctx": 4096}),
        )],
    )
    .await;
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(backend, json!({"type": "reflect"}))],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["num_ctx"], 4096);
}

/// THE EFFORT (#965) on ollama, per call form (a pass, and a side call bounded by its own
/// `max_tokens`): `think` is ollama's one reasoning control, a toggle, so `low` lands as
/// `think: false` and every higher level as `think: true`; no effort sends no `think`.
#[tokio::test]
async fn each_effort_lands_as_the_think_toggle() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(ResponseTemplate::new(200).set_body_string(ndjson_body(&[
            json!({"message": {"content": "ok"}, "done": true}),
        ])))
        .mount(&server)
        .await;
    let efforts = [
        None,
        Some(Effort::Low),
        Some(Effort::Medium),
        Some(Effort::High),
        Some(Effort::Max),
    ];
    for effort in efforts {
        let p = OllamaProvider {
            endpoint: server.uri(),
            model: "test-model".to_string(),
            temperature: None,
            sampling: Default::default(),
            num_ctx: None,
            num_predict: None,
            effort,
            key: Arc::new(crate::tests_server::NoKey),
            report: Default::default(),
            usage: Default::default(),
            stream_idle: fantastic_ai::provider::stream_idle_of(&serde_json::Map::new()),
        };
        for bound in [None, Some(200)] {
            let mut s = p
                .chat(&[json!({"role": "user", "content": "hi"})], bound)
                .await
                .expect("pass");
            while s.next().await.is_some() {}
        }
    }
    let thinks: Vec<Value> = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|r| {
            serde_json::from_slice::<Value>(&r.body)
                .unwrap()
                .get("think")
                .cloned()
                .unwrap_or(Value::Null)
        })
        .collect();
    let f = json!(false);
    let t = json!(true);
    assert_eq!(
        thinks,
        vec![
            Value::Null,
            Value::Null,
            f.clone(),
            f,
            t.clone(),
            t.clone(),
            t.clone(),
            t.clone(),
            t.clone(),
            t
        ]
    );
}

/// The handler's `{name}: unknown type {t!r}`: the repr uses single
/// quotes, and `shutdown` is NOT in the VERBS map, so it is unknown like
/// anything else. The prefix is the BACKEND's name, `ollama_backend:`.
#[tokio::test]
async fn unknown_type_uses_single_quote_repr_and_shutdown_is_unknown() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "unk", "http://127.0.0.1:1").await;
    for (verb, want) in [("garbage", "unknown verb 'garbage'; ")] {
        let r = fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(agent.clone(), json!({"type": verb}))],
        )
        .await
        .remove(0)
        .result;
        assert!(
            r["error"].as_str().is_some_and(|e| e.starts_with(want)),
            "{r}"
        );
    }
    // `shutdown` is no verb of this bundle: refused like any unknown one
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(agent.clone(), json!({"type": "shutdown"}))],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["reason"], "unhandled");
}

/// PROVIDER-REPORTED USAGE off the NDJSON stream: `prompt_eval_count` calibrates
/// ai_core's estimate, and `done_reason: length` is the output stopping AT its
/// bound (`max_tokens`) — what a fold reads to refuse a cut summary.
#[test]
fn ndjson_usage_reports_prompt_tokens_and_a_cut_as_max_tokens() {
    let report = fantastic_ai::provider::ReportCell::default();
    let counts = fantastic_ai::usage::Counter::default();
    note_usage(
        &json!({"message": {"content": "x"}, "done": false}),
        &report,
        &counts,
    );
    assert_eq!(report.lock().unwrap().prompt_tokens, None);
    note_usage(
        &json!({"done": true, "done_reason": "length", "prompt_eval_count": 321}),
        &report,
        &counts,
    );
    let r = report.lock().unwrap().clone();
    assert_eq!(r.prompt_tokens, Some(321));
    assert_eq!(r.stop_reason.as_deref(), Some("max_tokens"));
    note_usage(
        &json!({"done": true, "done_reason": "stop"}),
        &report,
        &counts,
    );
    assert_eq!(report.lock().unwrap().stop_reason.as_deref(), Some("stop"));
}

// ─── a raw HTTP/1.1 stub ────────────────────────────────────────────────────
//
// The mock-server crates always answer with a COMPLETE body; the behaviours
// pinned below need a body CUT mid-stream, the raw request head (headers as
// sent), and a count of TCP connections (the client must not pool).

/// What the stub saw: every request head, in order, and how many connections.
#[derive(Clone, Default)]
struct RawLog {
    heads: Arc<std::sync::Mutex<Vec<String>>>,
    conns: Arc<std::sync::atomic::AtomicUsize>,
}

impl RawLog {
    fn heads(&self) -> Vec<String> {
        self.heads.lock().unwrap().clone()
    }
    fn conns(&self) -> usize {
        self.conns.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// Answer request `n` (counted across connections) with `script(n)`: the raw
/// bytes to write and whether to close the connection after them. A connection
/// left open serves its next request (HTTP/1.1 keep-alive).
async fn raw_stub(script: fn(usize) -> (Vec<u8>, bool)) -> (u16, RawLog) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let log = RawLog::default();
    let srv = log.clone();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            srv.conns.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let log = srv.clone();
            tokio::spawn(async move {
                let mut buf: Vec<u8> = Vec::new();
                let mut chunk = [0u8; 8192];
                loop {
                    let head = loop {
                        let end = buf.windows(4).position(|w| w == b"\r\n\r\n").map(|p| p + 4);
                        if let Some(h) = end {
                            let head = String::from_utf8_lossy(&buf[..h]).to_string();
                            let len: usize = head
                                .to_ascii_lowercase()
                                .split("content-length:")
                                .nth(1)
                                .and_then(|t| t.split("\r\n").next())
                                .and_then(|t| t.trim().parse().ok())
                                .unwrap_or(0);
                            if buf.len() >= h + len {
                                buf.drain(..h + len);
                                break head;
                            }
                        }
                        match sock.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    };
                    let n = {
                        let mut heads = log.heads.lock().unwrap();
                        heads.push(head);
                        heads.len() - 1
                    };
                    let (out, close) = script(n);
                    let _ = sock.write_all(&out).await;
                    let _ = sock.flush().await;
                    if close {
                        let _ = sock.shutdown().await;
                        return;
                    }
                }
            });
        }
    });
    (port, log)
}

/// A 200 whose `Content-Length` promises far more than `body` — the client reads
/// `body`, then the connection closes: a transport error MID-STREAM.
fn cut_response(content_type: &str, body: &str) -> (Vec<u8>, bool) {
    (
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\r\n{body}",
            body.len() + 4096
        )
        .into_bytes(),
        true,
    )
}

/// A complete 200, connection kept alive.
fn full_response(content_type: &str, body: &str) -> (Vec<u8>, bool) {
    (
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .into_bytes(),
        false,
    )
}

/// Send one message, wait until every agent is quiet, and return the ack.
async fn send_once(kernel: &Arc<Kernel>, backend: &AgentId, client: &str) -> Value {
    let chat = pair_chat(kernel, backend).await;
    let ack = fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(
            chat,
            json!({"type": "send", "text": "hi", "client_id": client}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(ack["accepted"], json!(true), "{ack}");
    assert!(
        fantastic_ai::state::settle(kernel, Duration::from_secs(20)).await,
        "the agents never went quiet"
    );
    ack
}

/// The chat's conversation rows, as it holds them.
async fn chat_rows(kernel: &Arc<Kernel>, backend: &AgentId) -> Vec<Value> {
    let chat = pair_chat(kernel, backend).await;
    let r = fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(chat, json!({"type": "rows"}))],
    )
    .await
    .remove(0)
    .result;
    r["rows"].as_array().cloned().unwrap_or_default()
}

/// The content of the chat's newest assistant row: its last pass's answer.
async fn last_answer(kernel: &Arc<Kernel>, backend: &AgentId) -> String {
    chat_rows(kernel, backend)
        .await
        .iter()
        .rev()
        .find(|r| r["role"] == "assistant")
        .and_then(|r| r["content"].as_str())
        .unwrap_or_default()
        .to_string()
}

/// The contents of the chat's error rows: each failed pass's.
async fn error_rows(kernel: &Arc<Kernel>, backend: &AgentId) -> Vec<String> {
    chat_rows(kernel, backend)
        .await
        .iter()
        .filter(|r| r["kind"] == "error")
        .filter_map(|r| r["content"].as_str().map(str::to_string))
        .collect()
}

/// #970: a pass is priced at the record's `prices` from the counts ollama reports
/// (a dated model takes its undated id's entry): uncached + output = the total, by hand.
/// A record without `prices` makes the pass unpriced, never $0.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pass_is_priced_at_the_records_prices_and_unpriced_without_them() {
    async fn answer_row(tag: &str, extra: Value) -> Value {
        let server = MockServer::start().await;
        let body = ndjson_body(&[
            json!({"message": {"content": "ok"},
                                        "done": true, "prompt_eval_count": 1000, "eval_count": 200}),
        ]);
        Mock::given(method("POST"))
            .and(path("/api/chat"))
            .respond_with(ResponseTemplate::new(200).set_body_string(body))
            .mount(&server)
            .await;
        let tmp = TempDir::new().unwrap();
        let (kernel, backend) = mk_kernel_with(&tmp, tag, &server.uri(), extra).await;
        let chat = pair_chat(&kernel, &backend).await;
        fantastic_ai_core::never_ask_again(&kernel, &chat).await;
        send_once(&kernel, &backend, "c_cost").await;
        let rows = chat_rows(&kernel, &backend).await;
        let row = rows
            .iter()
            .rev()
            .find(|r| r["role"] == "assistant")
            .cloned()
            .expect("an answer row");
        let total = &row["attributes"]["used"]["pass"]["total"];
        assert_eq!(
            (total["prompt"].clone(), total["completion"].clone()),
            (json!(1000), json!(200)),
            "{row}"
        );
        row["attributes"]["cost"].clone()
    }
    let cost = answer_row(
        "cost",
        json!({"model": "test-model-20261201", "prices": {"test-model": {"input": 3.0, "output": 15.0}}}),
    )
    .await;
    // by hand: 1000 * 3 + 200 * 15 = 6000 per million
    let usd = |k: &str| cost[k].as_f64().unwrap_or(f64::NAN);
    assert!((usd("uncached_usd") - 0.003).abs() < 1e-12, "{cost}");
    assert!((usd("output_usd") - 0.003).abs() < 1e-12, "{cost}");
    assert_eq!(
        (
            cost["cache_write_usd"].clone(),
            cost["cache_read_usd"].clone()
        ),
        (json!(0.0), json!(0.0)),
        "{cost}"
    );
    let parts =
        usd("uncached_usd") + usd("cache_write_usd") + usd("cache_read_usd") + usd("output_usd");
    assert!(
        (usd("usd") - parts).abs() < 1e-15 && (usd("usd") - 0.006).abs() < 1e-12,
        "{cost}"
    );
    assert!(
        (cost["running"]["usd"].as_f64().unwrap() - 0.006).abs() < 1e-12,
        "{cost}"
    );
    let none = answer_row("nocost", json!({})).await;
    assert_eq!(none["unpriced"], json!(true), "{none}");
    assert!(
        none.get("usd").is_none() && none["running"].get("usd").is_none(),
        "never $0: {none}"
    );
}

/// #970: the `usage` verb counts the passes this kernel ran (the counts ollama reports),
/// priced at the record's `prices` (a dated model takes its undated id's entry); `reset`
/// answers the counts, then zeroes them, and the next pass counts from zero. A record
/// without `prices` answers the counts alone, never $0; one that prices other models
/// names this one unpriced.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_usage_verb_counts_the_passes_priced_and_reset_zeroes_them() {
    let server = MockServer::start().await;
    let body = ndjson_body(&[
        json!({"message": {"content": "ok"},
                                    "done": true, "prompt_eval_count": 1000, "eval_count": 200}),
    ]);
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(ResponseTemplate::new(200).set_body_string(body))
        .mount(&server)
        .await;
    async fn usage(kernel: &Arc<Kernel>, backend: &AgentId, payload: Value) -> Value {
        fantastic_kernel::test_support::send_settled(
            kernel,
            vec![Item::new(backend.clone(), payload)],
        )
        .await
        .remove(0)
        .result
    }
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel_with(
        &tmp,
        "usage",
        &server.uri(),
        json!({"model": "test-model-20261201", "prices": {"test-model": {"input": 3.0, "output": 15.0}}}),
    )
    .await;
    assert_eq!(
        usage(&kernel, &backend, json!({"type": "usage"})).await["requests"],
        json!(0)
    );
    let chat = pair_chat(&kernel, &backend).await;
    fantastic_ai_core::never_ask_again(&kernel, &chat).await;
    send_once(&kernel, &backend, "c_u").await;
    send_once(&kernel, &backend, "c_u").await;
    let u = usage(&kernel, &backend, json!({"type": "usage"})).await;
    assert_eq!(
        (
            u["requests"].clone(),
            u["prompt_tokens"].clone(),
            u["output_tokens"].clone()
        ),
        (json!(2), json!(2000), json!(400)),
        "{u}"
    );
    // by hand: 2000 * 3 + 400 * 15 = 12000 per million
    let usd = |k: &str| u[k].as_f64().unwrap_or(f64::NAN);
    assert!((usd("uncached_usd") - 0.006).abs() < 1e-12, "{u}");
    assert!((usd("output_usd") - 0.006).abs() < 1e-12, "{u}");
    assert_eq!(
        (u["cache_write_usd"].clone(), u["cache_read_usd"].clone()),
        (json!(0.0), json!(0.0)),
        "{u}"
    );
    assert!((usd("cost_usd") - 0.012).abs() < 1e-12, "{u}");
    assert_eq!(
        usage(&kernel, &backend, json!({"type": "usage", "reset": true})).await,
        u
    );
    assert_eq!(
        usage(&kernel, &backend, json!({"type": "usage"})).await["requests"],
        json!(0)
    );
    send_once(&kernel, &backend, "c_u").await;
    let after = usage(&kernel, &backend, json!({"type": "usage"})).await;
    assert_eq!(
        (after["requests"].clone(), after["prompt_tokens"].clone()),
        (json!(1), json!(1000)),
        "{after}"
    );
    let bad = usage(&kernel, &backend, json!({"type": "usage", "reset": "yes"})).await;
    assert_eq!(bad["arg"], json!("reset"), "{bad}");
    // no prices: the counts alone, never $0
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel_with(&tmp, "usage_none", &server.uri(), json!({})).await;
    let chat = pair_chat(&kernel, &backend).await;
    fantastic_ai_core::never_ask_again(&kernel, &chat).await;
    send_once(&kernel, &backend, "c_n").await;
    let n = usage(&kernel, &backend, json!({"type": "usage"})).await;
    assert_eq!(
        (
            n["requests"].clone(),
            n["input_tokens"].clone(),
            n["prompt_tokens"].clone(),
            n["output_tokens"].clone()
        ),
        (json!(1), json!(1000), json!(1000), json!(200)),
        "{n}"
    );
    assert!(
        n.get("cost_usd").is_none() && n.get("unpriced_models").is_none(),
        "{n}"
    );
    assert_eq!(n["by_model"]["test-model"]["requests"], json!(1), "{n}");
    let agents: i64 = n["by_agent"]
        .as_object()
        .unwrap()
        .values()
        .map(|a| a["output"].as_i64().unwrap())
        .sum();
    assert_eq!(agents, 200, "the calling chat carries the pass: {n}");
    // prices for other models only: this one is named unpriced
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel_with(
        &tmp,
        "usage_other",
        &server.uri(),
        json!({"prices": {"llama-9": {"input": 1.0, "output": 1.0}}}),
    )
    .await;
    send_once(&kernel, &backend, "c_o").await;
    let o = usage(&kernel, &backend, json!({"type": "usage"})).await;
    assert!(o.get("cost_usd").is_none(), "{o}");
    assert_eq!(o["unpriced_models"], json!(["test-model"]), "{o}");
}

/// The mid-stream transport error is raised with THIS backend's own wording
/// (`ollama: stream error: <reqwest's text>`), not the SSE backends' `stream:`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_body_cut_mid_stream_raises_in_ollamas_words() {
    let (port, _log) = raw_stub(|_| {
        cut_response(
            "application/x-ndjson",
            "{\"message\":{\"content\":\"par\"}}\n",
        )
    })
    .await;
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "cut", &format!("http://127.0.0.1:{port}")).await;
    let _rx = rebind_backend_inbox(&kernel, &backend);
    send_once(&kernel, &backend, "c_cut").await;
    let errs = error_rows(&kernel, &backend).await;
    assert!(
        errs.iter()
            .any(|e| e.contains("ollama: stream error: error decoding response body")),
        "{errs:?}"
    );
}

/// A last NDJSON line with no trailing newline is still a line.
#[tokio::test]
async fn a_final_ndjson_line_without_a_newline_still_counts() {
    let think_open = fantastic_ai::grammar::Grammar::shipped().think_open();
    let think_close = fantastic_ai::grammar::Grammar::shipped().think_close();
    let tmp = TempDir::new().unwrap();
    let server = MockServer::start().await;
    let body = "{\"message\":{\"content\":\"Hello\"}}\n{\"message\":{\"content\":\" world\"},\"done\":true,\"done_reason\":\"stop\"}";
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(ResponseTemplate::new(200).set_body_string(body))
        .mount(&server)
        .await;
    let (kernel, backend) = mk_kernel(&tmp, "eofline", &server.uri()).await;
    let _rx = rebind_backend_inbox(&kernel, &backend);
    send_once(&kernel, &backend, "c_eof").await;
    assert_eq!(
        last_answer(&kernel, &backend).await,
        "Hello world"
    );
    // and a thinking-only pass (no newline) still closes its span once
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string("{\"message\":{\"thinking\":\"hm\"},\"done\":true}"),
        )
        .mount(&server)
        .await;
    let tmp2 = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp2, "eofthink", &server.uri()).await;
    let chat = pair_chat(&kernel, &backend).await;
    let mut rx = rebind_backend_inbox(&kernel, &chat);
    send_once(&kernel, &backend, "c_eof2").await;
    // a thinking-only answer says nothing: the pass fails after its
    // `empty_retries` (#1359); the chat's own stream shows the span, closed once
    let errs = error_rows(&kernel, &backend).await;
    assert!(
        errs.iter()
            .any(|e| e.contains("The answer held no text and no call")),
        "{errs:?} {:?}",
        chat_rows(&kernel, &backend).await
    );
    let evs = drain(&mut rx).await;
    let streamed: String = evs
        .iter()
        .filter(|e| e.get("type").and_then(Value::as_str) == Some("token"))
        .filter_map(|e| e.get("text").and_then(Value::as_str))
        .collect();
    assert!(
        streamed.starts_with(&format!("{think_open}hm{think_close}")),
        "{streamed:?}"
    );
}

/// The unknown-type reply, as TEXT — a bare `{error}`; key order is wire.
#[tokio::test]
async fn unknown_type_wire_shape_is_byte_exact() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "unkw", "http://127.0.0.1:1").await;
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(agent, json!({"type": "frob"}))],
    )
    .await
    .remove(0)
    .result;
    // the agent's own entry refuses: the verb it was asked, and what it answers
    assert_eq!(r["reason"], json!("unhandled"));
    assert_eq!(r["verb"], json!("frob"));
    let answers = "boot, complete, capabilities, models, set_default_model, usage, reflect";
    assert!(
        r["error"].as_str().is_some_and(|e| e.contains(answers)),
        "{r}"
    );
}

/// ollama builds a FRESH client per pass — two passes, two connections, even
/// though the stub keeps the first alive.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_pass_opens_its_own_connection() {
    let (port, log) = raw_stub(|_| {
        full_response(
            "application/x-ndjson",
            "{\"message\":{\"content\":\"ok\"},\"done\":true}\n",
        )
    })
    .await;
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "conn", &format!("http://127.0.0.1:{port}")).await;
    let _rx = rebind_backend_inbox(&kernel, &backend);
    let done = json!("ok");
    send_once(&kernel, &backend, "c1").await;
    assert_eq!(last_answer(&kernel, &backend).await, done.as_str().unwrap());
    send_once(&kernel, &backend, "c1").await;
    assert_eq!(last_answer(&kernel, &backend).await, done.as_str().unwrap());
    let heads = log.heads();
    assert!(heads.len() >= 2, "{heads:#?}");
    assert!(
        heads[0].starts_with("POST /api/chat HTTP/1.1\r\n"),
        "{heads:?}"
    );
    assert_eq!(log.conns(), heads.len(), "no pooled connection is reused");
}

/// The chat's `system_prompt` is refused AT THE WRITE unless it is a non-blank
/// string; null clears it.
#[tokio::test]
async fn a_bad_system_prompt_is_refused_at_the_write() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "sp", "http://127.0.0.1:1").await;
    let chat = pair_chat(&kernel, &backend).await;
    let write = |v: Value| {
        let kernel = Arc::clone(&kernel);
        let id = chat.as_str().to_string();
        async move {
            fantastic_kernel::test_support::send_settled(
                &kernel,
                vec![Item::new(
                    AgentId::from("kernel_state"),
                    json!({"type": "update_agent", "id": id, "system_prompt": v}),
                )],
            )
            .await
            .remove(0)
            .result
        }
    };
    // not text, empty or blank: refused by the record's declaration
    for bad in [json!(""), json!("   "), json!(7), json!(["x"])] {
        let r = write(bad.clone()).await;
        assert!(
            r["error"]
                .as_str()
                .is_some_and(|e| e.contains("system_prompt")),
            "{bad}: {r}"
        );
    }
    let r = write(json!("be terse")).await;
    assert!(r.get("error").is_none(), "{r}");
    let r = write(Value::Null).await;
    assert!(r.get("error").is_none(), "{r}");
}

/// A 200 whose body starts and then stops: the connection stays open, silent — the
/// stall under test. The client's read clock, not the connection, ends the pass.
fn quiet_response(content_type: &str, body: &str) -> (Vec<u8>, bool) {
    (
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\r\n{body}",
            body.len() + 4096
        )
        .into_bytes(),
        false,
    )
}

/// A stream that answers and then goes quiet fails once its idle window passes,
/// naming the stall, the seconds and the endpoint — it does not wait out the send
/// ceiling (#177).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stream_that_goes_quiet_fails_after_the_idle_window() {
    let (port, _log) = raw_stub(|_| {
        quiet_response(
            "application/x-ndjson",
            "{\"message\":{\"content\":\"par\"}}\n",
        )
    })
    .await;
    let tmp = TempDir::new().unwrap();
    let endpoint = format!("http://127.0.0.1:{port}");
    let (kernel, backend) = mk_kernel_with(
        &tmp,
        "quiet",
        &endpoint,
        json!({"stream_idle_seconds": 0.2}),
    )
    .await;
    let _rx = rebind_backend_inbox(&kernel, &backend);
    let started = std::time::Instant::now();
    send_once(&kernel, &backend, "c_quiet").await;
    assert!(
        started.elapsed() < Duration::from_secs(30),
        "{:?}",
        started.elapsed()
    );
    let errs = error_rows(&kernel, &backend).await;
    let err = errs
        .iter()
        .find(|e| e.contains("stream_stalled"))
        .map(String::as_str)
        .unwrap_or_default();
    assert!(err.contains("ollama_backend: stream_stalled"), "{err}");
    assert!(err.contains("sent no bytes for 0.2s"), "{err}");
    assert!(err.contains(&endpoint), "{err}");
}

/// Headers that never come are the same stall: the window runs from the request,
/// and the pass fails naming the stall, not a connect error (#177).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_endpoint_that_never_answers_fails_after_the_idle_window() {
    let (port, _log) = raw_stub(|_| (Vec::new(), false)).await;
    let tmp = TempDir::new().unwrap();
    let endpoint = format!("http://127.0.0.1:{port}");
    let (kernel, backend) = mk_kernel_with(
        &tmp,
        "silent",
        &endpoint,
        json!({"stream_idle_seconds": 0.2}),
    )
    .await;
    let _rx = rebind_backend_inbox(&kernel, &backend);
    send_once(&kernel, &backend, "c_silent").await;
    let errs = error_rows(&kernel, &backend).await;
    let err = errs
        .iter()
        .find(|e| e.contains("stream_stalled"))
        .map(String::as_str)
        .unwrap_or_default();
    assert!(err.contains("stream_stalled"), "{err}");
    assert!(err.contains("sent no bytes for 0.2s"), "{err}");
}

/// `stream_idle_seconds` is a positive number of seconds, refused at the write
/// otherwise, naming the field (#177).
#[test]
fn stream_idle_seconds_is_validated_at_the_write() {
    let meta = |v: Value| {
        let mut m = Map::new();
        m.insert("stream_idle_seconds".to_string(), v);
        m
    };
    let at_the_write = |v: Value| {
        fantastic_kernel::verbs::check_record(
            "update_agent",
            "ollama_backend",
            &meta(v),
            &fantastic_kernel::declared::record::RECORD,
            &RECORD,
        )
    };
    for bad in [json!(0), json!(-1), json!("soon"), json!(true)] {
        let refused = at_the_write(bad.clone()).expect_err("refused");
        assert_eq!(
            refused["arg"],
            json!("stream_idle_seconds"),
            "{bad}: {refused}"
        );
    }
    assert!(at_the_write(json!(2.5)).is_ok());
}

/// AN HTTP ERROR IS CLASSED BY THE SHARED CLASSIFIER: a refused key or an unknown
/// model (ollama's 404) no retry mends, a 503 is the link, a 400 is this request's own.
#[tokio::test]
async fn http_errors_are_classed_by_the_shared_classifier() {
    use fantastic_ai::provider::ErrorClass;
    use fantastic_kernel::refusal::{NOT_FOUND, UNAUTHORIZED};
    for (code, want) in [
        (401, ErrorClass::Permanent(UNAUTHORIZED)),
        (404, ErrorClass::Permanent(NOT_FOUND)),
        (500, ErrorClass::Transient),
        (503, ErrorClass::Transient),
        (400, ErrorClass::Pass),
    ] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/chat"))
            .respond_with(ResponseTemplate::new(code).set_body_string(r#"{"error": "no"}"#))
            .mount(&server)
            .await;
        let p = OllamaProvider {
            endpoint: server.uri(),
            model: "test-model".to_string(),
            temperature: None,
            sampling: Default::default(),
            num_ctx: None,
            num_predict: None,
            effort: None,
            key: Arc::new(crate::tests_server::NoKey),
            report: Default::default(),
            usage: Default::default(),
            stream_idle: fantastic_ai::provider::stream_idle_of(&serde_json::Map::new()),
        };
        let err = match p
            .chat(&[json!({"role": "user", "content": "hi"})], None)
            .await
        {
            Ok(_) => panic!("chat must refuse an HTTP {code}"),
            Err(e) => e,
        };
        assert_eq!(err.class, want, "HTTP {code}: {}", err.message);
        assert!(
            err.message.contains(&format!("status code: {code}")),
            "names the status: {}",
            err.message
        );
        assert_eq!(
            server.received_requests().await.unwrap().len(),
            1,
            "HTTP {code}"
        );
    }
}

/// A token streams, then the chunk `error` (issue #945): the errors raised.
fn error_after_tokens(error: Value) -> ProviderError {
    let mut wrap = ThinkWrap::new(fantastic_ai::grammar::Grammar::shipped());
    let mut out: VecDeque<Result<ProviderEvent, ProviderError>> = VecDeque::new();
    decode_chunk_into(&json!({"message": {"content": "par"}}), &mut wrap, &mut out);
    decode_chunk_into(&error, &mut wrap, &mut out);
    let errs: Vec<ProviderError> = out.into_iter().filter_map(Result::err).collect();
    assert_eq!(
        errs.len(),
        1,
        "an in-stream error line must raise one error, not end the stream as a finished answer"
    );
    errs.into_iter().next().unwrap()
}

#[test]
fn an_in_stream_error_line_is_a_transport_failure() {
    let e = error_after_tokens(json!({"error": "model runner has unexpectedly stopped"}));
    assert!(e.is_transient(), "{e}");
    assert!(
        e.message.contains("model runner has unexpectedly stopped"),
        "{e}"
    );
    assert!(e.message.contains("ollama: stream error"), "{e}");
}

/// THE OLD TOGGLE IS GONE (#965): an ollama record write carrying `think` is refused,
/// naming it; the chat's `effort` is the one control.
#[test]
fn a_record_with_the_old_think_field_is_refused_naming_it() {
    let r = fantastic_kernel::verbs::check_record(
        "update_agent",
        "ollama_backend",
        json!({"think": false}).as_object().unwrap(),
        &fantastic_kernel::declared::record::RECORD,
        &RECORD,
    );
    assert!(
        r.as_ref().is_err_and(|e| e.to_string().contains("think")),
        "{r:?}"
    );
}

/// The provider's ratatui view draws its default model and the models it lists, one read each.
#[test]
fn provider_ratatui_view_draws_default_and_models() {
    let source = fantastic_kernel::bundle::Handler::ratatui(
        &crate::OllamaBackendBundle,
        &serde_json::Map::new(),
    )
    .expect("a ratatui view");
    let view = fantastic_ratatui::parse(&source).expect("the view parses");
    assert!(view.subscribe.is_none(), "a provider holds no rows");
    let reads: Vec<&str> = view
        .blocks
        .iter()
        .filter_map(|b| b.read.as_ref().map(|r| r.verb.as_str()))
        .collect();
    assert_eq!(reads, ["capabilities", "models"]);
    let mut replies = fantastic_ratatui::Replies::new();
    replies.insert(
        "capabilities".into(),
        serde_json::json!({"model": "model_a", "capabilities": {}}),
    );
    replies.insert(
        "models".into(),
        serde_json::json!({"models": ["model_a", "model_b"], "default": "model_a"}),
    );
    let text = fantastic_ratatui::render_lines(&view, &replies, 40, 10).join("\n");
    for want in ["Default model", "default", "model_a", "model_b"] {
        assert!(text.contains(want), "{want} missing in:\n{text}");
    }
}

/// The errors a pass raises over the NDJSON `body`, and the request it sent, for a provider
/// with the record fields `extra`.
async fn pass_over(body: String, extra: Value) -> (Vec<ProviderError>, Value) {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(ResponseTemplate::new(200).set_body_string(body))
        .mount(&server)
        .await;
    let mut meta = json!({"endpoint": server.uri(), "model": "m"});
    for (k, v) in extra.as_object().cloned().unwrap() {
        meta[k] = v;
    }
    let p = build_provider_with(
        meta.as_object().cloned().unwrap(),
        Arc::new(crate::tests_server::NoKey),
        Default::default(),
    );
    let mut s = p
        .chat(&[json!({"role": "user", "content": "hi"})], None)
        .await
        .expect("pass");
    let mut errs = Vec::new();
    while let Some(ev) = s.next().await {
        errs.extend(ev.err());
    }
    let sent = server.received_requests().await.unwrap();
    (errs, serde_json::from_slice(&sent[0].body).unwrap())
}

/// A body that closes before its `done` line is a dropped LINK (#1320), never a finished answer.
#[tokio::test]
async fn a_stream_closed_before_done_is_a_link_failure() {
    let half = json!({"message": {"content": "half"}, "done": false});
    let (errs, _) = pass_over(ndjson_body(&[half.clone()]), json!({})).await;
    assert_eq!(errs.len(), 1, "{errs:?}");
    assert!(errs[0].is_transient(), "{errs:?}");
    let (errs, _) = pass_over(ndjson_body(&[half, json!({"done": true})]), json!({})).await;
    assert!(errs.is_empty(), "{errs:?}");
}

/// Every sampling knob ollama has an option for is in the request, under ollama's name (#1320).
#[tokio::test]
async fn every_sampling_knob_ollama_takes_is_sent() {
    let knobs = json!({"temperature": 1.0, "top_p": 0.99, "top_k": 40, "min_p": 0.05,
        "presence_penalty": 0.1, "frequency_penalty": 0.2, "repetition_penalty": 1.1,
        "seed": 7, "stop": ["END"], "max_tokens": 64});
    let (_, sent) = pass_over(ndjson_body(&[json!({"done": true})]), knobs).await;
    assert_eq!(
        sent["options"],
        json!({"temperature": 1.0, "top_p": 0.99, "top_k": 40, "min_p": 0.05,
            "presence_penalty": 0.1, "frequency_penalty": 0.2, "repeat_penalty": 1.1,
            "seed": 7, "stop": ["END"], "num_predict": 64}),
        "{sent}"
    );
}

/// A REQUEST CUT IN MID-STREAM (#1321) is a request: the server answered it, though its
/// usage, in the last piece of the stream, is never read.
#[tokio::test]
async fn a_request_cut_in_mid_stream_is_counted() {
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string("{\"message\":{\"content\":\"hi\"}}\n"),
        )
        .mount(&server)
        .await;
    let kernel = Arc::new(Kernel::new());
    let meta = json!({"endpoint": server.uri(), "model": "m"});
    let p = build_provider_with(
        meta.as_object().cloned().unwrap_or_default(),
        Arc::new(crate::tests_server::NoKey),
        fantastic_ai::usage::counter(&kernel, "cut"),
    );
    let msgs = [json!({"role": "user", "content": "hi"})];
    let mut s = p.chat(&msgs, None).await.map_err(|e| e.message).unwrap();
    assert!(s.next().await.is_some(), "its first text came");
    drop(s);
    let n = fantastic_ai::usage::now(&kernel, "cut", BACKEND);
    assert_eq!(n["requests"], json!(1), "{n}");
}

/// A 429 THAT STATES A WAIT carries it on the error (#1320): its `Retry-After` in seconds;
/// an answer with no such header, or an unreadable one, states none.
#[tokio::test]
async fn a_429_carries_the_wait_its_retry_after_states() {
    for (header, want) in [(Some("7"), Some(7)), (Some("soon"), None), (None, None)] {
        let server = MockServer::start().await;
        let mut answer = ResponseTemplate::new(429).set_body_string(r#"{"error": "busy"}"#);
        if let Some(h) = header {
            answer = answer.insert_header("retry-after", h);
        }
        Mock::given(method("POST"))
            .respond_with(answer)
            .mount(&server)
            .await;
        let meta = json!({"endpoint": server.uri(), "model": "test-model"});
        let p = build_provider_with(
            meta.as_object().cloned().unwrap(),
            Arc::new(crate::tests_server::NoKey),
            Default::default(),
        );
        let e = match p
            .chat(&[json!({"role": "user", "content": "hi"})], None)
            .await
        {
            Ok(_) => panic!("chat must refuse an HTTP 429"),
            Err(e) => e,
        };
        assert_eq!(
            (e.is_transient(), e.retry_after),
            (true, want),
            "{header:?}: {e}"
        );
    }
}

/// A MAIN PASS CUT AT ITS BOUND FAILS, NAMING THE CUT (#1320): `done_reason: length` on a
/// pass that named no bound of its own is the error every backend raises, marked to take
/// the text streamed before it; a side call that stopped at its own bound is its answer.
#[tokio::test]
async fn a_main_pass_cut_at_its_bound_fails_naming_it() {
    let server = MockServer::start().await;
    let body = concat!(
        r#"{"message": {"content": "Rivers form"}, "done": false}"#,
        "\n",
        r#"{"message": {"content": ""}, "done": true, "done_reason": "length"}"#,
        "\n"
    );
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_string(body))
        .mount(&server)
        .await;
    let meta = json!({"endpoint": server.uri(), "model": "test-model", "max_tokens": 16});
    let p = build_provider_with(
        meta.as_object().cloned().unwrap(),
        Arc::new(crate::tests_server::NoKey),
        Default::default(),
    );
    let mut ends = Vec::new();
    for bound in [None, Some(16)] {
        let mut s = match p
            .chat(&[json!({"role": "user", "content": "hi"})], bound)
            .await
        {
            Ok(s) => s,
            Err(e) => panic!("{}", e.message),
        };
        let (mut text, mut err) = (String::new(), None);
        while let Some(ev) = s.next().await {
            match ev {
                Ok(ProviderEvent::Token(t)) => text.push_str(&t),
                Err(e) => err = Some(e),
            }
        }
        assert_eq!(text, "Rivers form");
        ends.push(err);
    }
    let cut = ends[0].as_ref().expect("a cut main pass fails");
    assert!(cut.message.contains("cut at max_tokens=16"), "{cut}");
    assert!(cut.text.is_some() && !cut.is_transient());
    assert!(ends[1].is_none(), "a side call's own bound is no failure");
}

/// The provider's view for the page: the one every backend ships, told what this one needs.
#[test]
fn renderer_is_declared() {
    let source = fantastic_kernel::bundle::Handler::renderer(
        &crate::OllamaBackendBundle,
        &serde_json::Map::new(),
    )
    .expect("a renderer");
    assert!(
        source.contains("export function providerShape("),
        "{source}"
    );
    assert!(source.ends_with("export const mount = mountWith([\"endpoint\"]);\n"));
}
