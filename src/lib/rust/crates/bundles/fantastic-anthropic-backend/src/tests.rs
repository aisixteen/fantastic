//! anthropic_backend tests.

use super::*;
use base64::Engine as _;
use fantastic_ai::credentials::CredentialError;
use fantastic_kernel::{Agent, Item};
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

const MODEL: &str = "claude-test-5";

struct NoKey;
#[async_trait]
impl KeySource for NoKey {
    async fn key(&self, _e: &str) -> Result<Option<String>, CredentialError> {
        Ok(None)
    }
}

struct Key;
#[async_trait]
impl KeySource for Key {
    async fn key(&self, _e: &str) -> Result<Option<String>, CredentialError> {
        Ok(Some("sk-test".into()))
    }
}

fn sse(events: &[Value]) -> String {
    events
        .iter()
        .map(|e| format!("event: {}\ndata: {e}\n\n", e["type"].as_str().unwrap_or("")))
        .collect()
}

fn text(t: &str) -> Value {
    json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": t}})
}

fn think(t: &str) -> Value {
    json!({"type": "content_block_delta", "index": 0, "delta": {"type": "thinking_delta", "thinking": t}})
}

fn start() -> Value {
    json!({"type": "message_start", "message": {"usage": {"input_tokens": 100, "cache_read_input_tokens": 20}}})
}

fn stop(reason: &str) -> [Value; 2] {
    [
        json!({"type": "message_delta", "delta": {"stop_reason": reason}, "usage": {"output_tokens": 5}}),
        json!({"type": "message_stop"}),
    ]
}

async fn api(status: u16, body: String) -> (MockServer, String) {
    let srv = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(ResponseTemplate::new(status).set_body_raw(body, "text/event-stream"))
        .mount(&srv)
        .await;
    let ep = format!("{}/v1/messages", srv.uri());
    (srv, ep)
}

/// The first error a pass raises, whether the provider refuses at the send
/// or the stream fails mid-answer (#198).
async fn pass_error(p: &AnthropicProvider) -> ProviderError {
    let msgs = [json!({"role": "user", "content": "hi"})];
    match p.chat(&msgs, None).await {
        Err(e) => e,
        Ok(mut s) => {
            while let Some(ev) = futures_util::StreamExt::next(&mut s).await {
                if let Err(e) = ev {
                    return e;
                }
            }
            panic!("the pass raised no error");
        }
    }
}

#[tokio::test]
async fn connect_failure_is_transport() {
    let p = provider("http://127.0.0.1:1/v1/messages", Arc::new(Key));
    assert!(pass_error(&p).await.is_transient());
}

#[tokio::test]
async fn http_529_is_transport() {
    let (_srv, ep) = api(529, String::new()).await;
    let p = provider(&ep, Arc::new(Key));
    assert!(pass_error(&p).await.is_transient());
}

#[tokio::test]
async fn http_500_is_transport_and_names_the_status() {
    let (_srv, ep) = api(500, "overloaded".into()).await;
    let p = provider(&ep, Arc::new(Key));
    let e = pass_error(&p).await;
    assert!(e.is_transient(), "{e}");
    assert!(e.message.contains("HTTP 500"), "{}", e.message);
}

#[tokio::test]
async fn http_400_is_not_transport() {
    let (_srv, ep) = api(400, "bad request".into()).await;
    let p = provider(&ep, Arc::new(Key));
    assert!(!pass_error(&p).await.is_transient());
}

fn provider(endpoint: &str, key: Arc<dyn KeySource>) -> AnthropicProvider {
    provider_idle(
        endpoint,
        key,
        fantastic_ai::provider::stream_idle_of(&serde_json::Map::new()),
    )
}

/// The provider with a chosen read clock — a stall test shortens it.
fn provider_idle(
    endpoint: &str,
    key: Arc<dyn KeySource>,
    stream_idle: Duration,
) -> AnthropicProvider {
    AnthropicProvider {
        endpoint: endpoint.to_string(),
        model: MODEL.into(),
        key,
        max_tokens: 8000,
        temperature: None,
        sampling: Map::new(),
        effort: None,
        thinking_display: None,
        usage: Arc::new(Mutex::new(Usage::default())),
        base: Arc::new(Mutex::new(Usage::default())),
        usage_file: None,
        kernel: Arc::new(Kernel::new()),
        report: ReportCell::default(),
        stream_idle,
        long_context_tokens: None,
        usage_log: None,
        file_bridge_id: None,
        agent_id: "a1".into(),
        caller: None,
    }
}

/// A fake endpoint on a local socket: it reads the request, answers with `body`
/// as a chunked SSE response (or, with `None`, never answers at all), then holds
/// the connection open and sends nothing more. The hold is the stall under test;
/// the caller aborts the returned task when it is done.
async fn stalling_endpoint(body: Option<String>) -> (String, tokio::task::JoinHandle<()>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let task = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.expect("accept");
        let mut req = vec![0u8; 65536];
        let _ = sock.read(&mut req).await;
        if let Some(body) = body {
            let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\
                        transfer-encoding: chunked\r\n\r\n";
            sock.write_all(head.as_bytes()).await.expect("head");
            let chunk = format!("{:x}\r\n{body}\r\n", body.len());
            sock.write_all(chunk.as_bytes()).await.expect("chunk");
        }
        // Held open, silent — longer than any idle window a test uses.
        tokio::time::sleep(Duration::from_secs(600)).await;
    });
    (format!("http://{addr}/v1/messages"), task)
}

async fn drain(p: &AnthropicProvider, max_tokens: Option<i64>) -> Result<String, String> {
    let mut s = p
        .chat(&[json!({"role": "user", "content": "hi"})], max_tokens)
        .await
        .map_err(|e| e.message)?;
    let mut out = String::new();
    while let Some(ev) = s.next().await {
        match ev {
            Ok(ProviderEvent::Token(t)) => out.push_str(&t),
            Err(e) => return Err(e.message),
        }
    }
    Ok(out)
}

#[test]
fn system_is_one_string_and_messages_of_one_role_merge() {
    let (system, messages) = to_messages(&[
        json!({"role": "system", "content": "a"}),
        json!({"role": "user", "content": "u1"}),
        json!({"role": "system", "content": "b"}),
        json!({"role": "user", "content": "u2"}),
        json!({"role": "assistant", "content": "x"}),
    ]);
    assert_eq!(system, "a\n\nb");
    assert_eq!(
        messages,
        vec![
            json!({"role": "user", "content": "u1\n\nu2"}),
            json!({"role": "assistant", "content": "x"}),
        ]
    );
}

#[test]
fn the_body_sends_no_tools_and_only_what_the_record_set() {
    let mut p = provider("http://x/v1/messages", Arc::new(NoKey));
    let b = p.body(
        &[
            json!({"role": "system", "content": "s"}),
            json!({"role": "user", "content": "hi"}),
        ],
        None,
    );
    assert_eq!(
        b,
        json!({"model": MODEL, "max_tokens": 8000, "messages": [{"role": "user", "content": "hi"}],
               "stream": true, "system": "s"})
    );
    p.temperature = Some(0.2);
    let b = p.body(&[json!({"role": "user", "content": "hi"})], None);
    assert_eq!(b["temperature"], json!(0.2));
    let b = p.body(&[json!({"role": "user", "content": "hi"})], Some(1500));
    assert_eq!(b["max_tokens"], json!(1500));
    assert!(b.get("thinking").is_none());
}

/// THE EFFORT (#965) on the API, per call form (a pass, and a side call bounded by its own
/// `max_tokens`): each level lands as `output_config.effort`, one to one, beside the
/// provider's thinking mode (`thinking_display`) and never in place of it. No effort sends
/// none. The API takes no thinking budget, so the harness cuts a pass's thinking at its
/// cap (#782).
#[test]
fn each_effort_lands_as_output_config_effort() {
    let msgs = [json!({"role": "user", "content": "hi"})];
    for (e, wire) in [
        (Effort::Low, "low"),
        (Effort::Medium, "medium"),
        (Effort::High, "high"),
        (Effort::Max, "max"),
    ] {
        for bound in [None, Some(1500)] {
            let mut p = provider("http://x/v1/messages", Arc::new(NoKey));
            p.effort = Some(e);
            let b = p.body(&msgs, bound);
            assert_eq!(
                b["output_config"],
                json!({"effort": wire}),
                "{bound:?}: {b}"
            );
            assert!(
                b.get("thinking").is_none(),
                "no thinking mode on the provider: {b}"
            );
            p.thinking_display = Some("summarized".into());
            let b = p.body(&msgs, bound);
            assert_eq!(
                b["output_config"],
                json!({"effort": wire}),
                "{bound:?}: {b}"
            );
            assert_eq!(
                b["thinking"],
                json!({"type": "adaptive", "display": "summarized"}),
                "{b}"
            );
        }
    }
    let p = provider("http://x/v1/messages", Arc::new(NoKey));
    assert!(
        !p.enforces_thinking_budget(),
        "the harness cuts the thinking"
    );
}

/// THE CHAT'S EFFORT rides its request through `complete` (#965): the paired chat's
/// `effort` reaches the API as `output_config.effort`; a chat that sets none sends none.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_chats_effort_rides_the_request() {
    let b = sent_body(MODEL, json!({}), 64000, json!({"effort": "max"})).await;
    assert_eq!(b["output_config"], json!({"effort": "max"}), "{b}");
    let b = sent_body(MODEL, json!({}), 64000, json!({})).await;
    assert!(
        b.get("output_config").is_none() && b.get("thinking").is_none(),
        "{b}"
    );
}

#[tokio::test]
async fn the_key_rides_as_x_api_key_only_when_named() {
    let mut events = vec![start(), text("ok")];
    events.extend(stop("end_turn"));
    let (srv, ep) = api(200, sse(&events)).await;
    drain(&provider(&ep, Arc::new(Key)), None)
        .await
        .expect("pass");
    drain(&provider(&ep, Arc::new(NoKey)), None)
        .await
        .expect("pass");
    let reqs = srv.received_requests().await.unwrap_or_default();
    assert_eq!(
        reqs[0]
            .headers
            .get("x-api-key")
            .and_then(|v| v.to_str().ok()),
        Some("sk-test")
    );
    assert_eq!(
        reqs[0]
            .headers
            .get("anthropic-version")
            .and_then(|v| v.to_str().ok()),
        Some(ANTHROPIC_VERSION)
    );
    assert!(reqs[1].headers.get("x-api-key").is_none());
    let body: Value = serde_json::from_slice(&reqs[0].body).unwrap();
    assert!(body.get("tools").is_none());
}

#[tokio::test]
async fn the_thought_is_wrapped_once_and_the_usage_reported() {
    let think_open = fantastic_ai::grammar::Grammar::shipped().think_open();
    let think_close = fantastic_ai::grammar::Grammar::shipped().think_close();
    let mut events = vec![start(), think("let me "), think("see"), text("done")];
    events.extend(stop("end_turn"));
    let (_srv, ep) = api(200, sse(&events)).await;
    let p = provider(&ep, Arc::new(NoKey));
    assert_eq!(
        drain(&p, None).await,
        Ok(format!("{think_open}let me see{think_close}done"))
    );
    let r = p.report();
    assert_eq!(
        (r.prompt_tokens, r.stop_reason.as_deref()),
        (Some(120), Some("end_turn"))
    );
}

/// A thinking content block: its start (empty text), the deltas, its signature, its stop.
fn thought_block(index: i64, deltas: &[&str]) -> Vec<Value> {
    let mut ev = vec![
        json!({"type": "content_block_start", "index": index, "content_block": {"type": "thinking", "thinking": ""}}),
    ];
    for t in deltas {
        ev.push(json!({"type": "content_block_delta", "index": index, "delta": {"type": "thinking_delta", "thinking": t}}));
    }
    ev.push(json!({"type": "content_block_delta", "index": index, "delta": {"type": "signature_delta", "signature": "c2ln"}}));
    ev.push(json!({"type": "content_block_stop", "index": index}));
    ev
}

/// A text content block holding `t`.
fn text_block(index: i64, t: &str) -> Vec<Value> {
    vec![
        json!({"type": "content_block_start", "index": index, "content_block": {"type": "text", "text": ""}}),
        json!({"type": "content_block_delta", "index": index, "delta": {"type": "text_delta", "text": t}}),
        json!({"type": "content_block_stop", "index": index}),
    ]
}

/// A MODEL THINKING BY ITSELF (#973): an empty thinking block (display off) is a thought
/// all the same: `<think>` at its start, `</think>` at its stop, no text between; the answer
/// after it is read as ever.
#[tokio::test]
async fn an_empty_thinking_block_opens_and_closes_the_thought() {
    let think_open = fantastic_ai::grammar::Grammar::shipped().think_open();
    let think_close = fantastic_ai::grammar::Grammar::shipped().think_close();
    let mut events = vec![start()];
    events.extend(thought_block(0, &[""]));
    events.extend(text_block(1, "done"));
    events.extend(stop("end_turn"));
    let (_srv, ep) = api(200, sse(&events)).await;
    let p = provider(&ep, Arc::new(NoKey));
    assert_eq!(
        drain(&p, None).await,
        Ok(format!("{think_open}{think_close}done"))
    );
}

/// With the display summarized the block's text is wrapped once, as before (#973).
#[tokio::test]
async fn a_summarized_thinking_block_is_wrapped_once() {
    let think_open = fantastic_ai::grammar::Grammar::shipped().think_open();
    let think_close = fantastic_ai::grammar::Grammar::shipped().think_close();
    let mut events = vec![start()];
    events.extend(thought_block(0, &["let me ", "see"]));
    events.extend(text_block(1, "done"));
    events.extend(stop("end_turn"));
    let (_srv, ep) = api(200, sse(&events)).await;
    let p = provider(&ep, Arc::new(NoKey));
    assert_eq!(
        drain(&p, None).await,
        Ok(format!("{think_open}let me see{think_close}done"))
    );
}

/// A stream that sends its first events and then goes quiet: once the read clock's
/// idle window passes, the stream fails with `stream_stalled`, naming the seconds
/// and the endpoint — it does not wait for the send ceiling (#177).
#[tokio::test]
async fn a_stream_that_goes_quiet_fails_after_the_idle_window() {
    let (ep, server) = stalling_endpoint(Some(sse(&[start(), text("half")]))).await;
    let p = provider_idle(&ep, Arc::new(NoKey), Duration::from_millis(200));
    let started = std::time::Instant::now();
    let e = drain(&p, None).await.unwrap_err();
    server.abort();
    assert!(e.contains("stream_stalled"), "{e}");
    assert!(e.contains("sent no bytes for 0.2s"), "{e}");
    assert!(e.contains(&ep), "{e}");
    assert!(
        started.elapsed() < Duration::from_secs(30),
        "{:?}",
        started.elapsed()
    );
}

/// A connection that breaks in mid-answer is the LINK: what came is streamed, then the
/// pass fails naming the endpoint and saying it is not complete, and nothing follows.
#[tokio::test]
async fn a_connection_dropped_mid_answer_is_a_link_failure() {
    let (ep, server) = stalling_endpoint(Some(sse(&[start(), text("half")]))).await;
    let p = provider(&ep, Arc::new(NoKey));
    let msgs = [json!({"role": "user", "content": "hi"})];
    let mut s = p.chat(&msgs, None).await.map_err(|e| e.message).unwrap();
    let Some(Ok(ProviderEvent::Token(t))) = s.next().await else {
        panic!("the first text comes before the break");
    };
    assert_eq!(t, "half");
    // the server's socket is dropped with its task: the chunked body never ends
    server.abort();
    let Some(Err(e)) = s.next().await else {
        panic!("a broken body fails the pass");
    };
    assert!(e.is_transient(), "{:?}: {e}", e.class);
    assert_eq!(
        e.message,
        format!("anthropic_backend: {ep} dropped the stream mid-answer; this pass is NOT complete")
    );
    assert!(s.next().await.is_none(), "the error is the last event");
}

/// Headers that never come are the same stall: the window runs from the request,
/// and the pass fails naming the stall, not a connect error (#177).
#[tokio::test]
async fn an_endpoint_that_never_answers_fails_after_the_idle_window() {
    let (ep, server) = stalling_endpoint(None).await;
    let p = provider_idle(&ep, Arc::new(NoKey), Duration::from_millis(200));
    let e = drain(&p, None).await.unwrap_err();
    server.abort();
    assert!(e.contains("stream_stalled"), "{e}");
    assert!(e.contains("sent no bytes for 0.2s"), "{e}");
}

#[test]
fn stream_idle_seconds_defaults_and_is_validated() {
    let meta = |v: Value| {
        let mut m = Map::new();
        m.insert("stream_idle_seconds".to_string(), v);
        m
    };
    let default = fantastic_ai::provider::stream_idle_of(&Map::new());
    assert_eq!(default, Duration::from_secs(60));
    let set = fantastic_ai::provider::stream_idle_of(&meta(json!(2.5)));
    assert_eq!(set, Duration::from_millis(2500));
    for bad in [json!(0), json!(-1), json!("soon"), json!(true)] {
        let m = meta(bad.clone());
        assert!(
            at_the_write(&m, &Map::new()).is_some_and(|e| e.contains("stream_idle_seconds")),
            "{bad} is refused at the write"
        );
    }
}

#[tokio::test]
async fn a_stream_without_message_stop_did_not_finish() {
    let (_srv, ep) = api(200, sse(&[start(), text("half")])).await;
    let e = drain(&provider(&ep, Arc::new(NoKey)), None)
        .await
        .unwrap_err();
    assert!(e.contains("ended without message_stop"), "{e}");
}

/// A stream that closes before its `message_stop` is a dropped LINK (#1320): a retry may mend it.
#[tokio::test]
async fn a_stream_closed_before_message_stop_is_a_link_failure() {
    let (_srv, ep) = api(200, sse(&[start(), text("half")])).await;
    let e = pass_error(&provider(&ep, Arc::new(NoKey))).await;
    assert!(e.is_transient(), "{:?}: {e}", e.class);
}

#[tokio::test]
async fn an_error_event_carries_the_apis_own_message() {
    let err =
        json!({"type": "error", "error": {"type": "overloaded_error", "message": "Overloaded"}});
    let (_srv, ep) = api(200, sse(&[start(), err])).await;
    let e = drain(&provider(&ep, Arc::new(NoKey)), None)
        .await
        .unwrap_err();
    assert!(
        e.contains("stream error: overloaded_error: Overloaded"),
        "{e}"
    );
}

/// The first error a pass raises when the API answers 200, streams some text, then sends
/// an in-stream `error` event of `kind` (issue #945).
async fn in_stream_error(kind: &str) -> ProviderError {
    let err = json!({"type": "error", "error": {"type": kind, "message": "boom"}});
    let (_srv, ep) = api(200, sse(&[start(), text("some"), err])).await;
    pass_error(&provider(&ep, Arc::new(NoKey))).await
}

#[tokio::test]
async fn an_in_stream_server_fault_is_transport() {
    for kind in [
        "api_error",
        "overloaded_error",
        "rate_limit_error",
        "timeout_error",
    ] {
        let e = in_stream_error(kind).await;
        assert!(e.is_transient(), "{kind}: {e}");
        assert!(
            e.message.contains(&format!("stream error: {kind}: boom")),
            "{e}"
        );
    }
}

#[tokio::test]
async fn an_in_stream_bad_request_stays_a_pass_failure() {
    for kind in ["invalid_request_error", "a_kind_nobody_knows"] {
        let e = in_stream_error(kind).await;
        assert_eq!(
            e.class,
            fantastic_ai::provider::ErrorClass::Pass,
            "{kind}: {e}"
        );
    }
}

#[tokio::test]
async fn an_in_stream_refusal_is_permanent() {
    use fantastic_kernel::refusal::{NOT_FOUND, UNAUTHORIZED};
    for (kind, code) in [
        ("authentication_error", UNAUTHORIZED),
        ("permission_error", UNAUTHORIZED),
        ("not_found_error", NOT_FOUND),
    ] {
        let e = in_stream_error(kind).await;
        assert_eq!(e.permanent_code(), Some(code), "{kind}: {e}");
    }
}

#[tokio::test]
async fn a_refused_key_says_to_name_credentials() {
    let (_srv, ep) = api(401, "{\"type\":\"error\"}".into()).await;
    let e = drain(&provider(&ep, Arc::new(NoKey)), None)
        .await
        .unwrap_err();
    assert!(e.contains("name it in `credentials`"), "{e}");
}

#[tokio::test]
async fn a_cut_main_pass_fails_and_a_cut_side_call_is_its_answer() {
    let mut events = vec![start(), text("half")];
    events.extend(stop("max_tokens"));
    let (_srv, ep) = api(200, sse(&events)).await;
    let e = drain(&provider(&ep, Arc::new(NoKey)), None)
        .await
        .unwrap_err();
    assert!(e.contains("cut at max_tokens=8000"), "{e}");
    // the cut hands the text over: its error is marked for the reader to fill
    let p = provider(&ep, Arc::new(NoKey));
    let mut s = p
        .chat(&[json!({"role": "user", "content": "hi"})], None)
        .await
        .unwrap_or_else(|e| panic!("{}", e.message));
    let mut last = None;
    while let Some(ev) = s.next().await {
        last = ev.err();
    }
    assert!(last.expect("the cut").text.is_some());
    let p = provider(&ep, Arc::new(NoKey));
    assert_eq!(drain(&p, Some(500)).await, Ok("half".to_string()));
    assert_eq!(p.report().stop_reason.as_deref(), Some("max_tokens"));
}

// ─── the write ──────────────────────────────────────────────────────────────

fn rec(extra: Value) -> Map<String, Value> {
    let mut r = json!({"endpoint": "https://api.test/v1/messages", "model": MODEL, "memory_store_id": "memory"})
        .as_object()
        .cloned()
        .unwrap();
    r.extend(extra.as_object().cloned().unwrap_or_default());
    r
}

#[test]
fn an_endpoint_and_a_store_are_all_a_record_needs() {
    let declared = fantastic_kernel::verbs::record_fields(&RECORD);
    let required: Vec<&str> = declared["fields"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["required"] == json!(true))
        .filter_map(|f| f["name"].as_str())
        .collect();
    // the model is the chat's or the provider's `default_model`, not a required field
    assert_eq!(required, ["endpoint", "memory_store_id"]);
    assert_eq!(validate(&rec(json!({})), &Map::new()), None);
}

/// What a write of `meta` to this bundle's record answers: the engine's refusal of a
/// field, else the bundle's own check. `None`: taken.
fn at_the_write(meta: &Map<String, Value>, record: &Map<String, Value>) -> Option<String> {
    match fantastic_kernel::verbs::check_record(
        "update_agent",
        NAME,
        meta,
        &fantastic_kernel::declared::record::RECORD,
        &RECORD,
    ) {
        Err(r) => Some(fantastic_kernel::refusal::error_text(&r).unwrap_or_default()),
        Ok(read) => validate(&read, record),
    }
}

#[test]
fn a_write_the_backend_cannot_honour_is_refused() {
    let meta = json!({"endpoint": "https://api.test/v1/chat"});
    let err = at_the_write(meta.as_object().unwrap(), &rec(json!({}))).unwrap_or_default();
    assert!(
        err.contains("context_window is left to the API, but the endpoint"),
        "{meta}: {err}"
    );
}

// ─── the read ───────────────────────────────────────────────────────────────

async fn models(status: u16, entry: Value) -> (MockServer, String) {
    let srv = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("/v1/models/{MODEL}")))
        .respond_with(ResponseTemplate::new(status).set_body_string(entry.to_string()))
        .mount(&srv)
        .await;
    let ep = format!("{}/v1/messages", srv.uri());
    (srv, ep)
}

fn entry() -> Value {
    json!({"id": MODEL, "max_input_tokens": 200_000, "max_tokens": 64000})
}

#[tokio::test]
async fn what_the_record_leaves_out_is_read_from_the_model_entry() {
    let (srv, ep) = models(200, entry()).await;
    let got = server::read(&rec(json!({"endpoint": ep})), &Key)
        .await
        .expect("read");
    assert_eq!(
        Value::Object(got),
        json!({"max_tokens": 64000, "context_window": 200_000})
    );
    let reqs = srv.received_requests().await.unwrap_or_default();
    assert_eq!(
        reqs[0]
            .headers
            .get("x-api-key")
            .and_then(|v| v.to_str().ok()),
        Some("sk-test")
    );
    let got = server::read(&rec(json!({"endpoint": ep, "max_tokens": 4000})), &NoKey)
        .await
        .expect("read");
    assert_eq!(Value::Object(got), json!({"context_window": 200_000}));
}

#[tokio::test]
async fn an_api_that_does_not_answer_refuses_naming_the_field() {
    let (srv, ep) = models(404, json!({})).await;
    let e = server::read(&rec(json!({"endpoint": ep})), &NoKey)
        .await
        .unwrap_err();
    assert_eq!(e.field, "max_tokens");
    assert_eq!(
        e.message,
        format!(
            "max_tokens: GET {}/v1/models/{MODEL} answered HTTP 404; set max_tokens on the record",
            srv.uri()
        )
    );
    let (_s, ep) = models(401, json!({})).await;
    let e = server::read(&rec(json!({"endpoint": ep})), &NoKey)
        .await
        .unwrap_err();
    assert!(
        e.message.contains("name it in `credentials`"),
        "{}",
        e.message
    );
    let (_s, ep) = models(200, json!({"id": MODEL})).await;
    let e = server::read(&rec(json!({"endpoint": ep, "max_tokens": 10})), &NoKey)
        .await
        .unwrap_err();
    assert_eq!(e.field, "context_window");
    assert!(
        e.message.contains("names no max_input_tokens"),
        "{}",
        e.message
    );
}

/// An endpoint that is no `/messages` URL has no model list beside it: the read of an
/// absent field names that field, the list names the endpoint, and no request is sent.
#[tokio::test]
async fn an_endpoint_that_is_no_messages_url_has_no_model_list() {
    let srv = MockServer::start().await;
    let ep = format!("{}/v1/complete", srv.uri());
    for (extra, field) in [
        (json!({}), "max_tokens"),
        (json!({"max_tokens": 10}), "context_window"),
    ] {
        let mut r = rec(extra);
        r.insert("endpoint".into(), json!(ep));
        let e = server::read(&r, &NoKey).await.unwrap_err();
        assert_eq!(e.field, field);
        assert_eq!(e.reason, fantastic_kernel::refusal::BAD_ARG);
        assert_eq!(
            e.message,
            format!(
                "{field}: the endpoint {ep} does not end in /messages, so the model list is \
                 not known — set {field} on the record"
            )
        );
    }
    assert_eq!(
        server::list(&ep, &NoKey).await.unwrap_err(),
        format!("the endpoint {ep} does not end in /messages, so the model list is not known")
    );
    assert!(srv.received_requests().await.unwrap_or_default().is_empty());
}

// ─── through the kernel ─────────────────────────────────────────────────────

async fn mk(tmp: &TempDir, endpoint: &str) -> Arc<Kernel> {
    mk_with(tmp, endpoint, json!({})).await
}

async fn mk_with(tmp: &TempDir, endpoint: &str, extra: Value) -> Arc<Kernel> {
    mk_with_id(tmp, endpoint, extra, "a1").await
}

async fn mk_with_id(tmp: &TempDir, endpoint: &str, extra: Value, id: &str) -> Arc<Kernel> {
    let mut kernel = Kernel::new();

    kernel.bundles.register(
        fantastic_ai_core::chat_bundle::HANDLER_MODULE,
        fantastic_ai_core::chat_bundle::AiChatBundle,
    );
    kernel.bundles.register(HANDLER_MODULE, AnthropicBundle);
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
    let mut payload = json!({"type": "create_agent", "parent_id": "kernel", "handler_module": HANDLER_MODULE, "id": id});
    let mut record = rec(extra);
    record.insert("endpoint".into(), json!(endpoint));
    for (k, v) in record {
        payload[k] = v;
    }
    let r = call(&kernel, "kernel_state", payload).await;
    assert_eq!(r["id"], json!(id), "{r}");
    kernel
}

async fn call(kernel: &Arc<Kernel>, target: &str, payload: Value) -> Value {
    // a chat verb goes to an ai_chat completing through this provider
    let verb = payload
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let to = if verb != "boot"
        && fantastic_ai::declared::chat::VERBS
            .iter()
            .any(|v| v.name == verb)
    {
        pair_chat(kernel, &AgentId::from(target)).await
    } else {
        AgentId::from(target)
    };
    fantastic_kernel::test_support::send_settled(kernel, vec![Item::new(to, payload)])
        .await
        .remove(0)
        .result
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_send_reads_the_api_first_and_a_no_pass_verb_reads_nothing() {
    let tmp = TempDir::new().unwrap();
    let (srv, ep) = models(200, entry()).await;
    let kernel = mk(&tmp, &ep).await;
    for verb in ["reflect", "status", "context_status", "rows"] {
        call(&kernel, "a1", json!({"type": verb})).await;
    }
    assert!(srv.received_requests().await.unwrap_or_default().is_empty());
    // the provider's pass (`complete`) reads the API first
    call(
        &kernel,
        "a1",
        json!({"type": "complete", "messages": [{"role": "user", "content": "hi"}], "rid": "r"}),
    )
    .await;
    // the window is the provider's, written back; a pass's output budget is the pass's
    let rec = helpers::agent_meta(&AgentId::from("a1"), &kernel);
    assert_eq!(rec["context_window"], json!(200_000), "{rec:?}");
    assert!(rec.get("max_tokens").is_none(), "{rec:?}");
}

// ─── the bounded default (#495) ─────────────────────────────────────────────

/// A model entry whose maximum output is `max`.
fn entry_max(max: i64) -> Value {
    json!({"id": MODEL, "max_input_tokens": 200_000, "max_tokens": max})
}

/// A POST answer that says it was asked: the pass runs after `send` has replied, so
/// the test waits on this, not on a clock.
struct Asked(Arc<tokio::sync::Notify>, String);
impl wiremock::Respond for Asked {
    fn respond(&self, _req: &wiremock::Request) -> ResponseTemplate {
        self.0.notify_one();
        ResponseTemplate::new(200).set_body_raw(self.1.clone(), "text/event-stream")
    }
}

/// The `max_tokens` a request carries when a record made from `extra` (its model
/// `model`) is sent to: the record is created, `send` reads the entry, and the POST's
/// body is read back off the wire.
async fn sent_max_tokens(model: &str, extra: Value, max: i64) -> Value {
    sent_body(model, extra, max, json!({})).await["max_tokens"].clone()
}

/// The whole POST body a pass sends. A non-empty `chat` object is set on the paired
/// ai_chat first (its `caching` places the marks).
async fn sent_body(model: &str, extra: Value, max: i64, chat: Value) -> Value {
    sent_body_over(model, extra, max, chat, json!({})).await
}

/// [`sent_body`], with `raw` laid on the provider's record past the write's check (a
/// record written before a field left it).
async fn sent_body_over(model: &str, extra: Value, max: i64, chat: Value, raw: Value) -> Value {
    let tmp = TempDir::new().unwrap();
    let srv = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("/v1/models/{model}")))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            json!({"id": model, "max_input_tokens": 200_000, "max_tokens": max}).to_string(),
        ))
        .mount(&srv)
        .await;
    let mut events = vec![start(), text("finished")];
    events.extend(stop("end_turn"));
    let asked = Arc::new(tokio::sync::Notify::new());
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(Asked(Arc::clone(&asked), sse(&events)))
        .mount(&srv)
        .await;
    let ep = format!("{}/v1/messages", srv.uri());
    let mut extra = extra;
    extra["model"] = json!(model);
    // process-wide per-agent state (usage tables) is keyed by id: one id per test
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let id = format!(
        "bound{}",
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    );
    let kernel = mk_unbounded_store(&tmp, &ep, &id, extra).await;
    if let Some(raw) = raw.as_object().filter(|o| !o.is_empty()) {
        let _ = fantastic_kernel::test_support::update(
            &kernel,
            &AgentId::from(id.as_str()),
            raw.clone(),
        );
    }
    // the request knobs are the provider's (#632), the rest the chat's
    let (knobs, own): (Map<String, Value>, Map<String, Value>) = chat
        .as_object()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .partition(|(k, _)| fantastic_ai::record::KNOBS.contains(&k.as_str()));
    let c = if own.is_empty() {
        None
    } else {
        Some(pair_chat(&kernel, &AgentId::from(id.as_str())).await)
    };
    for (target, fields) in [(Some(id.clone()), knobs), (c.map(|c| c.to_string()), own)] {
        let Some(target) = target.filter(|_| !fields.is_empty()) else {
            continue;
        };
        let mut payload = json!({"type": "update_agent", "id": target});
        payload.as_object_mut().expect("object").extend(fields);
        let r = call(&kernel, "kernel_state", payload).await;
        assert!(r.get("error").is_none(), "update_agent refused: {r}");
    }
    call(
        &kernel,
        &id,
        json!({"type": "send", "text": "hi", "client_id": "t"}),
    )
    .await;
    tokio::time::timeout(Duration::from_secs(30), asked.notified())
        .await
        .expect("the pass sent its request");
    let reqs = srv.received_requests().await.unwrap_or_default();
    let post = reqs
        .iter()
        .find(|r| r.method.as_str() == "POST")
        .expect("a request was sent");
    serde_json::from_slice(&post.body).expect("json body")
}

/// `mk_with`, with a memory store the agent may use — a pass needs one to run — and no
/// `max_tokens` unless `extra` names one.
async fn mk_unbounded_store(tmp: &TempDir, endpoint: &str, id: &str, extra: Value) -> Arc<Kernel> {
    let mut kernel = Kernel::new();

    kernel.bundles.register(
        fantastic_ai_core::chat_bundle::HANDLER_MODULE,
        fantastic_ai_core::chat_bundle::AiChatBundle,
    );
    kernel.bundles.register(HANDLER_MODULE, AnthropicBundle);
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
    let mut payload = json!({"type": "create_agent", "parent_id": "kernel", "handler_module": HANDLER_MODULE, "id": id});
    let mut record = rec(extra);
    record.insert("endpoint".into(), json!(endpoint));
    record.extend(fantastic_ram_store::test_support::memory_meta(&kernel, id, json!({})).await);
    for (k, v) in record {
        payload[k] = v;
    }
    let r = call(&kernel, "kernel_state", payload).await;
    assert_eq!(r["id"], json!(id), "{r}");
    kernel
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_chats_caching_places_the_marks_and_the_provider_forwards_them() {
    // the provider record is in cleanup, the chat in provider_cache: the chat decides
    let b = sent_body(
        MODEL,
        json!({}),
        64000,
        json!({"caching": "provider_cache"}),
    )
    .await;
    assert_eq!(
        b["system"][0]["cache_control"],
        json!({"type": "ephemeral"}),
        "{b}"
    );
    // the provider record is in provider_cache, the chat in none: no mark is sent
    let b = sent_body(
        MODEL,
        json!({"caching": "provider_cache"}),
        64000,
        json!({"caching": "none"}),
    )
    .await;
    assert!(b["system"].is_string(), "{b}");
    assert_eq!(markers(&b), 0, "{b}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_record_with_no_max_tokens_sends_the_models_own_max() {
    assert_eq!(sent_max_tokens(MODEL, json!({}), 64000).await, json!(64000));
    assert_eq!(
        sent_max_tokens(MODEL, json!({}), 1_000_000).await,
        json!(1_000_000)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_chats_max_tokens_and_temperature_ride_the_request() {
    let b = sent_body(
        MODEL,
        json!({}),
        64000,
        json!({"max_tokens": 40000, "temperature": 0.4}),
    )
    .await;
    assert_eq!(
        (b["max_tokens"].clone(), b["temperature"].clone()),
        (json!(40000), json!(0.4)),
        "{b}"
    );
}

/// #632: a pass's output budget is the provider's own `max_tokens`, capped by the model's
/// maximum.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_providers_own_max_tokens_is_sent() {
    let b = sent_body_over(
        MODEL,
        json!({}),
        64000,
        json!({}),
        json!({"max_tokens": 777}),
    )
    .await;
    assert_eq!(b["max_tokens"], json!(777), "{b}");
}

/// #940: what a pass sends is `min(ours, the model's own maximum)`.
#[test]
fn capped_is_the_smaller_of_ours_and_the_models() {
    assert_eq!(server::capped(1_000_000, Some(128_000)), 128_000);
    assert_eq!(server::capped(8_000, Some(128_000)), 8_000);
    assert_eq!(server::capped(8_000, None), 8_000);
    assert_eq!(server::capped(64_000, Some(64_000)), 64_000);
}

/// #940: a chat's `max_tokens` above the model's own maximum goes out as the model's
/// (the API refuses more with HTTP 400); one below it goes out as it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_max_tokens_above_the_models_is_sent_as_the_models() {
    let b = sent_body(MODEL, json!({}), 64000, json!({"max_tokens": 200_000})).await;
    assert_eq!(b["max_tokens"], json!(64000), "{b}");
    let b = sent_body(MODEL, json!({}), 64000, json!({"max_tokens": 1000})).await;
    assert_eq!(b["max_tokens"], json!(1000), "{b}");
}

/// A model that never stops of its own accord: it answers with one delta per 1024
/// tokens of the request's `max_tokens`, then ends on `max_tokens` — the API's own
/// cut at the bound it was given.
struct Runaway;
impl wiremock::Respond for Runaway {
    fn respond(&self, req: &wiremock::Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
        let bound = body["max_tokens"].as_i64().unwrap_or(0);
        let mut events = vec![start()];
        events.extend((0..bound / 1024).map(|_| {
            text(&format!(
                "\n{}",
                fantastic_ai::grammar::Grammar::shipped().call_close()
            ))
        }));
        events.extend(stop("max_tokens"));
        ResponseTemplate::new(200).set_body_raw(sse(&events), "text/event-stream")
    }
}

#[tokio::test]
async fn a_stream_that_never_stops_is_cut_by_the_bound_long_before_the_send_timeout() {
    let srv = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(Runaway)
        .mount(&srv)
        .await;
    let ep = format!("{}/v1/messages", srv.uri());
    let (_m, models_ep) = models(200, entry_max(64000)).await;
    let read = server::read(&rec(json!({"endpoint": models_ep})), &NoKey)
        .await
        .expect("read");
    let mut p = provider(&ep, Arc::new(NoKey));
    p.max_tokens = read["max_tokens"].as_i64().unwrap();
    let started = std::time::Instant::now();
    let e = drain(&p, None).await.unwrap_err();
    assert!(e.contains("cut at max_tokens=64000"), "{e}");
    assert_eq!(p.report().stop_reason.as_deref(), Some("max_tokens"));
    assert!(
        started.elapsed().as_secs_f64() < fantastic_ai::constants::SEND_TIMEOUT_SECS / 10.0,
        "took {:?}",
        started.elapsed()
    );
}

// ─── prompt caching and usage ───────────────────────────────────────────────

fn plain() -> Vec<Value> {
    vec![
        json!({"role": "system", "content": "s"}),
        json!({"role": "user", "content": "hi"}),
    ]
}

fn usage_start(input: i64, write: i64, read: i64) -> Value {
    json!({"type": "message_start", "message": {"usage": {
        "input_tokens": input,
        "cache_creation_input_tokens": write,
        "cache_read_input_tokens": read,
    }}})
}

fn usage_start_as(model: &str, input: i64, write: i64, read: i64) -> Value {
    let mut v = usage_start(input, write, read);
    v["message"]["model"] = json!(model);
    v
}

fn usage_stop(out: i64) -> [Value; 2] {
    [
        json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"}, "usage": {"output_tokens": out}}),
        json!({"type": "message_stop"}),
    ]
}

fn fresh_usage() -> Arc<Mutex<Usage>> {
    Arc::new(Mutex::new(Usage::default()))
}

/// The number of `cache_control` markers a body sends.
fn markers(body: &Value) -> usize {
    body.to_string().matches("\"cache_control\"").count()
}

/// The conversation's `messages` as ai-core flags them, with an unmarked system row
/// first. A flag names the key set to true on a row (`cache_mark`).
fn flagged(rows: &[(&str, &str, Option<&str>)]) -> Vec<Value> {
    let mut out = vec![json!({"role": "system", "content": "S"})];
    for (role, text, flag) in rows {
        let mut m = json!({"role": role, "content": text});
        if let Some(f) = flag {
            m[*f] = json!(true);
        }
        out.push(m);
    }
    out
}

/// `flagged`, with `cache_mark` on the system row.
fn flagged_sys(rows: &[(&str, &str, Option<&str>)]) -> Vec<Value> {
    let mut out = flagged(rows);
    out[0]["cache_mark"] = json!(true);
    out
}

#[test]
fn the_backend_adds_no_mark_of_its_own() {
    let p = provider("http://x/v1/messages", Arc::new(NoKey));
    let expected = json!({"model": MODEL, "max_tokens": 8000, "messages": [{"role": "user", "content": "hi"}],
                          "stream": true, "system": "s"});
    assert_eq!(p.body(&plain(), None), expected);
    let b = p.body(
        &flagged(&[("user", "a", None), ("assistant", "b", None)]),
        None,
    );
    assert_eq!(markers(&b), 0, "{b}");
    assert_eq!(b["system"], json!("S"), "the plain system string");
    assert_eq!(
        b["messages"],
        json!([
            {"role": "user", "content": "a"},
            {"role": "assistant", "content": "b"},
        ])
    );
}

#[test]
fn every_agent_mark_is_forwarded_where_it_was_put() {
    // [primer rows][fold][fold][task rows]: the primer's row is the assistant message
    // "p2"; the fold rows and the task rows are one merged user message, and the marker
    // lands at the end of the last fold's text, not at the end of that merged message.
    let p = provider("http://x/v1/messages", Arc::new(NoKey));
    let msgs = flagged_sys(&[
        ("user", "p1", None),
        ("assistant", "p2", Some("cache_mark")),
        ("user", "f1", None),
        ("user", "f2", Some("cache_mark")),
        ("user", "t1", None),
        ("assistant", "t2", None),
        ("user", "live", None),
    ]);
    let b = p.body(&msgs, None);
    let marked = json!({"type": "ephemeral"});
    assert_eq!(b["system"][0]["cache_control"], marked, "M1: {b}");
    assert_eq!(
        b["messages"],
        json!([
            {"role": "user", "content": "p1"},
            {"role": "assistant", "content": [
                {"type": "text", "text": "p2", "cache_control": marked},
            ]},
            {"role": "user", "content": [
                {"type": "text", "text": "f1\n\nf2", "cache_control": marked},
                {"type": "text", "text": "\n\nt1"},
            ]},
            {"role": "assistant", "content": "t2"},
            {"role": "user", "content": "live"},
        ]),
        "M2 ends the primer's text, M3 ends the last fold's text: {b}"
    );
    assert_eq!(markers(&b), 3, "M1, M2 and M3: {b}");
}

#[test]
fn the_split_messages_concatenate_to_exactly_the_merged_string() {
    // The block texts of a merged message, joined, are the string the message was before
    // any split: no byte added or lost, wherever a flag falls. And no block is blank:
    // the API refuses a whitespace-only text block, so a flagged row followed by empty
    // rows must not leave a trailing "\n\n" block of its own.
    let cases: [(&[&str], &[Option<&str>]); 12] = [
        (&["one", "", "three"], &[Some("cache_mark"), None, None]),
        (&["one", "", "three"], &[None, Some("cache_mark"), None]),
        (
            &["one", "", "three"],
            &[None, Some("cache_mark"), Some("cache_mark")],
        ),
        (
            &["one", "", "three"],
            &[Some("cache_mark"), Some("cache_mark"), None],
        ),
        (&["one", "", "three"], &[None, None, Some("cache_mark")]),
        (&["one", ""], &[Some("cache_mark"), None]),
        (&["one", "", ""], &[Some("cache_mark"), None, None]),
        (&["", "one", ""], &[None, Some("cache_mark"), None]),
        (&["one", ""], &[Some("cache_mark"), Some("cache_mark")]),
        // a flagged row that is only whitespace, first in its message, opens no block
        // of its own (the API refuses a blank block): it joins the next text
        (&[" ", "two"], &[Some("cache_mark"), None]),
        (
            &[" ", "two", "three"],
            &[Some("cache_mark"), Some("cache_mark"), None],
        ),
        // ...and after text, it closes the block it is part of, bytes unchanged
        (&["one", " "], &[None, Some("cache_mark")]),
    ];
    for (texts, shape) in cases {
        let rows: Vec<(&str, &str, Option<&str>)> = texts
            .iter()
            .zip(shape)
            .map(|(t, f)| ("user", *t, *f))
            .collect();
        let msgs = flagged(&rows);
        let p = provider("http://x/v1/messages", Arc::new(NoKey));
        let b = p.body(&msgs, None);
        let plain = to_messages(&msgs).1;
        let merged = plain[0]["content"]
            .as_str()
            .expect("plain message")
            .to_string();
        let blocks = b["messages"][0]["content"].clone();
        let joined: String = match &blocks {
            Value::String(s) => s.clone(),
            Value::Array(a) => {
                for block in a {
                    let text = block["text"].as_str().unwrap();
                    assert!(
                        !text.trim().is_empty(),
                        "shape {shape:?}: a blank block is refused by the API: {b}"
                    );
                }
                a.iter().map(|x| x["text"].as_str().unwrap()).collect()
            }
            other => panic!("unexpected content {other}"),
        };
        assert_eq!(joined, merged, "shape {shape:?}: {b}");
        assert!(markers(&b) <= 4, "shape {shape:?}: {b}");
    }
}

#[test]
fn a_flagged_row_followed_by_empty_rows_keeps_its_marker_and_no_blank_block() {
    // The trailing blank separator joins the flagged row's block: the marker lands
    // after the "\n\n" that followed "one", and the bytes are the merged string.
    let p = provider("http://x/v1/messages", Arc::new(NoKey));
    let msgs = flagged(&[("user", "one", Some("cache_mark")), ("user", "", None)]);
    let b = p.body(&msgs, None);
    assert_eq!(
        b["messages"],
        json!([{"role": "user", "content": [
            {"type": "text", "text": "one\n\n", "cache_control": {"type": "ephemeral"}},
        ]}]),
        "{b}"
    );
    assert_eq!(markers(&b), 1, "{b}");
}

#[test]
fn a_flagged_row_with_no_text_carries_no_marker() {
    // An empty block is refused by the API, so an empty flagged row opens none.
    let p = provider("http://x/v1/messages", Arc::new(NoKey));
    let msgs = flagged(&[("user", "a", None), ("user", "", Some("cache_mark"))]);
    let b = p.body(&msgs, None);
    assert_eq!(
        b["messages"],
        json!([{"role": "user", "content": [{"type": "text", "text": "a\n\n"}]}]),
        "{b}"
    );
    assert_eq!(markers(&b), 0, "{b}");
}

#[test]
fn a_marked_system_message_marks_only_the_system_block() {
    let p = provider("http://x/v1/messages", Arc::new(NoKey));
    let b = p.body(
        &flagged_sys(&[("user", "a", None), ("assistant", "b", None)]),
        None,
    );
    assert_eq!(
        b["messages"],
        json!([{"role": "user", "content": "a"}, {"role": "assistant", "content": "b"}])
    );
    assert_eq!(markers(&b), 1, "M1: {b}");
}

#[test]
fn a_marked_system_message_is_one_marked_block() {
    let mut p = provider("http://x/v1/messages", Arc::new(NoKey));
    p.temperature = Some(0.2);
    p.effort = Some(Effort::High);
    let msgs = vec![
        json!({"role": "system", "content": "s", "cache_mark": true}),
        json!({"role": "user", "content": "hi"}),
    ];
    assert_eq!(
        p.body(&msgs, None),
        json!({
            "model": MODEL,
            "max_tokens": 8000,
            "messages": [{"role": "user", "content": "hi"}],
            "stream": true,
            "system": [{"type": "text", "text": "s", "cache_control": {"type": "ephemeral"}}],
            "temperature": 0.2,
            "output_config": {"effort": "high"},
        })
    );
    // a side call's own bound is marked the same way
    let b = p.body(&msgs, Some(1500));
    assert_eq!(b["max_tokens"], json!(1500));
    assert_eq!(markers(&b), 1, "{b}");
}

#[test]
fn two_system_messages_one_marked_send_one_marked_block() {
    let p = provider("http://x/v1/messages", Arc::new(NoKey));
    let b = p.body(
        &[
            json!({"role": "system", "content": "a"}),
            json!({"role": "system", "content": "b", "cache_mark": true}),
            json!({"role": "user", "content": "hi"}),
        ],
        None,
    );
    assert_eq!(
        b["system"],
        json!([{"type": "text", "text": "a\n\nb", "cache_control": {"type": "ephemeral"}}])
    );
}

#[test]
fn an_empty_marked_system_sends_no_system_block() {
    let p = provider("http://x/v1/messages", Arc::new(NoKey));
    let b = p.body(
        &[
            json!({"role": "system", "content": "", "cache_mark": true}),
            json!({"role": "user", "content": "hi"}),
        ],
        None,
    );
    assert!(b.get("system").is_none(), "{b}");
    assert_eq!(markers(&b), 0, "{b}");
}

#[test]
fn a_tail_flagged_row_is_marked_and_the_backend_adds_no_mark_of_its_own() {
    let p = provider("http://x/v1/messages", Arc::new(NoKey));
    let b = p.body(
        &flagged(&[
            ("user", "t1", None),
            ("assistant", "t2", Some("cache_mark")),
            ("user", "live", None),
        ]),
        None,
    );
    assert_eq!(
        b["messages"][1]["content"],
        json!([{"type": "text", "text": "t2", "cache_control": {"type": "ephemeral"}}]),
        "{b}"
    );
    assert_eq!(markers(&b), 1, "the tail row only: {b}");
}

#[tokio::test]
async fn a_request_over_the_long_context_line_is_billed_long() {
    let mut events = vec![usage_start(50, 50, 50), text("ok")];
    events.extend(usage_stop(10));
    let (_s, ep) = api(200, sse(&events)).await;
    let mut p = provider(&ep, Arc::new(NoKey));
    p.usage = fresh_usage();
    p.long_context_tokens = Some(100);
    drain(&p, None).await.unwrap();
    let u = p.usage.lock().unwrap();
    assert_eq!(u.long_requests, 1);
    assert_eq!(u.requests, 0);
    let s = u.snapshot(
        "",
        &Prices {
            input: Some(1.0),
            output: Some(5.0),
            input_long: Some(2.0),
            output_long: Some(10.0),
            ..Prices::default()
        },
    );
    assert_eq!(s["long_context_requests"], json!(1));
    let cost = (50.0 + 1.25 * 50.0 + 0.1 * 50.0) * 2.0 / 1e6 + 10.0 * 10.0 / 1e6;
    assert!((s["cost_usd"].as_f64().unwrap() - cost).abs() < 1e-12);
}

#[tokio::test]
async fn the_report_carries_the_cache_counts_the_stream_names() {
    let mut events = vec![usage_start(50, 40, 7), text("ok")];
    events.extend(usage_stop(10));
    let (_s, ep) = api(200, sse(&events)).await;
    let p = provider(&ep, Arc::new(NoKey));
    drain(&p, None).await.unwrap();
    let r = p.report();
    assert_eq!(r.prompt_tokens, Some(97));
    assert_eq!(r.completion_tokens, Some(10));
    assert_eq!(r.cache_read, Some(7));
    assert_eq!(r.cache_write, Some(40));
    // a pass is a fresh reading
    p.clear_prompt_tokens();
    assert_eq!(
        (p.report().cache_read, p.report().cache_write),
        (None, None)
    );
}

#[tokio::test]
async fn a_stream_without_cache_counts_leaves_them_absent() {
    let mut events = vec![
        json!({"type": "message_start", "message": {"usage": {"input_tokens": 100}}}),
        text("ok"),
    ];
    events.extend(usage_stop(10));
    let (_s, ep) = api(200, sse(&events)).await;
    let p = provider(&ep, Arc::new(NoKey));
    drain(&p, None).await.unwrap();
    let r = p.report();
    assert_eq!(r.prompt_tokens, Some(100));
    assert_eq!((r.cache_read, r.cache_write), (None, None));
}

#[tokio::test]
async fn a_request_under_the_line_is_billed_base() {
    let mut events = vec![usage_start(50, 40, 0), text("ok")];
    events.extend(usage_stop(10));
    let (_s, ep) = api(200, sse(&events)).await;
    let mut p = provider(&ep, Arc::new(NoKey));
    p.usage = fresh_usage();
    p.long_context_tokens = Some(100);
    drain(&p, None).await.unwrap();
    let u = p.usage.lock().unwrap();
    assert_eq!(u.long_requests, 0);
    assert_eq!(u.requests, 1);
    let s = u.snapshot(
        "",
        &Prices {
            input: Some(1.0),
            output: Some(5.0),
            input_long: Some(2.0),
            output_long: Some(10.0),
            ..Prices::default()
        },
    );
    assert_eq!(s["long_context_requests"], json!(0));
    let cost = (50.0 + 1.25 * 40.0) * 1.0 / 1e6 + 10.0 * 5.0 / 1e6;
    assert!((s["cost_usd"].as_f64().unwrap() - cost).abs() < 1e-12);
}

#[tokio::test]
async fn without_long_prices_the_long_bucket_uses_the_base_prices() {
    let mut events = vec![usage_start(50, 50, 50), text("ok")];
    events.extend(usage_stop(10));
    let (_s, ep) = api(200, sse(&events)).await;
    let mut p = provider(&ep, Arc::new(NoKey));
    p.usage = fresh_usage();
    p.long_context_tokens = Some(100);
    drain(&p, None).await.unwrap();
    let u = p.usage.lock().unwrap();
    let s = u.snapshot(
        "",
        &Prices {
            input: Some(1.0),
            output: Some(5.0),
            input_long: None,
            output_long: None,
            ..Prices::default()
        },
    );
    let cost = (50.0 + 1.25 * 50.0 + 0.1 * 50.0) * 1.0 / 1e6 + 10.0 * 5.0 / 1e6;
    assert!((s["cost_usd"].as_f64().unwrap() - cost).abs() < 1e-12);
}

/// A kernel with one file bridge, `fb`, serving `tmp`, and the backend agent `ant`
/// that holds `grant` on it (a line of its record's `can`; none when `grant` is null).
async fn file_bridge_kernel(tmp: &TempDir, grant: Value) -> Arc<Kernel> {
    let mut kernel = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
        state_dir: tmp.path().join(".fantastic"),
        work_dir: tmp.path().to_path_buf(),
    });
    kernel.bundles.register(
        fantastic_file::HANDLER_MODULE,
        fantastic_file::FileBundle::default(),
    );
    kernel.bundles.register(HANDLER_MODULE, AnthropicBundle);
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
    let payload = json!({
        "type": "create_agent", "parent_id": "kernel", "handler_module": fantastic_file::HANDLER_MODULE,
        "id": "fb", "root": tmp.path().display().to_string(), "allow": ["."],
    });
    let r = call(&kernel, "kernel_state", payload).await;
    assert_eq!(r["id"], json!("fb"), "{r}");
    let mut payload = json!({"type": "create_agent", "parent_id": "kernel", "handler_module": HANDLER_MODULE, "id": "ant"});
    let mut record =
        rec(json!({"usage_log": "usage.jsonl", "file_bridge_id": "fb", "context_window": 200000}));
    record.insert("endpoint".into(), json!("http://127.0.0.1:1/"));
    record.extend(fantastic_ram_store::test_support::memory_meta(&kernel, "ant", json!({})).await);
    for (k, v) in record {
        payload[k] = v;
    }
    let r = call(&kernel, "kernel_state", payload).await;
    assert_eq!(r["id"], json!("ant"), "{r}");
    if !grant.is_null() {
        fantastic_kernel::test_support::grant(&kernel, "ant", "fb", grant);
    }
    kernel
}

/// Wait (bounded) until `path` holds `lines` lines: the append is a call nobody waits for.
async fn lines_in(path: &std::path::Path, lines: usize, usage: &Arc<Mutex<Usage>>) -> Vec<Value> {
    for _ in 0..200 {
        if let Ok(raw) = std::fs::read_to_string(path) {
            if raw.lines().count() >= lines {
                return raw
                    .lines()
                    .map(|l| serde_json::from_str(l).unwrap())
                    .collect();
            }
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!(
        "{} never got {lines} lines: {:?}",
        path.display(),
        usage.lock().unwrap().log_error
    );
}

#[tokio::test]
async fn the_usage_log_gets_one_line_per_request() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("usage.jsonl");
    let mut first = vec![usage_start(100, 400, 1000), text("a")];
    first.extend(usage_stop(35));
    let mut second = vec![usage_start(50, 0, 900), text("b")];
    second.extend(usage_stop(20));
    let (_s1, ep1) = api(200, sse(&first)).await;
    let (_s2, ep2) = api(200, sse(&second)).await;
    let mut p = provider(&ep1, Arc::new(NoKey));
    p.kernel = file_bridge_kernel(&tmp, json!({"call": ["append"]})).await;
    p.usage = fresh_usage();
    p.usage_log = Some("usage.jsonl".into());
    p.file_bridge_id = Some("fb".into());
    p.agent_id = "a1".into();
    fantastic_kernel::test_support::as_agent("ant", drain(&p, None))
        .await
        .unwrap();
    lines_in(&path, 1, &p.usage).await;
    p.endpoint = ep2;
    fantastic_kernel::test_support::as_agent("ant", drain(&p, None))
        .await
        .unwrap();
    let lines = lines_in(&path, 2, &p.usage).await;
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0]["input_tokens"], json!(100));
    assert_eq!(lines[0]["output_tokens"], json!(35));
    assert_eq!(lines[1]["input_tokens"], json!(50));
    assert_eq!(lines[1]["cache_read_tokens"], json!(900));
    assert_eq!(lines[1]["output_tokens"], json!(20));
    assert_eq!(lines[1]["long_context"], json!(false));
    assert_eq!(lines[1]["agent"], json!("a1"));
}

/// A REQUEST CUT IN MID-STREAM (#1321) has its line too, with what the API reported of it.
#[tokio::test]
async fn the_usage_log_gets_the_line_of_a_request_cut_in_mid_stream() {
    let tmp = TempDir::new().unwrap();
    let events = [usage_start(100, 400, 1000), text("a")];
    let (ep, server) = stalling_endpoint(Some(sse(&events))).await;
    let mut p = provider(&ep, Arc::new(NoKey));
    p.kernel = file_bridge_kernel(&tmp, json!({"call": ["append"]})).await;
    p.usage = fresh_usage();
    p.usage_log = Some("usage.jsonl".into());
    p.file_bridge_id = Some("fb".into());
    fantastic_kernel::test_support::as_agent("ant", async {
        let msgs = [json!({"role": "user", "content": "hi"})];
        let mut s = p.chat(&msgs, None).await.map_err(|e| e.message).unwrap();
        assert!(s.next().await.is_some(), "its first text came");
        drop(s);
    })
    .await;
    let lines = lines_in(&tmp.path().join("usage.jsonl"), 1, &p.usage).await;
    assert_eq!(lines[0]["input_tokens"], json!(100), "{lines:?}");
    assert_eq!(lines[0]["cache_read_tokens"], json!(1000), "{lines:?}");
    server.abort();
}

/// No `append` line on the bridge: the log is refused by the gate, said in the usage report, and the pass is not failed.
#[tokio::test]
async fn a_usage_log_with_no_line_on_the_bridge_is_refused() {
    let tmp = TempDir::new().unwrap();
    let mut events = vec![usage_start(10, 0, 0), text("a")];
    events.extend(usage_stop(5));
    let (_s, ep) = api(200, sse(&events)).await;
    let mut p = provider(&ep, Arc::new(NoKey));
    p.kernel = file_bridge_kernel(&tmp, Value::Null).await;
    p.usage = fresh_usage();
    p.usage_log = Some("usage.jsonl".into());
    p.file_bridge_id = Some("fb".into());
    assert_eq!(
        fantastic_kernel::test_support::as_agent("ant", drain(&p, None))
            .await
            .unwrap(),
        "a"
    );
    let err = p
        .usage
        .lock()
        .unwrap()
        .log_error
        .clone()
        .unwrap_or_default();
    assert!(err.contains("usage.jsonl"), "{err}");
    assert!(!tmp.path().join("usage.jsonl").exists());
}

#[tokio::test]
async fn a_usage_log_with_no_file_bridge_is_reported_not_written() {
    let tmp = TempDir::new().unwrap();
    let mut events = vec![usage_start(10, 0, 0), text("a")];
    events.extend(usage_stop(5));
    let (_s, ep) = api(200, sse(&events)).await;
    let mut p = provider(&ep, Arc::new(NoKey));
    p.usage = fresh_usage();
    p.usage_log = Some("usage.jsonl".into());
    drain(&p, None).await.unwrap();
    let err = p
        .usage
        .lock()
        .unwrap()
        .log_error
        .clone()
        .unwrap_or_default();
    assert!(err.contains("no file_bridge_id"), "{err}");
    assert!(!tmp.path().join("usage.jsonl").exists());
}

#[test]
fn the_new_fields_are_validated() {
    let rec = serde_json::Map::new();
    let check = |m: Value| at_the_write(m.as_object().unwrap(), &rec);
    for (bad, field) in [
        (json!({"long_context_tokens": 0}), "long_context_tokens"),
        (json!({"long_context_tokens": "x"}), "long_context_tokens"),
        (
            json!({"price_input_long_per_mtok": -1}),
            "price_input_long_per_mtok",
        ),
        (json!({"usage_log": ""}), "usage_log"),
        (
            json!({"price_cache_write_1h_per_mtok": -1}),
            "price_cache_write_1h_per_mtok",
        ),
    ] {
        assert!(
            check(bad.clone()).is_some_and(|e| e.contains(field)),
            "{bad}"
        );
    }
}

#[tokio::test]
async fn the_stream_sets_last_prompt_tokens_and_the_counts() {
    let mut events = vec![usage_start(100, 400, 1000), text("ok")];
    events.extend(usage_stop(35));
    let (_s, ep) = api(200, sse(&events)).await;
    let mut p = provider(&ep, Arc::new(NoKey));
    p.usage = fresh_usage();
    assert_eq!(drain(&p, None).await.unwrap(), "ok");
    let report = p.report();
    assert_eq!(report.prompt_tokens, Some(1500));
    assert_eq!(report.completion_tokens, Some(35));
    let u = p.usage.lock().unwrap();
    assert_eq!(
        (u.requests, u.input, u.cache_write, u.cache_read, u.output),
        (1, 100, 400, 1000, 35)
    );
}

#[tokio::test]
async fn two_passes_accumulate_and_a_side_call_counts_too() {
    let mut first = vec![usage_start(100, 400, 0), text("a")];
    first.extend(usage_stop(10));
    let mut second = vec![usage_start(50, 0, 900), text("b")];
    second.extend(usage_stop(20));
    let (_s1, ep1) = api(200, sse(&first)).await;
    let (_s2, ep2) = api(200, sse(&second)).await;
    let usage = fresh_usage();
    let mut p = provider(&ep1, Arc::new(NoKey));
    p.usage = Arc::clone(&usage);
    drain(&p, None).await.unwrap();
    p.endpoint = ep2;
    drain(&p, Some(500)).await.unwrap();
    let u = usage.lock().unwrap();
    assert_eq!(
        (u.requests, u.input, u.cache_write, u.cache_read, u.output),
        (2, 150, 400, 900, 30)
    );
}

#[test]
fn hit_rate_and_saved_tokens_follow_the_formulas() {
    let u = Usage {
        requests: 1,
        input: 100,
        cache_write: 400,
        cache_read: 1000,
        output: 0,
        ..Usage::default()
    };
    let s = u.snapshot("", &Prices::default());
    assert_eq!(s["prompt_tokens"], json!(1500));
    assert_eq!(s["saved_tokens"], json!(800)); // 0.9*1000 - 0.25*400
    let hit = s["hit_rate"].as_f64().unwrap();
    assert!((hit - 1000.0 / 1500.0).abs() < 1e-12, "{hit}");
    assert!(s.get("cost_usd").is_none() && s.get("saved_usd").is_none());
    // a write that is never read is a loss: negative, reported, never clamped
    let w = Usage {
        input: 10,
        cache_write: 400,
        ..Usage::default()
    };
    let s = w.snapshot("", &Prices::default());
    assert_eq!(s["saved_tokens"], json!(-100));
    assert_eq!(s["hit_rate"].as_f64(), Some(0.0));
    // nothing counted: no prompt, no hit rate
    assert_eq!(
        Usage::default().snapshot("", &Prices::default())["hit_rate"],
        json!(0)
    );
    // halves round to even
    assert_eq!(saved_tokens(5, 0), 4);
    assert_eq!(saved_tokens(0, 2), 0);
    assert_eq!(saved_tokens(0, 3), -1);
    assert_eq!(saved_tokens(1, 0), 1);
}

#[test]
fn prices_on_the_record_add_cost_and_saving_in_usd() {
    let u = Usage {
        requests: 1,
        input: 100,
        cache_write: 400,
        cache_read: 1000,
        output: 50,
        ..Usage::default()
    };
    let s = u.snapshot(
        "",
        &Prices {
            input: Some(3.0),
            output: Some(15.0),
            input_long: None,
            output_long: None,
            ..Prices::default()
        },
    );
    let cost = (100.0 + 1.25 * 400.0 + 0.1 * 1000.0) * 3.0 / 1e6 + 50.0 * 15.0 / 1e6;
    assert!((s["cost_usd"].as_f64().unwrap() - cost).abs() < 1e-12);
    assert!((s["saved_usd"].as_f64().unwrap() - 800.0 * 3.0 / 1e6).abs() < 1e-12);
    // one price without the other: neither field
    let s = u.snapshot(
        "",
        &Prices {
            input: Some(3.0),
            output: None,
            input_long: None,
            output_long: None,
            ..Prices::default()
        },
    );
    assert!(s.get("cost_usd").is_none() && s.get("saved_usd").is_none());
}

/// #970: the usage reply breaks the cost down; the parts sum to `cost_usd`.
#[test]
fn the_usage_breakdown_sums_to_the_total_by_hand() {
    let mut u = Usage::default();
    u.bump("claude-haiku-5-5", Some("chat_a"), |c| {
        c.requests += 1;
        c.input += 1000;
        c.cache_write += 400;
        c.cache_write_1h += 100;
        c.cache_read += 2000;
        c.output += 300;
    });
    let book = PriceBook::of(
        json!({"prices": {"claude-haiku-5-5": {"input": 1.0, "output": 5.0, "cache_read": 0.1}},
               "price_cache_write_1h_per_mtok": 2.0})
        .as_object()
        .unwrap(),
    );
    let s = u.snapshot_priced(&book);
    // by hand: 1000*1 + (400*1.25 + 100*2) + 2000*0.1 + 300*5, per million
    let (unc, w, r, o) = (1000.0, 400.0 * 1.25 + 100.0 * 2.0, 200.0, 1500.0);
    let f = |k: &str| s[k].as_f64().unwrap_or_else(|| panic!("{k} in {s}"));
    assert!((f("uncached_usd") - unc / 1e6).abs() < 1e-15, "{s}");
    assert!((f("cache_write_usd") - w / 1e6).abs() < 1e-15, "{s}");
    assert!((f("cache_read_usd") - r / 1e6).abs() < 1e-15, "{s}");
    assert!((f("output_usd") - o / 1e6).abs() < 1e-15, "{s}");
    assert!(
        (f("cost_usd") - (unc + w + r + o) / 1e6).abs() < 1e-15,
        "{s}"
    );
    // saved: reads at 0.9 off, writes cost 0.25 and 1.0 over input
    let saved = 2000.0 * 0.9 - 400.0 * 0.25 - 100.0 * 1.0;
    assert!((f("saved_usd") - saved / 1e6).abs() < 1e-15, "{s}");
    // the calling chat's share carries the same breakdown
    let a = &s["by_agent"]["chat_a"];
    assert!(
        (a["cost_usd"].as_f64().unwrap() - f("cost_usd")).abs() < 1e-15,
        "{s}"
    );
    assert!(
        a["uncached_usd"].is_number() && a["output_usd"].is_number(),
        "{s}"
    );
    // no prices: no cost anywhere, never 0
    let bare = u.snapshot_priced(&PriceBook::default());
    for k in [
        "cost_usd",
        "uncached_usd",
        "cache_write_usd",
        "cache_read_usd",
        "output_usd",
        "saved_usd",
    ] {
        assert!(bare.get(k).is_none(), "{k} in {bare}");
    }
}

#[test]
fn sonnet_cache_reads_bill_at_a_twentieth_of_input() {
    let u = Usage {
        requests: 1,
        cache_read: 1_000_000,
        ..Usage::default()
    };
    let p = Prices {
        input: Some(3.0),
        output: Some(15.0),
        input_long: None,
        output_long: None,
        ..Prices::default()
    };
    let s = u.snapshot("claude-sonnet-5-5", &p);
    assert!(
        (s["cost_usd"].as_f64().unwrap() - 0.15).abs() < 1e-12,
        "{s}"
    );
    // Opus 5.5 too, and a dated id is the same model
    let s = u.snapshot("claude-opus-5-5-20260601", &p);
    assert!(
        (s["cost_usd"].as_f64().unwrap() - 0.15).abs() < 1e-12,
        "{s}"
    );
}

#[test]
fn haiku_cache_reads_bill_at_a_tenth() {
    let u = Usage {
        requests: 1,
        cache_read: 1_000_000,
        ..Usage::default()
    };
    let p = Prices {
        input: Some(1.0),
        output: Some(5.0),
        input_long: None,
        output_long: None,
        ..Prices::default()
    };
    let s = u.snapshot("claude-haiku-5-5", &p);
    assert!(
        (s["cost_usd"].as_f64().unwrap() - 0.10).abs() < 1e-12,
        "{s}"
    );
    // the long-context bucket: every rate x5 with its own input price
    let u = Usage {
        requests: 1,
        long_requests: 1,
        long_cache_read: 1_000_000,
        ..Usage::default()
    };
    let p = Prices {
        input: Some(1.0),
        output: Some(5.0),
        input_long: Some(5.0),
        output_long: Some(25.0),
        ..Prices::default()
    };
    let s = u.snapshot("claude-haiku-5-5", &p);
    assert!(
        (s["cost_usd"].as_f64().unwrap() - 0.50).abs() < 1e-12,
        "{s}"
    );
}

#[test]
fn one_hour_cache_writes_bill_at_twice_input() {
    let p = Prices {
        input: Some(3.0),
        output: Some(15.0),
        input_long: None,
        output_long: None,
        ..Prices::default()
    };
    let u = Usage {
        requests: 1,
        cache_write_1h: 1_000_000,
        ..Usage::default()
    };
    let s = u.snapshot("claude-sonnet-5-5", &p);
    assert!((s["cost_usd"].as_f64().unwrap() - 6.0).abs() < 1e-12, "{s}");
    assert_eq!(s["cache_write_tokens"], json!(1_000_000));
    let five = Usage {
        requests: 1,
        cache_write: 1_000_000,
        ..Usage::default()
    };
    let s = five.snapshot("claude-sonnet-5-5", &p);
    assert!(
        (s["cost_usd"].as_f64().unwrap() - 3.75).abs() < 1e-12,
        "{s}"
    );
}

#[tokio::test]
async fn a_one_hour_cache_write_is_counted_apart_from_the_five_minute_one() {
    let mut start = usage_start(50, 100, 0);
    start["message"]["usage"]["cache_creation"] =
        json!({"ephemeral_5m_input_tokens": 60, "ephemeral_1h_input_tokens": 40});
    let mut events = vec![start, text("ok")];
    events.extend(usage_stop(10));
    let (_s, ep) = api(200, sse(&events)).await;
    let mut p = provider(&ep, Arc::new(NoKey));
    p.usage = fresh_usage();
    drain(&p, None).await.unwrap();
    let u = p.usage.lock().unwrap();
    assert_eq!((u.cache_write, u.cache_write_1h), (60, 40));
    assert_eq!(
        u.snapshot("", &Prices::default())["cache_write_tokens"],
        json!(100)
    );
}

/// Adds counts to `model`'s share of the agent's since-boot usage, and to the total.
fn spend(kernel: &Kernel, id: &AgentId, model: &str, f: impl Fn(&mut Usage)) {
    usage_of(kernel, id).lock().unwrap().bump(model, None, f);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_record_without_cache_prices_uses_the_model_defaults() {
    let tmp = TempDir::new().unwrap();
    let base = json!({"model": "claude-sonnet-5-5", "prices": {"claude-sonnet-5-5": {"input": 3.0, "output": 15.0}}});
    let kernel = mk_with_id(
        &tmp,
        "http://unused.test/v1/messages",
        base.clone(),
        "f314a",
    )
    .await;
    spend(&kernel, &AgentId::from("f314a"), "claude-sonnet-5-5", |u| {
        u.cache_read = 1_000_000
    });
    let got = call(&kernel, "f314a", json!({"type": "usage"})).await;
    assert!(
        (got["cost_usd"].as_f64().unwrap() - 0.15).abs() < 1e-12,
        "{got}"
    );
    // an explicit cache-read price on the record wins over the model default
    let tmp2 = TempDir::new().unwrap();
    let mut explicit = base;
    explicit["prices"]["claude-sonnet-5-5"]["cache_read"] = json!(0.30);
    let kernel = mk_with_id(&tmp2, "http://unused.test/v1/messages", explicit, "f314b").await;
    spend(&kernel, &AgentId::from("f314b"), "claude-sonnet-5-5", |u| {
        u.cache_read = 1_000_000
    });
    let got = call(&kernel, "f314b", json!({"type": "usage"})).await;
    assert!(
        (got["cost_usd"].as_f64().unwrap() - 0.30).abs() < 1e-12,
        "{got}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_usage_verb_returns_the_counts() {
    let tmp = TempDir::new().unwrap();
    let kernel = mk_with(
        &tmp,
        "http://unused.test/v1/messages",
        json!({"prices": {MODEL: {"input": 3.0, "output": 15.0}}}),
    )
    .await;
    spend(&kernel, &AgentId::from("a1"), MODEL, |u| {
        (u.requests, u.input, u.cache_write, u.cache_read) = (1, 100, 400, 1000);
    });
    let got = call(&kernel, "a1", json!({"type": "usage"})).await;
    assert_eq!(got["cache_read_tokens"], json!(1000));
    assert_eq!(got["saved_tokens"], json!(800));
    assert!(got.get("cost_usd").is_some() && got.get("saved_usd").is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reflect_carries_the_usage_and_the_caching_mode() {
    let tmp = TempDir::new().unwrap();
    let kernel = mk_with(
        &tmp,
        "http://unused.test/v1/messages",
        json!({"caching": "provider_cache"}),
    )
    .await;
    let r = call(&kernel, "a1", json!({"type": "reflect"})).await;
    assert_eq!(r["caching"], json!("provider_cache"));
    assert!(r.get("prompt_cache").is_none(), "{r}");
    assert!(r["usage"]["prompt_tokens"].is_number(), "{r}");
    assert!(r["usage"]["saved_tokens"].is_number(), "{r}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleting_an_agent_drops_its_counts() {
    let tmp = TempDir::new().unwrap();
    let endpoint = "http://unused.test/v1/messages";
    let kernel = mk_with_id(&tmp, endpoint, json!({}), "gone1").await;
    {
        let counts = usage_of(&kernel, &AgentId::from("gone1"));
        let mut u = counts.lock().unwrap();
        (u.requests, u.input, u.cache_write, u.cache_read) = (1, 100, 400, 1000);
    }
    let r = call(
        &kernel,
        "kernel_state",
        json!({"type": "delete_agent", "id": "gone1"}),
    )
    .await;
    assert_eq!(r["deleted"], json!(true), "{r}");
    assert!(!shared(&kernel).usage.lock().unwrap().contains_key("gone1"));
    let kernel = mk_with_id(&tmp, endpoint, json!({}), "gone1").await;
    let zero = call(&kernel, "gone1", json!({"type": "usage"})).await;
    assert_eq!(zero["requests"], json!(0), "{zero}");
    assert_eq!(zero["cache_read_tokens"], json!(0), "{zero}");
}

#[test]
fn the_record_refuses_a_bad_caching_mode_or_primer_or_price() {
    let check = |meta: Value| at_the_write(meta.as_object().unwrap(), &rec(json!({})));
    assert_eq!(check(json!({"caching": "provider_cache"})), None);
    assert_eq!(check(json!({"caching": "none"})), None);
    assert_eq!(
        check(json!({"prices": {"m": {"input": 3, "output": 15}}})),
        None
    );
    for (bad, field) in [
        (json!({"caching": "always"}), "caching"),
        (json!({"caching": true}), "caching"),
        // a retired key is no field of the record
        (json!({"prompt_cache": true}), "prompt_cache"),
    ] {
        assert!(
            check(bad.clone()).is_some_and(|e| e.contains(field)),
            "{bad}"
        );
    }
    assert!(check(json!({"prices": {"m": {"input": 3, "output": "x"}}}))
        .unwrap()
        .contains("prices.m.output"));
    assert!(
        check(json!({"prices": {"m": {"input": true, "output": 1}}}))
            .unwrap()
            .contains("prices.m.input")
    );
    assert!(check(json!({"prices": {"m": {"input": -1, "output": 1}}}))
        .unwrap()
        .contains("prices.m.input"));
    assert!(check(json!({"prices": {"m": {"input": 1}}}))
        .unwrap()
        .contains("prices.m.output"));
    assert!(
        check(json!({"prices": {"m": {"input": 1, "output": 1, "cache_read": -1}}}))
            .unwrap()
            .contains("prices.m.cache_read")
    );
    assert!(check(json!({"prices": [1]})).unwrap().contains("prices"));
    let declared = fantastic_kernel::verbs::record_fields(&RECORD);
    let names: Vec<&str> = declared["fields"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["name"].as_str())
        .collect();
    assert!(names.contains(&"caching"));
    assert!(names.contains(&"thinking_display"));
    assert!(!names.contains(&"prompt_cache"));
    assert!(names.contains(&"prices"));
    for gone in [
        "price_input_per_mtok",
        "price_output_per_mtok",
        "price_cache_read_per_mtok",
        "price_cache_write_5m_per_mtok",
    ] {
        assert!(!names.contains(&gone), "{gone} is replaced by prices");
    }
}

/// A kernel with the agent [`STALL_AGENT`] on a memory store, its record naming `endpoint` and
/// the given extra fields — the whole pass runs through ai-core, the read clock
/// included (#177).
async fn mk_with_store(
    tmp: &TempDir,
    endpoint: &str,
    extra: Value,
    chat_extra: Value,
) -> Arc<Kernel> {
    mk_with_store_id(tmp, endpoint, extra, chat_extra, STALL_AGENT).await
}

/// [`mk_with_store`] for the agent `id`.
async fn mk_with_store_id(
    tmp: &TempDir,
    endpoint: &str,
    extra: Value,
    chat_extra: Value,
    id: &str,
) -> Arc<Kernel> {
    let mut kernel = Kernel::new();

    kernel.bundles.register(
        fantastic_ai_core::chat_bundle::HANDLER_MODULE,
        fantastic_ai_core::chat_bundle::AiChatBundle,
    );
    kernel.bundles.register(HANDLER_MODULE, AnthropicBundle);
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
    let memory = fantastic_ram_store::test_support::memory_meta(
        &kernel,
        id,
        json!({"cli": {"call": ["*"]}}),
    )
    .await;
    let mut payload = json!({
        "type": "create_agent",
        "parent_id": "kernel",
        "handler_module": HANDLER_MODULE,
        "id": id,
        "endpoint": endpoint,
        "model": MODEL,
        "context_window": 200_000,
    });
    for (k, v) in memory
        .into_iter()
        .chain(extra.as_object().cloned().unwrap_or_default())
    {
        payload[k] = v;
    }
    let r = call(&kernel, "kernel_state", payload).await;
    assert_eq!(r["id"], json!(id), "{r}");
    // the pass's output budget is the provider's (#632): named, so no model entry is read;
    // the chat's own fields (`chat_extra`) are its record's
    let r = call(
        &kernel,
        "kernel_state",
        json!({"type": "update_agent", "id": id, "max_tokens": 1000}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
    let chat = pair_chat(&kernel, &AgentId::from(id)).await;
    let mut up = json!({"type": "update_agent", "id": chat.as_str()});
    for (k, v) in chat_extra.as_object().cloned().unwrap_or_default() {
        up[k] = v;
    }
    if up.as_object().is_some_and(|o| o.len() > 2) {
        let r = call(&kernel, "kernel_state", up).await;
        assert!(r.get("error").is_none(), "{r}");
    }
    kernel
}

/// The process-global pass state is keyed by agent id, so this pass has an id of
/// its own: no other test's `a1` can hold its lock or its in-flight entry.
const STALL_AGENT: &str = "stall_pass";

/// THE WHOLE PATH (#177): a stream that answers its first events and then goes
/// silent ends its pass after the record's `stream_idle_seconds`. The pass stores
/// an error row naming the stall, `status` reports the pass done with
/// `reason='error'` and nothing generating.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stalled_api_stream_ends_the_pass_with_an_error_row() {
    let (ep, server) = stalling_endpoint(Some(sse(&[start(), text("half")]))).await;
    let tmp = TempDir::new().unwrap();
    // the failed pass is not re-run (#795): its error row and status end it
    let kernel = mk_with_store(&tmp, &ep, json!({"stream_idle_seconds": 0.2}), json!({})).await;
    // the chat names a max_tokens, which the model entry caps (#940); the maximum kept
    // from an earlier pass on this model stands in for that read, so the silent endpoint
    // sees the pass alone
    let kept = server::kept_key(&AgentId::from(STALL_AGENT), &rec(json!({"endpoint": ep})));
    crate::shared(&kernel)
        .budgets
        .lock()
        .expect("budgets poisoned")
        .insert(kept, 64000);
    let started = std::time::Instant::now();
    let r = call(
        &kernel,
        STALL_AGENT,
        json!({"type": "send", "text": "hi", "client_id": "t"}),
    )
    .await;
    assert_eq!(r["accepted"], json!(true), "{r}");
    assert!(
        fantastic_ai::state::settle(&kernel, Duration::from_secs(20)).await,
        "the agents never went quiet"
    );
    server.abort();
    assert!(
        started.elapsed() < Duration::from_secs(30),
        "{:?}",
        started.elapsed()
    );
    let rows = call(&kernel, STALL_AGENT, json!({"type": "rows"})).await;
    let errors: Vec<&Value> = rows["rows"]
        .as_array()
        .map(|rs| {
            rs.iter()
                .filter(|r| r.get("kind").and_then(Value::as_str) == Some("error"))
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(errors.len(), 1, "{rows}");
    let content = errors[0]["content"].as_str().unwrap_or_default();
    assert!(content.contains("stream_stalled"), "{content}");
    assert!(content.contains("sent no bytes for 0.2s"), "{content}");
    assert!(content.contains(&ep), "{content}");
    // nothing is generating
    let mut status = json!({});
    for _ in 0..500 {
        status = call(&kernel, STALL_AGENT, json!({"type": "status"})).await;
        if status["generating"] == json!(false) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(status["generating"], json!(false), "{status}");
}

// ─── the models verb ─────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_models_verb_lists_the_keys_models() {
    let tmp = TempDir::new().unwrap();
    let srv = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(
            ResponseTemplate::new(200).set_body_string(
                json!({"data": [
                    {"id": "claude-haiku-5-5", "display_name": "Haiku",
                     "max_input_tokens": 200000, "max_tokens": 64000},
                    {"id": "x"}
                ]})
                .to_string(),
            ),
        )
        .mount(&srv)
        .await;
    let ep = format!("{}/v1/messages", srv.uri());
    let kernel = mk(&tmp, &ep).await;
    let r = call(&kernel, "a1", json!({"type": "models"})).await;
    // a record that lists no models: the provider asks its API, and answers the names
    assert_eq!(r["models"], json!(["claude-haiku-5-5", "x"]), "{r}");
    let reqs = srv.received_requests().await.unwrap_or_default();
    assert!(
        reqs[0]
            .url
            .query()
            .unwrap_or_default()
            .contains("limit=1000"),
        "{}",
        reqs[0].url
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_models_verb_names_a_refusing_api() {
    let tmp = TempDir::new().unwrap();
    let srv = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&srv)
        .await;
    let ep = format!("{}/v1/messages", srv.uri());
    let kernel = mk(&tmp, &ep).await;
    let r = call(&kernel, "a1", json!({"type": "models"})).await;
    let err = r["error"].as_str().unwrap_or_default();
    assert!(err.contains("401"), "{r}");
    assert!(err.contains("credentials"), "{err}");
}

#[test]
fn effort_and_thinking_display_shape_the_body() {
    let msgs = [json!({"role": "user", "content": "hi"})];
    let mut p = provider("http://x/v1/messages", Arc::new(NoKey));
    p.effort = Some(Effort::High);
    p.thinking_display = Some("omitted".into());
    let b = p.body(&msgs, None);
    assert_eq!(b["output_config"], json!({"effort": "high"}));
    assert_eq!(
        b["thinking"],
        json!({"type": "adaptive", "display": "omitted"}),
        "{b}"
    );

    let mut p = provider("http://x/v1/messages", Arc::new(NoKey));
    p.thinking_display = Some("summarized".into());
    let b = p.body(&msgs, None);
    assert_eq!(
        b["thinking"],
        json!({"type": "adaptive", "display": "summarized"})
    );
    assert!(b.get("output_config").is_none(), "{b}");

    let p = provider("http://x/v1/messages", Arc::new(NoKey));
    let b = p.body(&msgs, None);
    assert!(
        b.get("output_config").is_none() && b.get("thinking").is_none(),
        "{b}"
    );
}

/// THE OLD THINKING FIELDS ARE GONE (#965): a provider record carrying `thinking_budget`
/// is refused at the write, naming it; a bad display is refused, and `thinking_display`
/// stays the provider's, as `effort` is (#632).
#[test]
fn an_old_thinking_field_or_a_bad_display_is_refused() {
    for (meta, fragment) in [
        (json!({"effort": "highest"}), "effort"),
        (json!({"thinking_budget": 2048}), "thinking_budget"),
        (json!({"thinking_display": "verbose"}), "thinking_display"),
    ] {
        let err = at_the_write(meta.as_object().unwrap(), &rec(json!({}))).unwrap_or_default();
        assert!(err.contains(fragment), "{meta}: {err}");
    }
    assert_eq!(
        at_the_write(
            json!({"thinking_display": "omitted"}).as_object().unwrap(),
            &rec(json!({}))
        ),
        None
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_models_verb_refuses_a_body_that_is_not_a_model_list() {
    let tmp = TempDir::new().unwrap();
    let srv = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_string("<html>proxy</html>"))
        .mount(&srv)
        .await;
    let ep = format!("{}/v1/messages", srv.uri());
    let kernel = mk(&tmp, &ep).await;
    let r = call(&kernel, "a1", json!({"type": "models"})).await;
    let err = r["error"].as_str().unwrap_or_default();
    assert!(err.contains("not a model list"), "{r}");
}

// ─── the counts across a restart (#308) ─────────────────────────────────────

/// A disk-backed kernel on `tmp`, booted the way a daemon boots (lockless): the
/// root loader, the record writer and a store wired for records. The first boot
/// seeds the root; a later one reads what the first left on disk.
async fn boot_disk(tmp: &TempDir) -> Arc<Kernel> {
    let store = tmp.path().join(".fantastic");
    let mut reg = fantastic_kernel::BundleRegistry::new();
    fantastic_kernel::test_support::register_root_loader(&mut reg);
    fantastic_kernel::test_support::register_fake_store(&mut reg, &store);
    reg.register(HANDLER_MODULE, AnthropicBundle);
    let mut booted = fantastic_kernel::bootstrap::bootstrap(
        reg,
        fantastic_kernel::bootstrap::BootstrapOptions::one_shot(
            tmp.path().join(".fantastic"),
            tmp.path(),
        ),
    )
    .expect("boot");
    booted.write_seed().expect("seed");
    let kernel = booted.kernel;
    fantastic_kernel::test_support::boot_root(&kernel).await;
    if !kernel.agent_ids().iter().any(|id| id.as_str() == "store") {
        fantastic_kernel::test_support::wire_fake_store(&kernel, &store).await;
    }
    kernel
}

/// Creates agent `id` on a disk kernel, pointed at `endpoint`, and writes it down.
async fn create_disk_agent(kernel: &Arc<Kernel>, id: &str, endpoint: &str, extra: Value) {
    let mut payload = json!({"type": "create_agent", "parent_id": "kernel", "handler_module": HANDLER_MODULE, "id": id});
    let mut record = rec(json!({}));
    record.extend(extra.as_object().cloned().unwrap_or_default());
    record.insert("endpoint".into(), json!(endpoint));
    for (k, v) in record {
        payload[k] = v;
    }
    let r = call(kernel, "kernel_state", payload).await;
    assert_eq!(r["id"], json!(id), "{r}");
    kernel.flush_records().await;
}

/// A restart, in-process: a fresh kernel boots the same dir, holding none of the counts
/// the old one did, and reads what the disk kept.
async fn restart(tmp: &TempDir) -> Arc<Kernel> {
    boot_disk(tmp).await
}

/// One request's stream: 100 uncached input, 400 written, 1000 read, `out` output.
fn pass_events(out: i64) -> String {
    let mut ev = vec![usage_start(100, 400, 1000), text("ok")];
    ev.extend(usage_stop(out));
    sse(&ev)
}

/// One pass through the agent's own provider, as a send runs it (the chat's `max_tokens`
/// laid over the record), stream drained.
async fn pass(kernel: &Arc<Kernel>, id: &str) {
    // the provider's pass runs in its own dispatch: what it writes is its own send
    fantastic_kernel::test_support::as_agent(AgentId::from(id), async {
        let mut pass = helpers::agent_meta(&AgentId::from(id), kernel);
        pass.insert("max_tokens".into(), json!(8000));
        let endpoint = pass
            .get("endpoint")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let (tx, rx) = tokio::sync::oneshot::channel();
        fantastic_ai::credentials::key_reader(&AgentId::from(id), kernel, NAME, false)
            .key(&endpoint, tx, |tx, key| async move {
                let _ = tx.send(key);
            })
            .await;
        let key = rx.await.expect("the key read ran its next step");
        let p = build_provider_with(&AgentId::from(id), kernel, pass, key, None);
        let msgs = [json!({"role": "user", "content": "hi"})];
        let mut s = p
            .chat(&msgs, None)
            .await
            .unwrap_or_else(|e| panic!("{}", e.message));
        while let Some(ev) = s.next().await {
            ev.unwrap_or_else(|e| panic!("{}", e.message));
        }
    })
    .await;
    usage_written(kernel, id).await;
}

/// Until the agent's usage file holds every count so far (its writer is idle).
async fn usage_written(kernel: &Kernel, id: &str) {
    if let Some(file) = Sidecar::of(&AgentId::from(id), kernel) {
        file.written().await;
    }
}

fn priced() -> Value {
    json!({"prices": {"claude-test-5": {"input": 3.0, "output": 15.0}}})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn usage_survives_a_restart() {
    let tmp = TempDir::new().unwrap();
    let (_srv, ep) = api(200, pass_events(35)).await;
    let kernel = boot_disk(&tmp).await;
    create_disk_agent(&kernel, "u_restart", &ep, json!({})).await;
    pass(&kernel, "u_restart").await;
    let agent_dir = tmp.path().join(".fantastic/agents/u_restart");
    assert!(
        agent_dir.join("usage.json").is_file(),
        "no sidecar in {agent_dir:?}"
    );
    let kernel = restart(&tmp).await;
    let got = call(&kernel, "u_restart", json!({"type": "usage"})).await;
    assert_eq!(got["requests"], json!(1), "{got}");
    assert_eq!(got["output_tokens"], json!(35), "{got}");
    assert_eq!(got["cache_read_tokens"], json!(1000), "{got}");
}

/// Until the agent's store holds its total of `requests`: the row is written after the pass.
async fn stored_usage(kernel: &Arc<Kernel>, id: &str, requests: i64) {
    let end = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    let agent = AgentId::from(id);
    loop {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let read = fantastic_ai::remote_provider::kept_usage(&agent, kernel, tx, |tx, v| async {
            let _ = tx.send(v);
        });
        fantastic_kernel::test_support::as_agent(agent.clone(), read).await;
        let kept = rx.await.expect("the read ran its next step");
        if kept
            .as_ref()
            .is_some_and(|v| v["requests"] == json!(requests))
        {
            return;
        }
        assert!(tokio::time::Instant::now() < end, "never stored: {kept:?}");
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn usage_survives_a_restart_through_the_params_store() {
    let tmp = TempDir::new().unwrap();
    let (_srv, ep) = api(200, pass_events(35)).await;
    let kernel = mk_unbounded_store(&tmp, &ep, "u_store", json!({})).await;
    pass(&kernel, "u_store").await;
    assert!(
        !Sidecar::of(&AgentId::from("u_store"), &kernel).is_some_and(|f| f.path().is_file()),
        "this agent has no usage file"
    );
    stored_usage(&kernel, "u_store", 1).await;
    // a restart: the counts this process held are gone, the store kept its row
    forget_counts(&kernel, "u_store");
    let got = call(&kernel, "u_store", json!({"type": "usage"})).await;
    assert_eq!(got["requests"], json!(1), "{got}");
    assert_eq!(got["output_tokens"], json!(35), "{got}");
    assert_eq!(got["cache_read_tokens"], json!(1000), "{got}");
    // a new pass adds to what the store held
    pass(&kernel, "u_store").await;
    stored_usage(&kernel, "u_store", 2).await;
    forget_counts(&kernel, "u_store");
    let got = call(&kernel, "u_store", json!({"type": "usage"})).await;
    assert_eq!(got["requests"], json!(2), "{got}");
}

/// THE TOTAL IS KEPT ONCE (#1321): a provider whose `usage.json` holds it writes no row in
/// its params store, whose rows nothing removes; one whose file cannot be written keeps it
/// there.
#[tokio::test]
async fn a_total_the_usage_file_holds_is_not_stored_again() {
    let tmp = TempDir::new().unwrap();
    let (_srv, ep) = api(200, pass_events(35)).await;
    let kernel = mk_unbounded_store(&tmp, &ep, "u_rows", json!({})).await;
    let id = AgentId::from("u_rows");
    let mut p = provider(&ep, Arc::new(NoKey));
    p.kernel = Arc::clone(&kernel);
    p.agent_id = "u_rows".into();
    p.usage = fresh_usage();
    let file = tmp.path().join("usage.json");
    let stored = || async {
        let (tx, rx) = tokio::sync::oneshot::channel();
        fantastic_ai::remote_provider::kept_usage(&id, &kernel, tx, |tx, v| async move {
            let _ = tx.send(v);
        })
        .await;
        rx.await.expect("the read ran its next step")
    };
    fantastic_kernel::test_support::as_agent(id.clone(), async {
        let kept = Sidecar::at(file.clone());
        p.usage_file = Some(Arc::clone(&kept));
        drain(&p, None).await.unwrap();
        drain(&p, None).await.unwrap();
        kept.written().await;
        let written: Value =
            serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(written["requests"], json!(2), "{written}");
        assert_eq!(stored().await, None, "the file holds the total already");
        p.usage_file = Some(Sidecar::at(tmp.path().join("no_such_dir/usage.json")));
        drain(&p, None).await.unwrap();
        assert_eq!(stored().await.expect("kept")["requests"], json!(3));
    })
    .await;
}

/// STREAMS WRITING AT ONCE (#1321): each write of `usage.json` succeeds and the last one
/// holds every count; an error of an earlier write goes with the next one that succeeds.
#[test]
fn streams_that_persist_at_once_all_write_and_a_later_write_clears_the_error() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().join("agent");
    let file = Sidecar::at(dir.join("usage.json"));
    let (usage, base) = (fresh_usage(), fresh_usage());
    let stream = || SseState {
        buf: Vec::new(),
        wrap: ThinkWrap::new(fantastic_ai::grammar::Grammar::shipped()),
        thought_block: None,
        report: ReportCell::default(),
        usage: Arc::clone(&usage),
        billed_out: 0,
        stopped: false,
        stored: false,
        ended: false,
        line_due: false,
        endpoint: String::new(),
        main_pass_max: None,
        cur_model: MODEL.into(),
        log: StreamLog {
            long_context_tokens: None,
            path: None,
            file_bridge_id: None,
            agent_id: "a1".into(),
            model: MODEL.into(),
            caller: None,
            base: Arc::clone(&base),
            persist_to: Some(Arc::clone(&file)),
            kernel: Arc::new(Kernel::new()),
        },
        cur: RequestCounts::default(),
    };
    let error = || file.error().map_or(Value::Null, Value::String);
    stream().persist();
    assert!(error().is_string(), "the agent's dir is missing");
    std::fs::create_dir(&dir).unwrap();
    stream().persist();
    assert_eq!(error(), Value::Null, "the file is written again");
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                let mut st = stream();
                for _ in 0..100 {
                    usage.lock().unwrap().requests += 1;
                    st.persist();
                    assert!(st.stored, "{}", error());
                }
            });
        }
    });
    assert_eq!(file.read().expect("the file")["requests"], json!(400));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn usage_since_boot_starts_at_zero() {
    let tmp = TempDir::new().unwrap();
    let (_srv, ep) = api(200, pass_events(35)).await;
    let kernel = boot_disk(&tmp).await;
    create_disk_agent(&kernel, "u_since", &ep, json!({})).await;
    pass(&kernel, "u_since").await;
    let kernel = restart(&tmp).await;
    let r = call(&kernel, "u_since", json!({"type": "reflect"})).await;
    assert_eq!(r["usage"]["requests"], json!(1), "{r}");
    assert_eq!(r["usage_since_boot"]["requests"], json!(0), "{r}");
    pass(&kernel, "u_since").await;
    let r = call(&kernel, "u_since", json!({"type": "reflect"})).await;
    assert_eq!(r["usage"]["requests"], json!(2), "{r}");
    assert_eq!(r["usage_since_boot"]["requests"], json!(1), "{r}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cost_usd_accumulates_across_a_restart() {
    let tmp = TempDir::new().unwrap();
    let (_srv, ep) = api(200, pass_events(35)).await;
    let kernel = boot_disk(&tmp).await;
    create_disk_agent(&kernel, "u_cost", &ep, priced()).await;
    pass(&kernel, "u_cost").await;
    let one = call(&kernel, "u_cost", json!({"type": "usage"})).await["cost_usd"]
        .as_f64()
        .expect("cost_usd");
    let kernel = restart(&tmp).await;
    pass(&kernel, "u_cost").await;
    let two = call(&kernel, "u_cost", json!({"type": "usage"})).await["cost_usd"]
        .as_f64()
        .expect("cost_usd");
    // One request: 700 input-side units at $3/Mtok plus 35 output at $15/Mtok.
    assert!((one - 0.002625).abs() < 1e-9, "{one}");
    assert!((two - 2.0 * one).abs() < 1e-12, "{two} vs {one}");
}

/// A `usage.json` THAT CANNOT BE READ IS AN ERROR (#1321): `usage` names it beside this
/// process's own counts, and no request, reset or stop writes over the file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unreadable_usage_file_is_an_error_and_is_never_overwritten() {
    let tmp = TempDir::new().unwrap();
    let (_srv, ep) = api(200, pass_events(35)).await;
    let kernel = boot_disk(&tmp).await;
    create_disk_agent(&kernel, "u_corrupt", &ep, json!({})).await;
    let file = tmp.path().join(".fantastic/agents/u_corrupt/usage.json");
    let broken = "{ not json \u{0}";
    std::fs::write(&file, broken).unwrap();
    let kernel = restart(&tmp).await;
    let got = call(&kernel, "u_corrupt", json!({"type": "usage"})).await;
    let e = got["usage_log_error"].as_str().unwrap_or_default();
    assert!(e.contains("usage.json"), "{got}");
    pass(&kernel, "u_corrupt").await;
    let got = call(
        &kernel,
        "u_corrupt",
        json!({"type": "usage", "reset": true}),
    )
    .await;
    assert_eq!(got["usage_since_boot"]["requests"], json!(1), "{got}");
    let _ = restart(&tmp).await;
    assert_eq!(std::fs::read_to_string(&file).unwrap(), broken);
}

/// `reset` ZEROES THE SAVED TOTALS TOO (#1321): it returns the counts, and the next
/// process starts from zero.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reset_zeroes_the_usage_file_too() {
    let tmp = TempDir::new().unwrap();
    let (_srv, ep) = api(200, pass_events(35)).await;
    let kernel = boot_disk(&tmp).await;
    create_disk_agent(&kernel, "u_reset", &ep, json!({})).await;
    pass(&kernel, "u_reset").await;
    let kernel = restart(&tmp).await;
    pass(&kernel, "u_reset").await;
    let got = call(&kernel, "u_reset", json!({"type": "usage", "reset": true})).await;
    assert_eq!(got["requests"], json!(2), "{got}");
    let got = call(&kernel, "u_reset", json!({"type": "usage"})).await;
    assert_eq!(got["requests"], json!(0), "{got}");
    assert_eq!(got["usage_since_boot"]["requests"], json!(0), "{got}");
    let kernel = restart(&tmp).await;
    let got = call(&kernel, "u_reset", json!({"type": "usage"})).await;
    assert_eq!(got["requests"], json!(0), "{got}");
    assert!(got["by_model"].as_object().unwrap().is_empty(), "{got}");
}

#[test]
fn the_sidecar_keeps_the_one_hour_write_count() {
    let u = Usage {
        cache_write_1h: 40,
        long_cache_write_1h: 7,
        ..Usage::default()
    };
    let back = Usage::from_json(&u.to_json());
    assert_eq!((back.cache_write_1h, back.long_cache_write_1h), (40, 7));
    // A sidecar written before the field existed loads with 0.
    let old = Usage::from_json(&json!({"requests": 3, "cache_write": 5}));
    assert_eq!((old.requests, old.cache_write), (3, 5));
    assert_eq!((old.cache_write_1h, old.long_cache_write_1h), (0, 0));
}

fn pass_events_as(model: &str, out: i64) -> String {
    let mut ev = vec![usage_start_as(model, 100, 400, 1000), text("ok")];
    ev.extend(usage_stop(out));
    sse(&ev)
}

#[tokio::test]
async fn two_models_count_apart_and_sum_to_the_totals() {
    let mut first = vec![usage_start_as("claude-sonnet-5-5", 100, 400, 0), text("a")];
    first.extend(usage_stop(10));
    let mut second = vec![usage_start_as("claude-haiku-5-5", 50, 0, 900), text("b")];
    second.extend(usage_stop(20));
    let (_s1, ep1) = api(200, sse(&first)).await;
    let (_s2, ep2) = api(200, sse(&second)).await;
    let usage = fresh_usage();
    let mut p = provider(&ep1, Arc::new(NoKey));
    p.usage = Arc::clone(&usage);
    drain(&p, None).await.unwrap();
    p.endpoint = ep2;
    drain(&p, None).await.unwrap();
    let u = usage.lock().unwrap();
    let (s, h) = (
        &u.by_model["claude-sonnet-5-5"],
        &u.by_model["claude-haiku-5-5"],
    );
    assert_eq!(
        (s.requests, s.input, s.cache_write, s.cache_read, s.output),
        (1, 100, 400, 0, 10)
    );
    assert_eq!(
        (h.requests, h.input, h.cache_write, h.cache_read, h.output),
        (1, 50, 0, 900, 20)
    );
    assert_eq!(u.by_model.len(), 2);
    assert_eq!(u.requests, s.requests + h.requests);
    assert_eq!(u.input, s.input + h.input);
    assert_eq!(u.cache_write, s.cache_write + h.cache_write);
    assert_eq!(u.cache_read, s.cache_read + h.cache_read);
    assert_eq!(u.output, s.output + h.output);
}

#[tokio::test]
async fn cache_counts_land_on_the_model_that_spent_them() {
    let mut first = vec![usage_start_as("claude-haiku-5-5", 20, 0, 80), text("a")];
    first.extend(usage_stop(5));
    let mut second = vec![usage_start_as("claude-sonnet-5-5", 100, 0, 0), text("b")];
    second.extend(usage_stop(5));
    let (_s1, ep1) = api(200, sse(&first)).await;
    let (_s2, ep2) = api(200, sse(&second)).await;
    let usage = fresh_usage();
    let mut p = provider(&ep1, Arc::new(NoKey));
    p.usage = Arc::clone(&usage);
    drain(&p, None).await.unwrap();
    p.endpoint = ep2;
    drain(&p, None).await.unwrap();
    let s = usage.lock().unwrap().snapshot("", &Prices::default());
    assert_eq!(
        s["by_model"]["claude-haiku-5-5"]["cache_read"],
        json!(80),
        "{s}"
    );
    assert_eq!(
        s["by_model"]["claude-haiku-5-5"]["hit_rate"].as_f64(),
        Some(0.8),
        "{s}"
    );
    assert_eq!(
        s["by_model"]["claude-sonnet-5-5"]["cache_read"],
        json!(0),
        "{s}"
    );
    assert_eq!(
        s["by_model"]["claude-sonnet-5-5"]["cache_write"],
        json!(0),
        "{s}"
    );
    assert_eq!(
        s["by_model"]["claude-sonnet-5-5"]["hit_rate"].as_f64(),
        Some(0.0),
        "{s}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn by_model_survives_a_restart() {
    let tmp = TempDir::new().unwrap();
    let (_srv, ep) = api(200, pass_events_as("claude-haiku-5-5", 35)).await;
    let kernel = boot_disk(&tmp).await;
    create_disk_agent(&kernel, "m_restart", &ep, json!({})).await;
    pass(&kernel, "m_restart").await;
    let before = call(&kernel, "m_restart", json!({"type": "usage"})).await;
    let kernel = restart(&tmp).await;
    let after = call(&kernel, "m_restart", json!({"type": "usage"})).await;
    assert_eq!(after["by_model"], before["by_model"], "{after}");
    assert_eq!(
        after["by_model"]["claude-haiku-5-5"]["requests"],
        json!(1),
        "{after}"
    );
    // an old-format sidecar, without by_model, still loads
    let file = tmp.path().join(".fantastic/agents/m_restart/usage.json");
    let mut old: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    old.as_object_mut().unwrap().remove("by_model");
    std::fs::write(&file, old.to_string()).unwrap();
    let kernel = restart(&tmp).await;
    let got = call(&kernel, "m_restart", json!({"type": "usage"})).await;
    assert_eq!(got["requests"], json!(1), "{got}");
    assert_eq!(got["by_model"], json!({}), "{got}");
}

fn books(prices: Value) -> PriceBook {
    PriceBook::of(prices.as_object().unwrap())
}

#[tokio::test]
async fn two_models_price_apart_and_an_unpriced_one_is_never_zero() {
    let mut first = vec![usage_start_as("claude-sonnet-5-5", 100, 0, 0), text("a")];
    first.extend(usage_stop(10));
    let mut second = vec![usage_start_as("claude-haiku-5-5", 1000, 0, 0), text("b")];
    second.extend(usage_stop(20));
    let (_s1, ep1) = api(200, sse(&first)).await;
    let (_s2, ep2) = api(200, sse(&second)).await;
    let usage = fresh_usage();
    let mut p = provider(&ep1, Arc::new(NoKey));
    p.usage = Arc::clone(&usage);
    drain(&p, None).await.unwrap();
    p.endpoint = ep2;
    drain(&p, None).await.unwrap();
    let u = usage.lock().unwrap();
    // only sonnet has an entry
    let one = u.snapshot_priced(&books(
        json!({"prices": {"claude-sonnet-5-5": {"input": 3.0, "output": 15.0}}}),
    ));
    let sonnet = (100.0 * 3.0 + 10.0 * 15.0) / 1e6;
    assert!(
        (one["by_model"]["claude-sonnet-5-5"]["cost_usd"]
            .as_f64()
            .unwrap()
            - sonnet)
            .abs()
            < 1e-12,
        "{one}"
    );
    assert!(
        one["by_model"]["claude-haiku-5-5"]
            .get("cost_usd")
            .is_none(),
        "{one}"
    );
    assert_eq!(
        one["by_model"]["claude-haiku-5-5"]["unpriced"],
        json!(true),
        "{one}"
    );
    assert!(
        (one["cost_usd"].as_f64().unwrap() - sonnet).abs() < 1e-12,
        "{one}"
    );
    assert_eq!(one["unpriced_models"], json!(["claude-haiku-5-5"]), "{one}");
    // both priced: the total is the sum, nothing unpriced
    let both = u.snapshot_priced(&books(json!({"prices": {
        "claude-sonnet-5-5": {"input": 3.0, "output": 15.0},
        "claude-haiku-5-5": {"input": 1.0, "output": 5.0, "cache_read": 0.5}}})));
    let haiku = (1000.0 * 1.0 + 20.0 * 5.0) / 1e6;
    assert!(
        (both["by_model"]["claude-haiku-5-5"]["cost_usd"]
            .as_f64()
            .unwrap()
            - haiku)
            .abs()
            < 1e-12,
        "{both}"
    );
    assert!(
        (both["cost_usd"].as_f64().unwrap() - (sonnet + haiku)).abs() < 1e-12,
        "{both}"
    );
    assert!(both.get("unpriced_models").is_none(), "{both}");
    // no prices at all: no cost anywhere
    let none = u.snapshot_priced(&PriceBook::default());
    assert!(
        none.get("cost_usd").is_none()
            && none["by_model"]["claude-haiku-5-5"]
                .get("unpriced")
                .is_none(),
        "{none}"
    );
    // every model that spent is unpriced: no total, not $0
    let other = u.snapshot_priced(&books(
        json!({"prices": {"claude-opus-5-5": {"input": 5.0, "output": 25.0}}}),
    ));
    assert!(other.get("cost_usd").is_none(), "{other}");
    // a dated response id uses its base id's entry
    let dated = Usage::default();
    let mut d = dated;
    d.bump("claude-sonnet-5-5-20260101", None, |x| x.input = 1_000_000);
    let s = d.snapshot_priced(&books(
        json!({"prices": {"claude-sonnet-5-5": {"input": 3.0, "output": 15.0}}}),
    ));
    assert!((s["cost_usd"].as_f64().unwrap() - 3.0).abs() < 1e-12, "{s}");
}

#[tokio::test]
async fn two_calling_chats_count_apart_in_by_agent() {
    let mut first = vec![usage_start_as("claude-sonnet-5-5", 100, 400, 0), text("a")];
    first.extend(usage_stop(10));
    let mut second = vec![usage_start_as("claude-haiku-5-5", 50, 0, 900), text("b")];
    second.extend(usage_stop(20));
    let (_s1, ep1) = api(200, sse(&first)).await;
    let (_s2, ep2) = api(200, sse(&second)).await;
    let usage = fresh_usage();
    let mut p = provider(&ep1, Arc::new(NoKey));
    p.usage = Arc::clone(&usage);
    p.caller = Some("chat_a".into());
    drain(&p, None).await.unwrap();
    drain(&p, None).await.unwrap();
    p.endpoint = ep2;
    p.caller = Some("chat_b".into());
    drain(&p, None).await.unwrap();
    let book = books(json!({"prices": {
        "claude-sonnet-5-5": {"input": 3.0, "output": 15.0},
        "claude-haiku-5-5": {"input": 1.0, "output": 5.0}}}));
    {
        let u = usage.lock().unwrap();
        let s = u.snapshot_priced(&book);
        let (a, b) = (&s["by_agent"]["chat_a"], &s["by_agent"]["chat_b"]);
        assert_eq!(
            (
                &a["requests"],
                &a["input"],
                &a["cache_write"],
                &a["cache_read"],
                &a["output"]
            ),
            (&json!(2), &json!(200), &json!(800), &json!(0), &json!(20)),
            "{s}"
        );
        assert_eq!(
            (
                &b["requests"],
                &b["input"],
                &b["cache_write"],
                &b["cache_read"],
                &b["output"]
            ),
            (&json!(1), &json!(50), &json!(0), &json!(900), &json!(20)),
            "{s}"
        );
        let sonnet = (200.0 * 3.0 + 800.0 * 3.75 + 20.0 * 15.0) / 1e6;
        assert!(
            (a["cost_usd"].as_f64().unwrap() - sonnet).abs() < 1e-12,
            "{s}"
        );
        // the agents' counts and costs sum to the totals
        assert_eq!(s["requests"].as_i64().unwrap(), 3);
        let sum_cost = a["cost_usd"].as_f64().unwrap() + b["cost_usd"].as_f64().unwrap();
        assert!(
            (s["cost_usd"].as_f64().unwrap() - sum_cost).abs() < 1e-12,
            "{s}"
        );
        // an unpriced model leaves the agent's cost out: absent, not $0
        let bare = u.snapshot_priced(&books(
            json!({"prices": {"claude-sonnet-5-5": {"input": 3.0, "output": 15.0}}}),
        ));
        assert!(
            bare["by_agent"]["chat_b"].get("cost_usd").is_none(),
            "{bare}"
        );
        // a call with no caller counts in the totals alone
    }
    p.caller = None;
    let (_s3, ep3) = api(200, sse(&first)).await;
    p.endpoint = ep3;
    drain(&p, None).await.unwrap();
    let s = usage.lock().unwrap().snapshot_priced(&book);
    assert_eq!(s["requests"], json!(4), "{s}");
    assert_eq!(s["by_agent"].as_object().unwrap().len(), 2, "{s}");
}

async fn complete_as(kernel: &Arc<Kernel>, provider: &str, chat: &str) {
    let r = call(
        kernel,
        provider,
        json!({"type": "complete", "rid": format!("{chat}~1"), "model": MODEL,
               "messages": [{"role": "user", "content": "hi"}]}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn by_agent_keeps_a_deleted_agent_and_survives_a_restart() {
    let tmp = TempDir::new().unwrap();
    let (_srv, ep) = api(200, pass_events(35)).await;
    let kernel = boot_disk(&tmp).await;
    let extra = json!({"context_window": 200000, "max_tokens": 8000, "prices": {"claude-test-5": {"input": 3.0, "output": 15.0}}});
    create_disk_agent(&kernel, "g_prov", &ep, extra).await;
    create_disk_agent(&kernel, "g_chat", &ep, json!({})).await;
    complete_as(&kernel, "g_prov", "g_chat").await;
    complete_as(&kernel, "g_prov", "g_other").await;
    complete_as(&kernel, "g_prov", "g_other").await;
    let got = call(&kernel, "g_prov", json!({"type": "usage"})).await;
    assert_eq!(got["by_agent"]["g_chat"]["requests"], json!(1), "{got}");
    assert_eq!(got["by_agent"]["g_chat"]["output"], json!(35), "{got}");
    assert_eq!(got["by_agent"]["g_other"]["requests"], json!(2), "{got}");
    assert!(
        (got["by_agent"]["g_chat"]["cost_usd"].as_f64().unwrap() - 0.002625).abs() < 1e-9,
        "{got}"
    );
    assert_eq!(
        got["usage_since_boot"]["by_agent"]["g_other"]["requests"],
        json!(2),
        "{got}"
    );
    // the caller is deleted: its spend stays
    let r = call(
        &kernel,
        "kernel_state",
        json!({"type": "delete_agent", "id": "g_chat"}),
    )
    .await;
    assert_eq!(r["deleted"], json!(true), "{r}");
    let after = call(&kernel, "g_prov", json!({"type": "usage"})).await;
    assert_eq!(after["by_agent"], got["by_agent"], "{after}");
    // a restart keeps it, from the usage file
    kernel.flush_records().await;
    usage_written(&kernel, "g_prov").await;
    let file = tmp.path().join(".fantastic/agents/g_prov/usage.json");
    let written: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(
        written["by_agent"]["g_chat"]["requests"],
        json!(1),
        "{written}"
    );
    let kernel = restart(&tmp).await;
    let back = call(&kernel, "g_prov", json!({"type": "usage"})).await;
    assert_eq!(back["by_agent"], got["by_agent"], "{back}");
    assert_eq!(back["usage_since_boot"]["by_agent"], json!({}), "{back}");
    // an old sidecar without by_agent still loads
    let mut old = written.clone();
    old.as_object_mut().unwrap().remove("by_agent");
    std::fs::write(&file, old.to_string()).unwrap();
    let kernel = restart(&tmp).await;
    let old_got = call(&kernel, "g_prov", json!({"type": "usage"})).await;
    assert_eq!(old_got["by_agent"], json!({}), "{old_got}");
    assert_eq!(old_got["requests"], json!(3), "{old_got}");
}

// ─── the imageless golden (#622) ────────────────────────────────────────────

/// A fixed imageless conversation, marks and merged messages included.
fn golden_messages() -> Vec<Value> {
    let mut m = flagged_sys(&[
        ("user", "p1", None),
        ("assistant", "p2", Some("cache_mark")),
        ("user", "f1", None),
        ("user", "f2", Some("cache_mark")),
        ("user", "t1 \u{e9}\u{4e2d}", None),
        ("assistant", "t2", None),
        ("user", "live", None),
    ]);
    m.push(json!({"role": "system", "content": "extra system"}));
    m
}

/// The bytes the request body of [`golden_messages`] had on main before images (#622).
const GOLDEN_BODY: &str = r#"{"model":"claude-test-5","max_tokens":8000,"messages":[{"role":"user","content":"p1"},{"role":"assistant","content":[{"type":"text","text":"p2","cache_control":{"type":"ephemeral"}}]},{"role":"user","content":[{"type":"text","text":"f1\n\nf2","cache_control":{"type":"ephemeral"}},{"type":"text","text":"\n\nt1 é中"}]},{"role":"assistant","content":"t2"},{"role":"user","content":"live"}],"stream":true,"system":[{"type":"text","text":"S\n\nextra system","cache_control":{"type":"ephemeral"}}]}"#;

#[test]
fn an_imageless_request_body_is_byte_identical_to_before_images() {
    let p = provider("http://x/v1/messages", Arc::new(NoKey));
    let body = p.body(&golden_messages(), None).to_string();
    assert_eq!(body, GOLDEN_BODY);
}

#[test]
fn an_image_part_becomes_a_base64_block_before_the_text_of_its_message() {
    let messages = [
        json!({"role": "system", "content": "s"}),
        json!({"role": "user", "content": "before"}),
        json!({"role": "user", "content": "look", "images": [
            {"type": "image", "ref": 7, "media_type": "image/png", "width": 2, "height": 1, "data": "iVBORw=="}]}),
        json!({"role": "assistant", "content": "ok"}),
    ];
    let (system, _, messages) = to_wire(&messages, true);
    assert_eq!(system, "s");
    assert_eq!(
        messages,
        vec![
            json!({"role": "user", "content": [
                {"type": "text", "text": "before"},
                {"type": "image", "source": {"type": "base64", "media_type": "image/png",
                    "data": "iVBORw=="}},
                {"type": "text", "text": "look"},
            ]}),
            json!({"role": "assistant", "content": "ok"}),
        ]
    );
}

#[test]
fn an_image_row_with_no_text_sends_no_blank_text_block_and_keeps_its_mark() {
    let messages = [
        json!({"role": "user", "content": "", "images": [{"ref": "a", "media_type": "image/jpeg", "data": "AQID"}]}),
        json!({"role": "user", "content": "x", "cache_mark": true}),
    ];
    let (_, _, messages) = to_wire(&messages, true);
    let blocks = messages[0]["content"].as_array().expect("blocks");
    assert_eq!(blocks[0]["type"], json!("image"));
    assert_eq!(blocks[1]["text"], json!("\n\nx"));
    assert_eq!(blocks[1]["cache_control"], json!({"type": "ephemeral"}));
    assert_eq!(blocks.len(), 2, "{blocks:?}");
}

#[test]
fn a_message_without_images_renders_as_before() {
    let messages = [
        json!({"role": "user", "content": "u1"}),
        json!({"role": "user", "content": "u2", "cache_mark": true}),
        json!({"role": "assistant", "content": "x", "images": []}),
    ];
    let plain = to_wire(&messages, true);
    assert_eq!(plain.2[0]["content"][0]["text"], json!("u1\n\nu2"));
    assert_eq!(plain.2[1]["content"], json!("x"));
}

#[test]
fn reflect_names_the_capabilities_of_its_models_and_an_unknown_model_sees_no_images() {
    let sees = static_capability("claude-sonnet-4-5");
    assert_eq!(sees["images"], json!(true));
    for k in ["max_images", "max_bytes", "max_pixels"] {
        assert!(sees[k].as_i64().is_some_and(|n| n > 0), "{k}: {sees}");
    }
    // a listed model's dated snapshot is that model
    assert_eq!(static_capability("claude-haiku-4-5-20251001"), sees);
    for m in [
        "gpt-x",
        "claude-2.1",
        "claude-instant-1.2",
        "claude-unknown-9",
        "",
    ] {
        assert_eq!(static_capability(m), json!({"images": false}), "{m}");
    }
}

/// #622, the key cross-check: every name the chat reads from a model's capability entry
/// (its declared entry, `images` and the limits) is a key this provider writes for a model
/// that sees images.
#[test]
fn the_capability_names_the_chat_reads_are_keys_this_provider_writes() {
    let chat = fantastic_ai::record::image_caps::RECORD.schema()["properties"]
        .as_object()
        .cloned()
        .expect("the chat's entry declares its fields");
    assert!(chat.contains_key("images"), "{chat:?}");
    for model in IMAGE_MODELS {
        let ours = static_capability(model);
        for k in chat.keys() {
            assert!(
                ours.get(k).is_some(),
                "{model}: the chat reads `{k}`, the provider writes {ours}"
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reflect_carries_capabilities_per_model() {
    let tmp = TempDir::new().unwrap();
    let kernel = mk_with(
        &tmp,
        "http://unused.test/v1/messages",
        json!({"models": ["claude-opus-4-1", "mystery-1"]}),
    )
    .await;
    let r = call(&kernel, "a1", json!({"type": "reflect"})).await;
    let caps = &r["capabilities"];
    assert_eq!(caps["claude-opus-4-1"]["images"], json!(true), "{r}");
    assert_eq!(caps["mystery-1"], json!({"images": false}), "{r}");
    assert_eq!(
        caps[MODEL]["images"],
        static_capability(MODEL)["images"],
        "{r}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_capabilities_verb_answers_reflects_map_and_the_records_model() {
    let tmp = TempDir::new().unwrap();
    let kernel = mk_with(
        &tmp,
        "http://unused.test/v1/messages",
        json!({"models": ["claude-opus-4-1", "mystery-1"]}),
    )
    .await;
    let r = call(&kernel, "a1", json!({"type": "reflect"})).await;
    let c = call(&kernel, "a1", json!({"type": "capabilities"})).await;
    assert_eq!(c["capabilities"], r["capabilities"], "{c}");
    assert_eq!(c["model"], r["model"], "{c}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_capabilities_setting_in_the_params_store_overrides_the_static_entry() {
    let tmp = TempDir::new().unwrap();
    let id = "capset1";
    let kernel = mk_unbounded_store(&tmp, "http://unused.test/v1/messages", id, json!({})).await;
    let store = helpers::agent_meta(&AgentId::from(id), &kernel)["memory_store_id"]
        .as_str()
        .expect("store")
        .to_string();
    let kept =
        json!({"claude-opus-4-1": {"images": false}, "tiny": {"images": true, "max_images": 1}});
    let r = fantastic_kernel::test_support::as_agent(AgentId::from(id).clone(), async {
        fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(
                AgentId::from(store.as_str()),
                json!({"type": "append", "rows": [{"kind": "setting", "name": "capabilities", "value": kept}]}),
            )])
            .await
            .remove(0)
            .result
    })
    .await;
    assert!(r.get("error").is_none(), "{r}");
    let r = call(&kernel, id, json!({"type": "reflect"})).await;
    assert_eq!(r["capabilities"]["tiny"]["max_images"], json!(1), "{r}");
    assert!(r["capabilities"]["tiny"].get("max_bytes").is_none(), "{r}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn image_bytes_on_the_binary_path_reach_the_wire_as_base64() {
    let tmp = TempDir::new().unwrap();
    let srv = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("/v1/models/{MODEL}")))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            json!({"id": MODEL, "max_input_tokens": 200_000, "max_tokens": 1000}).to_string(),
        ))
        .mount(&srv)
        .await;
    let mut events = vec![start(), text("seen")];
    events.extend(stop("end_turn"));
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_string(sse(&events)))
        .mount(&srv)
        .await;
    let kernel = mk_with_id(
        &tmp,
        &format!("{}/v1/messages", srv.uri()),
        json!({}),
        "img1",
    )
    .await;
    let rid = "chat~1";
    let item = Item::new(
        AgentId::from("img1"),
        json!({"type": "complete", "rid": rid, "image": {"ref": "5", "media_type": "image/png"}}),
    )
    .with_binary_key("data", vec![0xff, 0x00, 0x10]);
    let r = fantastic_kernel::test_support::send_settled(&kernel, vec![item])
        .await
        .remove(0)
        .result;
    assert_eq!(r["bytes"], json!(3), "{r}");
    assert!(srv.received_requests().await.unwrap_or_default().is_empty());
    let r = call(
        &kernel,
        "img1",
        json!({"type": "complete", "rid": rid, "model": MODEL, "messages": [
            {"role": "user", "content": "what", "images": [{"type": "image", "ref": 5}]}]}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
    let reqs = srv.received_requests().await.unwrap_or_default();
    let post = reqs
        .iter()
        .find(|r| r.method.as_str() == "POST")
        .expect("a POST");
    let body: Value = serde_json::from_slice(&post.body).unwrap();
    assert_eq!(
        body["messages"][0]["content"],
        json!([
            {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "/wAQ"}},
            {"type": "text", "text": "what"},
        ])
    );
    // the bytes were taken: a second complete naming the ref has none
    let r = call(
        &kernel,
        "img1",
        json!({"type": "complete", "rid": rid, "model": MODEL, "messages": [
            {"role": "user", "content": "again", "images": [{"ref": 5}]}]}),
    )
    .await;
    assert!(
        r["error"]
            .as_str()
            .is_some_and(|e| e.contains("image ref 5")),
        "{r}"
    );
}

/// Whether the bytes of the request `rid` are still kept (taken out by this look).
fn stashed(kernel: &Kernel, agent: &str, rid: &str) -> bool {
    !fantastic_ai::image_bytes::take(kernel, agent, rid).is_empty()
}

async fn send_image(kernel: &Arc<Kernel>, agent: &str, rid: &str) {
    let item = Item::new(
        AgentId::from(agent),
        json!({"type": "complete", "rid": rid, "image": {"ref": "5", "media_type": "image/png"}}),
    )
    .with_binary_key("data", vec![1, 2, 3]);
    let r = fantastic_kernel::test_support::send_settled(kernel, vec![item])
        .await
        .remove(0)
        .result;
    assert_eq!(r["bytes"], json!(3), "{r}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_complete_refused_before_the_build_releases_its_images() {
    let tmp = TempDir::new().unwrap();
    // the model entry cannot be read: the pass is refused before any provider is built
    let kernel = mk_with_id(&tmp, "http://unused.test/v1/messages", json!({}), "img3").await;
    send_image(&kernel, "img3", "c~3").await;
    let r = call(
        &kernel,
        "img3",
        json!({"type": "complete", "rid": "c~3", "model": MODEL, "messages": [
            {"role": "user", "content": "x", "images": [{"ref": 5}]}]}),
    )
    .await;
    assert!(r.get("error").is_some(), "{r}");
    assert!(!stashed(&kernel, "img3", "c~3"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_complete_that_errors_releases_its_images() {
    let tmp = TempDir::new().unwrap();
    let srv = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("/v1/models/{MODEL}")))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            json!({"id": MODEL, "max_input_tokens": 200_000, "max_tokens": 1000}).to_string(),
        ))
        .mount(&srv)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(ResponseTemplate::new(500).set_body_string("{}"))
        .mount(&srv)
        .await;
    let kernel = mk_with_id(
        &tmp,
        &format!("{}/v1/messages", srv.uri()),
        json!({}),
        "img4",
    )
    .await;
    send_image(&kernel, "img4", "c~4").await;
    let r = call(
        &kernel,
        "img4",
        json!({"type": "complete", "rid": "c~4", "model": MODEL, "messages": [
            {"role": "user", "content": "x", "images": [{"ref": 5}]}]}),
    )
    .await;
    assert!(r.get("error").is_some(), "{r}");
    assert!(!stashed(&kernel, "img4", "c~4"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_image_item_without_bytes_or_media_type_is_refused() {
    let tmp = TempDir::new().unwrap();
    let kernel = mk_with_id(&tmp, "http://unused.test/v1/messages", json!({}), "img2").await;
    let r = fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(
            AgentId::from("img2"),
            json!({"type": "complete", "rid": "c~1", "image": {"ref": "1", "media_type": "image/png"}}),
        )
        .with_binary_key("other", vec![1])])
        .await
        .remove(0)
        .result;
    assert_eq!(r["reason"], json!("missing_arg"), "{r}");
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("img2"),
            json!({"type": "complete", "rid": "c~1", "image": {"ref": "1"}}),
        )
        .with_binary_key("data", vec![1])],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["reason"], json!("missing_arg"), "{r}");
    assert_eq!(r["arg"], json!("image.media_type"), "{r}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_paired_chat_may_ask_its_providers_capabilities() {
    let tmp = TempDir::new().unwrap();
    let kernel = mk_with_id(&tmp, "http://unused.test/v1/messages", json!({}), "pair1").await;
    let chat = pair_chat(&kernel, &AgentId::from("pair1")).await;
    let line = helpers::agent_meta(&chat, &kernel)["can"]["pair1"].clone();
    assert_eq!(line, json!({"call": ["complete", "watch", "capabilities"]}));
    assert!(
        helpers::agent_meta(&AgentId::from("pair1"), &kernel)
            .get("can")
            .is_none(),
        "the provider keeps no list of callers"
    );
}

/// AN HTTP ERROR IS CLASSED BY THE SHARED CLASSIFIER: a refused key or an unknown
/// model no retry mends, a 5xx (529 included) is the link, a 400 is this request's own.
#[tokio::test]
async fn http_errors_are_classed_by_the_shared_classifier() {
    use fantastic_ai::provider::ErrorClass;
    use fantastic_kernel::refusal::{NOT_FOUND, UNAUTHORIZED};
    for (code, want) in [
        (401, ErrorClass::Permanent(UNAUTHORIZED)),
        (403, ErrorClass::Permanent(UNAUTHORIZED)),
        (404, ErrorClass::Permanent(NOT_FOUND)),
        (429, ErrorClass::Transient),
        (529, ErrorClass::Transient),
        (400, ErrorClass::Pass),
    ] {
        let (_srv, ep) = api(code, "no".into()).await;
        let p = provider(&ep, Arc::new(Key));
        assert_eq!(pass_error(&p).await.class, want, "HTTP {code}");
    }
}

/// A key the API refuses (401/403) on the pre-pass read is PERMANENT through the shared
/// classifier (`provider::read_reason`): the verb's refusal is `unauthorized`, so the chain
/// gives up at once instead of retrying the read every pass.
#[tokio::test]
async fn a_refused_key_on_the_read_is_permanent() {
    for code in [401u16, 403] {
        let (_srv, ep) = models(code, json!({})).await;
        let e = server::read(&rec(json!({"endpoint": ep})), &NoKey)
            .await
            .unwrap_err();
        assert_eq!(e.reason, fantastic_kernel::refusal::UNAUTHORIZED);
    }
    let (_srv, ep) = models(503, json!({})).await;
    let e = server::read(&rec(json!({"endpoint": ep})), &NoKey)
        .await
        .unwrap_err();
    assert_eq!(e.reason, fantastic_kernel::refusal::TRANSPORT_ERROR);
}

// ─── the chat's max_tokens and the model entry (#940) ────────────────────────

/// `n` passes of a chat that names `chat_max`, the models GET answering `get_status` with
/// `entry`: the POST bodies sent, and the number of GETs the models endpoint saw.
async fn chat_max_passes(
    get_status: u16,
    entry: Value,
    extra: Value,
    chat_max: i64,
    n: usize,
) -> (Vec<Value>, usize) {
    let tmp = TempDir::new().unwrap();
    let srv = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("/v1/models/{MODEL}")))
        .respond_with(ResponseTemplate::new(get_status).set_body_string(entry.to_string()))
        .mount(&srv)
        .await;
    let mut events = vec![start(), text("finished")];
    events.extend(stop("end_turn"));
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(sse(&events), "text/event-stream"))
        .mount(&srv)
        .await;
    let ep = format!("{}/v1/messages", srv.uri());
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let id = format!(
        "capmax{}",
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    );
    let kernel = mk_unbounded_store(&tmp, &ep, &id, extra).await;
    // the requests are counted: one message is one request
    let chat = pair_chat(&kernel, &AgentId::from(id.as_str())).await;
    fantastic_ai_core::never_ask_again(&kernel, &chat).await;
    let r = call(
        &kernel,
        "kernel_state",
        json!({"type": "update_agent", "id": id, "max_tokens": chat_max}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
    for _ in 0..n {
        call(
            &kernel,
            &id,
            json!({"type": "send", "text": "hi", "client_id": "t"}),
        )
        .await;
        assert!(
            fantastic_ai::state::settle(&kernel, Duration::from_secs(20)).await,
            "the agents never went quiet"
        );
    }
    let reqs = srv.received_requests().await.unwrap_or_default();
    let gets = reqs.iter().filter(|r| r.method.as_str() == "GET").count();
    let posts = reqs
        .iter()
        .filter(|r| r.method.as_str() == "POST")
        .map(|r| serde_json::from_slice(&r.body).expect("json body"))
        .collect();
    (posts, gets)
}

/// #940: a chat that names `max_tokens` and a record with no `context_window`: the entry is
/// read for the window; an entry with no `max_tokens` of its own does not refuse the pass,
/// the chat's max is sent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_max_needs_no_max_tokens_on_the_entry() {
    let entry = json!({"id": MODEL, "max_input_tokens": 200_000});
    let (posts, gets) = chat_max_passes(200, entry, json!({}), 1000, 1).await;
    assert_eq!(posts.len(), 1, "the pass did not run: {posts:?}");
    assert_eq!(posts[0]["max_tokens"], json!(1000), "{:?}", posts[0]);
    assert_eq!(gets, 1);
}

/// #940, the failure path: the models GET answers 500 and nothing else is left to read
/// (the record names its window): the chat's own max stands.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_models_read_that_fails_leaves_the_chats_max_standing() {
    let (posts, gets) =
        chat_max_passes(500, json!({}), json!({"context_window": 200_000}), 1000, 1).await;
    assert_eq!(posts.len(), 1, "the pass did not run: {posts:?}");
    assert_eq!(posts[0]["max_tokens"], json!(1000), "{:?}", posts[0]);
    assert_eq!(gets, 1);
}

/// #940, the kept path: the model's maximum read by the first pass is kept; the second pass
/// of the same provider, endpoint and model caps by it without a GET.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_kept_maximum_spares_the_second_pass_its_read() {
    let (posts, gets) = chat_max_passes(200, entry_max(64000), json!({}), 200_000, 2).await;
    assert_eq!(posts.len(), 2, "{posts:?}");
    assert_eq!(posts[0]["max_tokens"], json!(64000), "{:?}", posts[0]);
    assert_eq!(posts[1]["max_tokens"], json!(64000), "{:?}", posts[1]);
    assert_eq!(gets, 1, "the second pass read the entry again");
}

/// #940: the provider's `max_tokens` knob (#632) is a positive int at its write.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_non_positive_chat_max_is_refused_at_the_write() {
    let tmp = TempDir::new().unwrap();
    let kernel = mk_unbounded_store(
        &tmp,
        "http://unused.test/v1/messages",
        "capmax_zero",
        json!({}),
    )
    .await;
    for bad in [0, -5] {
        let r = call(
            &kernel,
            "kernel_state",
            json!({"type": "update_agent", "id": "capmax_zero", "max_tokens": bad}),
        )
        .await;
        assert!(
            r.get("error").is_some(),
            "max_tokens={bad} was accepted: {r}"
        );
    }
}

// ─── thinking the model starts by itself (#973) ─────────────────────────────

/// THE WHOLE PATH (#973): the API answers with an empty thinking block (display off) and
/// then a text with a call. The chat's stream shows a thinking part that opens and ends
/// before the text, the call runs (the pass ends on it), and the stored row is the answer
/// with no thinking text.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_empty_thinking_block_shows_thinking_and_the_call_runs() {
    let think_open = fantastic_ai::grammar::Grammar::shipped().think_open();
    let think_close = fantastic_ai::grammar::Grammar::shipped().think_close();
    const ID: &str = "hidden_think";
    const ANSWER: &str = "ok";
    let mut events = vec![start()];
    events.extend(thought_block(0, &[""]));
    events.extend(text_block(1, ANSWER));
    events.extend(stop("end_turn"));
    let (_srv, ep) = api(200, sse(&events)).await;
    let tmp = TempDir::new().unwrap();
    let kernel = mk_with_store_id(&tmp, &ep, json!({}), json!({}), ID).await;
    let kept = server::kept_key(&AgentId::from(ID), &rec(json!({"endpoint": ep})));
    crate::shared(&kernel)
        .budgets
        .lock()
        .expect("budgets poisoned")
        .insert(kept, 64000);
    let chat = pair_chat(&kernel, &AgentId::from(ID)).await;
    let mut rx = kernel.ensure_inbox(&chat);
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            chat.clone(),
            json!({"type": "send", "text": "hi", "client_id": "c"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["accepted"], json!(true), "{r}");
    assert!(fantastic_ai::state::settle(&kernel, Duration::from_secs(20)).await);
    let (mut parts, mut tokens, mut done) = (Vec::new(), String::new(), false);
    while let Some(ev) = rx.try_recv() {
        let ev = ev.payload;
        match ev["type"].as_str().unwrap_or("") {
            "part_start" => parts.push(format!("start {}", ev["kind"].as_str().unwrap_or(""))),
            "part_end" => parts.push("end".to_string()),
            "token" => tokens.push_str(ev["text"].as_str().unwrap_or("")),
            "status" if ev["phase"] == json!("done") => done = true,
            _ => {}
        }
    }
    assert!(done, "the pass ended on its call");
    assert_eq!(tokens, format!("{think_open}{think_close}{ANSWER}"));
    assert_eq!(
        parts,
        ["start thinking", "end", "start text", "end"],
        "the thought is seen, then the answer"
    );
    let rows = call(&kernel, ID, json!({"type": "rows"})).await;
    let answer = rows["rows"]
        .as_array()
        .and_then(|rs| rs.iter().rev().find(|r| r["role"] == json!("assistant")))
        .cloned()
        .unwrap_or_default();
    assert_eq!(answer["content"], json!(ANSWER), "{rows}");
    // the row says the pass thought: `thinking` present and EMPTY, no text (#973, option C)
    assert_eq!(
        answer.get("thinking"),
        Some(&json!("")),
        "no thinking text is stored, the key says it thought: {answer}"
    );
    assert!(!answer.to_string().contains(think_open), "{answer}");
}

/// The provider's ratatui view draws its default model and the models it lists, one read each.
#[test]
fn provider_ratatui_view_draws_default_and_models() {
    let source = fantastic_kernel::bundle::Handler::ratatui(
        &crate::AnthropicBundle,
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

// ─── images in a chat over this provider (#622) ─────────────────────────────

/// A 1×1 png, opaque red.
const RED_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg==";

/// A 1×1 png, grey with alpha.
const GREY_PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";

/// The model that cannot see images in [`image_chat`].
const TEXT_MODEL: &str = "claude-text-1";

/// The scripted model of [`image_chat`]: a summary or fold task is answered with a summary,
/// a context rebuild with an empty choice, every chat pass with plain words.
struct ScriptedModel;
impl wiremock::Respond for ScriptedModel {
    fn respond(&self, req: &wiremock::Request) -> ResponseTemplate {
        let body = String::from_utf8_lossy(&req.body);
        let answer = if body.contains("You are rebuilding your own working context") {
            r#"{"expand": [], "why": "fine"}"#.to_string()
        } else if is_task_body(&body) {
            "SUMMARY".to_string()
        } else {
            "finished".to_string()
        };
        let mut events = vec![start(), text(&answer)];
        events.extend(stop("end_turn"));
        ResponseTemplate::new(200).set_body_raw(sse(&events), "text/event-stream")
    }
}

/// Whether a POST body is a task the chat runs for itself (a summary, a fold, a context
/// rebuild), not one of its passes.
fn is_task_body(body: &str) -> bool {
    body.contains("Summarize the conversation excerpt")
        || body.contains("Write a summary of a part of our conversation")
        || body.contains("You are rebuilding your own working context")
}

/// A chat over this provider whose API is [`ScriptedModel`]: the provider's `capabilities`
/// setting gives [`MODEL`] one image per request and [`TEXT_MODEL`] none, and the chat's store
/// holds the bytes of [`RED_PNG`] as `pic-a` and of [`GREY_PNG`] as `pic-b`, put there by the
/// chat. The kernel, the chat and the server.
async fn image_chat(tmp: &TempDir, id: &str) -> (Arc<Kernel>, AgentId, MockServer) {
    let srv = MockServer::start().await;
    for model in [MODEL, TEXT_MODEL] {
        Mock::given(method("GET"))
            .and(path(format!("/v1/models/{model}")))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                json!({"id": model, "max_input_tokens": 200_000, "max_tokens": 1000}).to_string(),
            ))
            .mount(&srv)
            .await;
    }
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(ScriptedModel)
        .mount(&srv)
        .await;
    let ep = format!("{}/v1/messages", srv.uri());
    let kernel = mk_unbounded_store(tmp, &ep, id, json!({"model": MODEL})).await;
    let store = helpers::agent_meta(&AgentId::from(id), &kernel)["memory_store_id"]
        .as_str()
        .expect("store")
        .to_string();
    let setting = json!({
        MODEL: {"images": true, "max_images": 1, "max_bytes": 5_000_000, "max_pixels": 1_150_000},
        TEXT_MODEL: {"images": false},
    });
    let r = fantastic_kernel::test_support::as_agent(AgentId::from(id), async {
        fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(
            AgentId::from(store.as_str()),
            json!({"type": "append", "rows": [{"kind": "setting", "name": "capabilities", "value": setting}]}),
        )])
        .await
        .remove(0)
        .result
    })
    .await;
    assert!(r.get("error").is_none(), "{r}");
    let chat = pair_chat(&kernel, &AgentId::from(id)).await;
    for (r, png) in [("pic-a", RED_PNG), ("pic-b", GREY_PNG)] {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(png)
            .unwrap();
        let item = Item::new(
            AgentId::from(store.as_str()),
            json!({"type": "put_bytes", "ref": r, "media_type": "image/png"}),
        )
        .with_binary_key("data", bytes);
        let put = fantastic_kernel::test_support::as_agent(chat.clone(), async {
            fantastic_kernel::test_support::send_settled(&kernel, vec![item])
                .await
                .remove(0)
                .result
        })
        .await;
        assert!(put.get("error").is_none(), "{put}");
    }
    (kernel, chat, srv)
}

/// One message to the chat (with the images of `images`), then wait until the agents are quiet.
async fn say_to(kernel: &Arc<Kernel>, chat: &AgentId, text: &str, images: Value) {
    let mut payload = json!({"type": "send", "text": text, "client_id": "t"});
    if !images.is_null() {
        payload["images"] = images;
    }
    let r = fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(chat.clone(), payload)],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["accepted"], json!(true), "{r}");
    assert!(
        fantastic_ai::state::settle(kernel, Duration::from_secs(20)).await,
        "the agents never went quiet"
    );
}

/// The text of a wire message: its `content` string, or its text blocks joined.
fn wire_text(m: &Value) -> String {
    match &m["content"] {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    }
}

/// The chat's own passes as the API received them (the tasks it ran for itself left out),
/// each found by the text its last message carries: `label` → the request's `messages`.
async fn passes(srv: &MockServer, labels: &[&str]) -> Vec<Vec<Value>> {
    let bodies: Vec<Value> = srv
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|r| r.method.as_str() == "POST" && !is_task_body(&String::from_utf8_lossy(&r.body)))
        .map(|r| serde_json::from_slice(&r.body).expect("json body"))
        .collect();
    labels
        .iter()
        .map(|label| {
            let found = bodies
                .iter()
                .find(|b| {
                    b["messages"]
                        .as_array()
                        .and_then(|ms| ms.last())
                        .is_some_and(|m| wire_text(m).contains(label))
                })
                .unwrap_or_else(|| panic!("no pass ends with {label:?}: {bodies:#?}"));
            found["messages"].as_array().cloned().unwrap_or_default()
        })
        .collect()
}

/// Every image block of a request's messages.
fn image_blocks(messages: &[Value]) -> Vec<Value> {
    messages
        .iter()
        .filter_map(|m| m["content"].as_array())
        .flatten()
        .filter(|b| b["type"] == json!("image"))
        .cloned()
        .collect()
}

/// `messages` as the model reads them, without the cache markers, which move by design: a
/// marker splits a message's text into blocks whose texts joined are its plain `content`, so
/// the texts next to each other are joined, and a message of text alone is that text.
fn unmarked(messages: &[Value]) -> Vec<Value> {
    messages
        .iter()
        .map(|m| {
            let Some(blocks) = m["content"].as_array() else {
                return m.clone();
            };
            let mut out: Vec<Value> = Vec::new();
            for b in blocks {
                match (b["text"].as_str(), out.last_mut()) {
                    (Some(t), Some(prev)) if prev["type"] == json!("text") => {
                        let joined = format!("{}{t}", prev["text"].as_str().unwrap_or(""));
                        prev["text"] = json!(joined);
                    }
                    (Some(t), _) => out.push(json!({"type": "text", "text": t})),
                    (None, _) => out.push(b.clone()),
                }
            }
            let content = match out.as_slice() {
                [only] if only["type"] == json!("text") => only["text"].clone(),
                _ => Value::Array(out),
            };
            json!({"role": m["role"], "content": content})
        })
        .collect()
}

/// Whether request `next` extends request `prev` on the wire: every message of `prev` but
/// its last is the same message of `next`, and its last opens the same message of `next`
/// (the next rows of that role merge into it), the cache markers aside.
fn extends(prev: &[Value], next: &[Value]) -> bool {
    let (p, n) = (unmarked(prev), unmarked(next));
    let Some((last, head)) = p.split_last() else {
        return true;
    };
    if n.len() < p.len() || head.iter().zip(&n).any(|(a, b)| a != b) {
        return false;
    }
    let other = &n[p.len() - 1];
    let opens = |a: &Value, b: &Value| match (a.as_str(), b.as_str()) {
        (Some(a), Some(b)) => b.starts_with(a),
        _ => a == b,
    };
    match (&last["content"], &other["content"]) {
        (Value::Array(a), Value::Array(b)) => {
            let Some((tail, lead)) = a.split_last() else {
                return true;
            };
            b.len() >= a.len()
                && b.starts_with(lead)
                && opens(&tail["text"], &b[a.len() - 1]["text"])
                && tail["type"] == b[a.len() - 1]["type"]
        }
        (a, b) => opens(a, b),
    }
}

/// The bytes the chat's store holds under `image_ref`, read as the chat.
async fn bytes_in_store(kernel: &Arc<Kernel>, chat: &AgentId, image_ref: &str) -> Vec<u8> {
    let store = helpers::agent_meta(chat, kernel)["memory_store_id"]
        .as_str()
        .expect("store")
        .to_string();
    let out = fantastic_kernel::test_support::as_agent(chat.clone(), async {
        fantastic_kernel::test_support::send_settled(
            kernel,
            vec![Item::new(
                AgentId::from(store.as_str()),
                json!({"type": "get_bytes", "ref": image_ref}),
            )],
        )
        .await
        .remove(0)
    })
    .await;
    out.body
        .and_then(|b| b.into_at("data"))
        .expect("the bytes are in the store")
        .to_vec()
}

/// #622 over the Anthropic wire, with a scripted API: an image a chat attaches reaches the
/// API as a base64 block before its message's text, the same bytes again in the next request
/// (whole until a compaction), and a second image past the model's limit of one turns the
/// first into its anchor line. Switched to a model that cannot see images, no request carries
/// an image block and both rows stand in as alt text; switched back, the second image is a
/// block again and the first stays an anchor. Within each model's span every request extends
/// the one before; the chat's rows and its store never change.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chats_images_on_the_anthropic_wire_whole_then_anchor_then_alt_and_back() {
    let tmp = TempDir::new().unwrap();
    const PROVIDER: &str = "img_wire";
    let (kernel, chat, srv) = image_chat(&tmp, PROVIDER).await;
    let b64 = |png: &str| json!({"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": png}});
    say_to(&kernel, &chat, "L1 look", json!([{"ref": "pic-a"}])).await;
    say_to(&kernel, &chat, "L2 now", Value::Null).await;
    say_to(&kernel, &chat, "L3 second", json!([{"ref": "pic-b"}])).await;
    say_to(&kernel, &chat, "L4 after", Value::Null).await;
    let rows_before = call(&kernel, PROVIDER, json!({"type": "rows"})).await["rows"].clone();
    let r = call(
        &kernel,
        "kernel_state",
        json!({"type": "update_agent", "id": chat.as_str(), "model": TEXT_MODEL}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
    say_to(&kernel, &chat, "T1 plain", Value::Null).await;
    say_to(&kernel, &chat, "T2 plain", Value::Null).await;
    let r = call(
        &kernel,
        "kernel_state",
        json!({"type": "update_agent", "id": chat.as_str(), "model": MODEL}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
    say_to(&kernel, &chat, "I1 back", Value::Null).await;
    say_to(&kernel, &chat, "I2 back", Value::Null).await;
    let reqs = passes(
        &srv,
        &[
            "L1 look",
            "L2 now",
            "L3 second",
            "L4 after",
            "T1 plain",
            "T2 plain",
            "I1 back",
            "I2 back",
        ],
    )
    .await;
    // the image is a base64 block before its message's text, the same block while it is whole
    let first = &reqs[0];
    let opening: Vec<&Value> = first[0]["content"]
        .as_array()
        .expect("blocks")
        .iter()
        .collect();
    assert_eq!(opening[0], &b64(RED_PNG), "{first:#?}");
    assert!(
        opening[1]["text"]
            .as_str()
            .is_some_and(|t| t.starts_with("L1 look")),
        "{first:#?}"
    );
    assert_eq!(
        image_blocks(&reqs[1]),
        vec![b64(RED_PNG)],
        "an answered image row stays whole"
    );
    // the second image compacts the first into its anchor line
    for k in [2, 3] {
        assert_eq!(image_blocks(&reqs[k]), vec![b64(GREY_PNG)], "request {k}");
        let anchor = reqs[k]
            .iter()
            .map(wire_text)
            .find(|t| t.contains("L1 look"))
            .expect("the first row");
        assert!(anchor.contains("<image id="), "request {k}: {anchor}");
    }
    // a model that cannot see: alt text for both, no image block
    for k in [4, 5] {
        assert!(
            image_blocks(&reqs[k]).is_empty(),
            "request {k}: {:#?}",
            reqs[k]
        );
        let all: String = reqs[k].iter().map(wire_text).collect();
        assert_eq!(
            all.matches("not shown to this model").count(),
            2,
            "request {k}: {all}"
        );
        assert!(!all.contains("<image id="), "request {k}: {all}");
    }
    // back on the image model: the second image whole, the first still its anchor
    for k in [6, 7] {
        assert_eq!(image_blocks(&reqs[k]), vec![b64(GREY_PNG)], "request {k}");
        let all: String = reqs[k].iter().map(wire_text).collect();
        assert!(all.contains("<image id="), "request {k}: {all}");
        assert!(
            !all.contains("not shown to this model"),
            "request {k}: {all}"
        );
    }
    // the cached prefix holds within each model's span: the breaks are the compaction and the
    // two model changes
    let broken: Vec<usize> = (1..reqs.len())
        .filter(|&k| !extends(&reqs[k - 1], &reqs[k]))
        .collect();
    assert_eq!(broken, vec![2, 4, 6], "{reqs:#?}");
    // nothing of it changed the chat's rows or its store
    let rows_after = call(&kernel, PROVIDER, json!({"type": "rows"})).await["rows"].clone();
    let parts = |rows: &Value| -> Vec<Value> {
        rows.as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| r["images"].as_array().cloned())
            .flatten()
            .collect()
    };
    assert_eq!(parts(&rows_after).len(), 2, "{rows_after}");
    assert_eq!(parts(&rows_after), parts(&rows_before));
    assert_eq!(
        parts(&rows_after)
            .iter()
            .map(|p| p["ref"].clone())
            .collect::<Vec<_>>(),
        vec![json!("pic-a"), json!("pic-b")],
        "bytes already in the store keep their ref"
    );
    for (r, png) in [("pic-a", RED_PNG), ("pic-b", GREY_PNG)] {
        let want = base64::engine::general_purpose::STANDARD
            .decode(png)
            .unwrap();
        assert_eq!(bytes_in_store(&kernel, &chat, r).await, want, "{r}");
    }
}

/// A signed thought folds to its marker on the wire, and the cached prefix only grows (#532).
#[path = "tests_thought_fold.rs"]
mod thought_fold;

/// A provider whose record names no model answers `capabilities` with its
/// `default_model`, so a chat with no model of its own takes the provider's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_capabilities_verb_names_the_default_model_when_the_record_has_none() {
    let tmp = TempDir::new().unwrap();
    let kernel = mk_with_store(
        &tmp,
        "http://unused.test/v1/messages",
        json!({"model": ""}),
        json!({}),
    )
    .await;
    let c = call(&kernel, STALL_AGENT, json!({"type": "capabilities"})).await;
    assert_eq!(c["model"], Value::Null, "{c}");
    let set = call(
        &kernel,
        STALL_AGENT,
        json!({"type": "set_default_model", "model": "claude-opus-4-1"}),
    )
    .await;
    assert_eq!(set, json!({"default": "claude-opus-4-1"}));
    let c = call(&kernel, STALL_AGENT, json!({"type": "capabilities"})).await;
    assert_eq!(c["model"], json!("claude-opus-4-1"), "{c}");
    assert_eq!(
        c["capabilities"]["claude-opus-4-1"]["images"],
        json!(true),
        "{c}"
    );
}

/// One scripted pass: the counts the local server reports for a request.
struct Scripted {
    model: &'static str,
    input: i64,
    write: i64,
    read: i64,
    out: i64,
}

/// A local server that answers each request in turn with the next scripted usage.
async fn scripted_api(passes: &[Scripted]) -> (MockServer, String) {
    let srv = MockServer::start().await;
    for p in passes {
        // the answer is a `stop` call (a bare text answer would be retried as a no-call pass)
        let call = json!({"name": "stop", "arguments": {"reason": "done"}}).to_string();
        let mut ev = vec![
            usage_start_as(p.model, p.input, p.write, p.read),
            text(&call),
        ];
        ev.extend(usage_stop(p.out));
        Mock::given(method("POST"))
            .and(path("/v1/messages"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(sse(&ev), "text/event-stream"))
            .up_to_n_times(1)
            .mount(&srv)
            .await;
    }
    let ep = format!("{}/v1/messages", srv.uri());
    (srv, ep)
}

/// #618: the provider's own `usage` reply (`by_model`, and `by_agent` for the chat) equals
/// the totals of the chat's stored rows grouped the same way: tokens, requests and cost.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_providers_usage_equals_the_rows_group_totals() {
    let prices = json!({
        "claude-sonnet-5-5": {"input": 3.0, "output": 15.0, "cache_read": 0.3, "cache_write_5m": 3.75},
        "claude-haiku-5-5": {"input": 1.0, "output": 5.0, "cache_read": 0.1, "cache_write_5m": 1.25}});
    let run = [
        Scripted {
            model: "claude-sonnet-5-5",
            input: 1000,
            write: 200,
            read: 0,
            out: 50,
        },
        Scripted {
            model: "claude-sonnet-5-5",
            input: 300,
            write: 0,
            read: 1200,
            out: 80,
        },
        Scripted {
            model: "claude-haiku-5-5",
            input: 700,
            write: 100,
            read: 400,
            out: 20,
        },
        Scripted {
            model: "claude-sonnet-5-5",
            input: 250,
            write: 50,
            read: 1500,
            out: 60,
        },
        Scripted {
            model: "claude-haiku-5-5",
            input: 90,
            write: 0,
            read: 800,
            out: 30,
        },
    ];
    let (_srv, ep) = scripted_api(&run).await;
    let tmp = TempDir::new().unwrap();
    let id = "xc_usage";
    let kernel = mk_with_store_id(&tmp, &ep, json!({"prices": prices}), json!({}), id).await;
    let chat = pair_chat(&kernel, &AgentId::from(id)).await;
    for p in &run {
        let r = call(
            &kernel,
            "kernel_state",
            json!({"type": "update_agent", "id": chat.as_str(), "model": p.model}),
        )
        .await;
        assert!(r.get("error").is_none(), "{r}");
        let r = call(
            &kernel,
            id,
            json!({"type": "send", "text": "go", "client_id": "t"}),
        )
        .await;
        assert_eq!(r["accepted"], json!(true), "{r}");
        assert!(
            fantastic_ai::state::settle(&kernel, Duration::from_secs(20)).await,
            "the agents never went quiet"
        );
    }
    let all = call(&kernel, id, json!({"type": "rows"})).await;
    let answers: Vec<&Value> = all["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["role"] == "assistant")
        .collect();
    assert_eq!(answers.len(), run.len(), "{all}");
    let got = call(&kernel, id, json!({"type": "usage"})).await;

    // the rows' figures for a group: (requests, input, cache_write, cache_read, output, usd)
    let group = |model: Option<&str>| -> (usize, i64, i64, i64, i64, f64) {
        let rows: Vec<&&Value> = answers
            .iter()
            .filter(|r| model.is_none_or(|m| r["attributes"]["model"] == m))
            .collect();
        let n = |f: &str| -> i64 {
            rows.iter()
                .map(|r| {
                    r["attributes"]["used"]["pass"]["total"][f]
                        .as_i64()
                        .unwrap_or(0)
                })
                .sum()
        };
        let usd: f64 = rows
            .iter()
            .filter_map(|r| r["attributes"]["cost"]["usd"].as_f64())
            .sum();
        (
            rows.len(),
            n("prompt"),
            n("cache_write"),
            n("cache_read"),
            n("completion"),
            usd,
        )
    };
    let reported = |u: &Value| -> (usize, i64, i64, i64, i64, f64) {
        (
            u["requests"].as_u64().unwrap() as usize,
            u["input"].as_i64().unwrap(),
            u["cache_write"].as_i64().unwrap(),
            u["cache_read"].as_i64().unwrap(),
            u["output"].as_i64().unwrap(),
            u["cost_usd"].as_f64().unwrap(),
        )
    };
    let same =
        |a: (usize, i64, i64, i64, i64, f64), b: (usize, i64, i64, i64, i64, f64), what: &str| {
            assert_eq!(
                (a.0, a.1, a.2, a.3, a.4),
                (b.0, b.1, b.2, b.3, b.4),
                "{what}: {got}"
            );
            assert!(
                (a.5 - b.5).abs() < 1e-12,
                "{what}: {} vs {}: {got}",
                a.5,
                b.5
            );
        };
    for model in ["claude-sonnet-5-5", "claude-haiku-5-5"] {
        same(reported(&got["by_model"][model]), group(Some(model)), model);
    }
    assert_eq!(got["by_model"].as_object().unwrap().len(), 2, "{got}");
    same(
        reported(&got["by_agent"][chat.as_str()]),
        group(None),
        "the chat",
    );
    // the scripted figures themselves, so the two sides cannot agree on zeros
    let sonnet = reported(&got["by_model"]["claude-sonnet-5-5"]);
    assert_eq!(
        (sonnet.0, sonnet.1, sonnet.3, sonnet.4),
        (3, 1550, 2700, 190),
        "{got}"
    );
}

/// The sampling knobs the Messages API takes are sent, `stop` under its name (#1320).
#[tokio::test]
async fn the_records_sampling_knobs_are_sent() {
    let mut events = vec![start(), text("ok")];
    events.extend(stop("end_turn"));
    let (srv, ep) = api(200, sse(&events)).await;
    let meta = json!({"endpoint": ep, "model": MODEL, "max_tokens": 100, "temperature": 1.0,
        "top_p": 0.99, "top_k": 40, "stop": ["END"]});
    let p = build_provider_with(
        &AgentId::from("a_knobs"),
        &Arc::new(Kernel::new()),
        meta.as_object().cloned().unwrap(),
        Arc::new(NoKey),
        None,
    );
    let mut s = p
        .chat(&[json!({"role": "user", "content": "hi"})], None)
        .await
        .expect("pass");
    while s.next().await.is_some() {}
    let sent = srv.received_requests().await.unwrap();
    let b: Value = serde_json::from_slice(&sent[0].body).unwrap();
    assert_eq!(
        json!([
            b["temperature"],
            b["top_p"],
            b["top_k"],
            b["stop_sequences"]
        ]),
        json!([1.0, 0.99, 40, ["END"]]),
        "{b}"
    );
}

/// THE READ BEFORE A PASS FAILS LIKE THE PASS (#1320): an API that cannot be reached is the
/// link, so the chat's `transport_retries` ask again; a refused key is permanent, and the
/// chat gives up.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_read_of_the_limits_reaches_the_chat_with_its_class() {
    let (_refused, refused) = models(401, json!({})).await;
    let dead = "http://127.0.0.1:1/v1/messages".to_string();
    for (id, ep, want) in [
        ("rd_dead", dead, "[retry 1/1]"),
        ("rd_key", refused, "gave_up"),
    ] {
        let tmp = TempDir::new().unwrap();
        let kernel = mk_unbounded_store(&tmp, &ep, id, json!({})).await;
        let chat = pair_chat(&kernel, &AgentId::from(id)).await;
        let r = call(
            &kernel,
            "kernel_state",
            json!({"type": "update_agent", "id": chat.as_str(), "transport_retries": 1}),
        )
        .await;
        assert!(r.get("error").is_none(), "{r}");
        let mut rx = kernel.ensure_inbox(&chat);
        call(
            &kernel,
            id,
            json!({"type": "send", "text": "hi", "client_id": "t"}),
        )
        .await;
        assert!(
            fantastic_ai::state::settle(&kernel, Duration::from_secs(20)).await,
            "{id}: the agents never went quiet"
        );
        let rows = call(&kernel, id, json!({"type": "rows"})).await;
        let mut seen = rows.to_string();
        while let Some(v) = rx.try_recv() {
            seen.push_str(&v.payload.to_string());
        }
        assert!(seen.contains(want), "{id}: {seen}");
    }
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
        let ep = format!("{}/v1/messages", server.uri());
        let e = pass_error(&provider(&ep, Arc::new(NoKey))).await;
        assert_eq!(
            (e.is_transient(), e.retry_after),
            (true, want),
            "{header:?}: {e}"
        );
    }
}

/// The provider's view for the page: the one every backend ships, told what this one needs.
#[test]
fn renderer_is_declared() {
    let source = fantastic_kernel::bundle::Handler::renderer(
        &crate::AnthropicBundle,
        &serde_json::Map::new(),
    )
    .expect("a renderer");
    assert!(
        source.contains("export function providerShape("),
        "{source}"
    );
    assert!(source.ends_with("export const mount = mountWith([\"endpoint\",\"model\"]);\n"));
}
