//! Unit tests for `fantastic-responses-backend`.
//!
//! Wiremock serves the Responses event-typed SSE; the provider is driven
//! directly for the wire and the decoder, and through the kernel for reflect
//! and a full streamed `send`.

use super::*;
use fantastic_ai::credentials::{CredentialError, KeySource};
use fantastic_credential_store::test_support as creds;
use fantastic_kernel::Agent;
use fantastic_kernel::Item;
use std::time::Duration;
use wiremock::matchers::{header, method, path};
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

/// The key reader a provider awaits before each request (in the kernel, the
/// record's `credentials` read from a credential store).
struct FixedKey(&'static str);

#[async_trait]
impl KeySource for FixedKey {
    async fn key(&self, _endpoint: &str) -> Result<Option<String>, CredentialError> {
        Ok(Some(self.0.to_string()))
    }
}

/// A key reader that refuses.
struct Refused;

#[async_trait]
impl KeySource for Refused {
    async fn key(&self, _endpoint: &str) -> Result<Option<String>, CredentialError> {
        Err(CredentialError(
            "responses_backend: credentials creds/openai: no such ref".to_string(),
        ))
    }
}

fn sse(events: &[Value]) -> String {
    let mut s = String::new();
    for e in events {
        let ty = e.get("type").and_then(Value::as_str).unwrap_or("event");
        s.push_str(&format!(
            "event: {ty}\ndata: {}\n\n",
            serde_json::to_string(e).unwrap()
        ));
    }
    s
}

fn done(status: &str, reason: Option<&str>, input_tokens: i64) -> Value {
    let mut resp = json!({"status": status, "usage": {"input_tokens": input_tokens}});
    if let Some(r) = reason {
        resp["incomplete_details"] = json!({"reason": r});
    }
    let ty = if status == "completed" {
        "response.completed"
    } else {
        "response.incomplete"
    };
    json!({"type": ty, "response": resp})
}

fn text(chunks: &[&str], status: &str, reason: Option<&str>) -> String {
    let mut evts = vec![
        json!({"type": "response.created", "response": {"status": "in_progress"}}),
        json!({"type": "response.output_item.added", "item": {"type": "message"}}),
    ];
    for c in chunks {
        evts.push(json!({"type": "response.output_text.delta", "delta": c}));
    }
    evts.push(done(status, reason, 42));
    sse(&evts)
}

fn provider(endpoint: String, max_tokens: i64, sampling: Map<String, Value>) -> ResponsesProvider {
    ResponsesProvider {
        kernel: Arc::new(Kernel::new()),
        self_id: AgentId::from(format!("resp_{}", endpoint.len()).as_str()),
        usage: fantastic_ai::usage::Counter::default(),
        endpoint,
        model: "qwen-test".to_string(),
        key: Arc::new(FixedKey("sk-test")),
        max_tokens,
        window: None,
        sampling,
        effort: None,
        report: ReportCell::default(),
        stream_idle: fantastic_ai::provider::stream_idle_of(&serde_json::Map::new()),
    }
}

fn msgs() -> Vec<Value> {
    vec![
        json!({"role": "system", "content": "be terse"}),
        json!({"role": "user", "content": "hi"}),
        json!({"role": "assistant", "content": "hello"}),
        json!({"role": "user", "content": "again"}),
    ]
}

/// Drain a pass: the joined text, or the first error's message.
async fn drain(p: &ResponsesProvider, max_tokens: Option<i64>) -> Result<String, String> {
    let mut s = p.chat(&msgs(), max_tokens).await.map_err(|e| e.message)?;
    let mut out = String::new();
    while let Some(ev) = s.next().await {
        match ev {
            Ok(ProviderEvent::Token(t)) => out.push_str(&t),
            Err(e) => return Err(e.message),
        }
    }
    Ok(out)
}

async fn serve(body: String) -> (MockServer, String) {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/responses"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(body),
        )
        .mount(&server)
        .await;
    let ep = format!("{}/v1/responses", server.uri());
    (server, ep)
}

/// Decode a whole body through the line decoder; the text, then the verdict.
fn decode_all(body: &str, bounded: bool) -> (String, Option<String>, ReportCell) {
    let report = ReportCell::default();
    let mut st = SseState::new(
        Arc::clone(&report),
        fantastic_ai::usage::Counter::default(),
        bounded,
    );
    let mut out = String::new();
    for line in body.lines() {
        match decode_sse_line(&mut st, line) {
            Ok(evs) => {
                for ProviderEvent::Token(t) in evs {
                    out.push_str(&t);
                }
            }
            Err(e) => return (out, Some(e.message), report),
        }
        if st.stop {
            break;
        }
    }
    if let Some(m) = st.wrap.close_marker() {
        out.push_str(m);
    }
    let verdict = st.finish();
    (out, verdict, report)
}

/// #1201: `usage.input_tokens_details.cached_tokens` reaches the report and the counter; a usage
/// naming none leaves `cache_read` `None`.
#[test]
fn cached_tokens_reach_the_report_and_the_counter() {
    let counter = fantastic_ai::usage::Counter::default();
    let report = ReportCell::default();
    let mut st = SseState::new(Arc::clone(&report), counter.clone(), false);
    let ev = json!({"type": "response.completed", "response": {"status": "completed",
        "usage": {"input_tokens": 100, "output_tokens": 5, "input_tokens_details": {"cached_tokens": 70}}}});
    decode_sse_line(&mut st, &format!("data: {ev}")).expect("decoded");
    let r = report.lock().unwrap().clone();
    assert_eq!(
        (r.prompt_tokens, r.cache_read, r.cache_write),
        (Some(100), Some(70), None)
    );
    let (_, _, plain) = decode_all(&sse(&[done("completed", None, 12)]), false);
    assert_eq!(plain.lock().unwrap().cache_read, None);
}

/// The error a `chat` call returns when the endpoint answers `code` before any stream.
async fn status_refusal(code: u16) -> ProviderError {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/responses"))
        .respond_with(ResponseTemplate::new(code))
        .mount(&server)
        .await;
    let p = provider(format!("{}/v1/responses", server.uri()), 900, Map::new());
    match p.chat(&msgs(), None).await {
        Ok(_) => panic!("chat must refuse an HTTP {code}"),
        Err(e) => e,
    }
}

#[tokio::test]
async fn a_503_is_a_transport_failure_and_a_401_is_not() {
    let overloaded = status_refusal(503).await;
    assert!(
        overloaded.is_transient(),
        "503 must be transport: {}",
        overloaded.message
    );
    let unauthorized = status_refusal(401).await;
    assert!(
        !unauthorized.is_transient(),
        "401 must not be transport: {}",
        unauthorized.message
    );
}

/// AN HTTP ERROR IS CLASSED BY THE SHARED CLASSIFIER: a refused key or an unknown
/// model no retry mends, a 5xx is the link, a 400 is this request's own failure.
#[tokio::test]
async fn http_errors_are_classed_by_the_shared_classifier() {
    use fantastic_ai::provider::ErrorClass;
    use fantastic_kernel::refusal::{NOT_FOUND, UNAUTHORIZED};
    for (code, want) in [
        (401, ErrorClass::Permanent(UNAUTHORIZED)),
        (403, ErrorClass::Permanent(UNAUTHORIZED)),
        (404, ErrorClass::Permanent(NOT_FOUND)),
        (429, ErrorClass::Transient),
        (500, ErrorClass::Transient),
        (503, ErrorClass::Transient),
        (400, ErrorClass::Pass),
    ] {
        let e = status_refusal(code).await;
        assert_eq!(e.class, want, "HTTP {code}");
        assert!(
            e.message.contains(&format!("responses {code}")),
            "names the status: {}",
            e.message
        );
    }
}

#[test]
fn to_responses_spells_the_items_exactly() {
    let (ins, items) = to_responses(&[
        json!({"role": "system", "content": "first"}),
        json!({"role": "system", "content": "last wins"}),
        json!({"role": "user", "content": "hi"}),
        json!({"role": "assistant", "content": ""}),
        json!({"role": "tool", "content": "dropped"}),
    ]);
    assert_eq!(ins, Some(json!("last wins")));
    assert_eq!(
        items,
        vec![
            json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": "hi"}]}),
            json!({"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "(no content)"}]}),
        ]
    );
    let (ins, _) = to_responses(&[json!({"role": "system", "content": ""})]);
    assert_eq!(
        ins, None,
        "a falsy system block means no `instructions` key"
    );
}

#[tokio::test]
async fn request_is_stateless_typed_items_no_tools_in_a_fixed_key_order() {
    let (server, ep) = serve(text(&["ok"], "completed", None)).await;
    let mut sampling = Map::new();
    sampling.insert("temperature".into(), json!(0.2));
    let p = provider(ep.clone(), 900, sampling);
    assert_eq!(drain(&p, None).await.unwrap(), "ok");
    let reqs = server.received_requests().await.unwrap();
    assert_eq!(reqs.len(), 1);
    assert_eq!(
        reqs[0]
            .headers
            .get("authorization")
            .unwrap()
            .to_str()
            .unwrap(),
        "Bearer sk-test"
    );
    let body: Map<String, Value> = serde_json::from_slice(&reqs[0].body).unwrap();
    let keys: Vec<&str> = body.keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        vec![
            "model",
            "input",
            "max_output_tokens",
            "stream",
            "store",
            "instructions",
            "temperature"
        ]
    );
    assert_eq!(body["max_output_tokens"], 900);
    assert_eq!(body["store"], false);
    assert_eq!(body["instructions"], "be terse");
    assert_eq!(body["input"].as_array().unwrap().len(), 3);
    assert!(!body.contains_key("tools"));
    // a side call's own bound wins
    drain(&p, Some(64)).await.unwrap();
    let reqs = server.received_requests().await.unwrap();
    let body: Value = serde_json::from_slice(&reqs[1].body).unwrap();
    assert_eq!(body["max_output_tokens"], 64);
}

/// THE EFFORT (#965) on the Responses API, per call form (a pass, and a side call bounded
/// by its own `max_tokens`): each level lands as `reasoning.effort`, and `max` as its top,
/// `high`; no effort sends no `reasoning`. `sampling` may not set it.
#[tokio::test]
async fn each_effort_lands_as_reasoning_effort() {
    let (server, ep) = serve(text(&["ok"], "completed", None)).await;
    let efforts = [
        None,
        Some(Effort::Low),
        Some(Effort::Medium),
        Some(Effort::High),
        Some(Effort::Max),
    ];
    for effort in efforts {
        let mut p = provider(ep.clone(), 900, Map::new());
        p.effort = effort;
        drain(&p, None).await.unwrap();
        drain(&p, Some(64)).await.unwrap();
    }
    let sent: Vec<Value> = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|r| {
            serde_json::from_slice::<Value>(&r.body)
                .unwrap()
                .get("reasoning")
                .cloned()
                .unwrap_or(Value::Null)
        })
        .collect();
    let want: Vec<Value> = [
        Value::Null,
        json!({"effort": "low"}),
        json!({"effort": "medium"}),
        json!({"effort": "high"}),
        json!({"effort": "high"}),
    ]
    .into_iter()
    .flat_map(|v| [v.clone(), v])
    .collect();
    assert_eq!(sent, want);
    let meta = json!({"endpoint": ep, "model": "m", "credentials": {"store": "s", "ref": "r"},
                      "sampling": {"reasoning": {"effort": "low"}}});
    let p = build_provider_with(
        &Arc::new(Kernel::new()),
        &AgentId::from("r1"),
        meta.as_object().cloned().unwrap(),
        Arc::new(FixedKey("k")),
        fantastic_ai::usage::Counter::default(),
    );
    let err = match p.chat(&msgs(), None).await {
        Ok(_) => panic!("a sampling that sets reasoning must refuse the pass"),
        Err(e) => e.message,
    };
    assert!(err.contains("`sampling` may not set reasoning"), "{err}");
}

#[test]
fn thinking_is_wrapped_not_dropped() {
    let body = sse(&[
        json!({"type": "response.reasoning_text.delta", "delta": "let me "}),
        json!({"type": "response.reasoning_text.delta", "delta": "think"}),
        json!({"type": "response.output_text.delta", "delta": "answer"}),
        done("completed", None, 7),
    ]);
    let (out, verdict, report) = decode_all(&body, false);
    assert_eq!(out, "<think>let me think</think>answer");
    assert_eq!(verdict, None);
    assert_eq!(report.lock().unwrap().prompt_tokens, Some(7));
    assert_eq!(
        report.lock().unwrap().stop_reason.as_deref(),
        Some("completed")
    );
}

#[test]
fn a_reasoning_summary_is_the_thought_channel_too() {
    let body = sse(&[
        json!({"type": "response.reasoning_summary_text.delta", "delta": "sum"}),
        json!({"type": "response.output_text.delta", "delta": "out"}),
        done("completed", None, 1),
    ]);
    assert_eq!(decode_all(&body, false).0, "<think>sum</think>out");
}

/// A REASONING ITEM IS THINKING (#973), text or none: the span opens when the item is
/// added and closes when it is done, so a model reasoning with nothing shown is seen
/// thinking; a summary streamed inside the item is wrapped once.
#[test]
fn a_reasoning_item_with_no_text_opens_and_closes_the_thought() {
    let item = |ty: &str| json!({"type": ty, "item": {"type": "reasoning", "summary": []}});
    let body = sse(&[
        item("response.output_item.added"),
        item("response.output_item.done"),
        json!({"type": "response.output_item.added", "item": {"type": "message"}}),
        json!({"type": "response.output_text.delta", "delta": "answer"}),
        done("completed", None, 1),
    ]);
    assert_eq!(decode_all(&body, false).0, "<think></think>answer");
    let body = sse(&[
        item("response.output_item.added"),
        json!({"type": "response.reasoning_summary_text.delta", "delta": "sum"}),
        item("response.output_item.done"),
        json!({"type": "response.output_text.delta", "delta": "out"}),
        done("completed", None, 1),
    ]);
    assert_eq!(decode_all(&body, false).0, "<think>sum</think>out");
}

#[test]
fn all_thought_pass_still_closes_the_wrapper() {
    let body = sse(&[
        json!({"type": "response.reasoning_text.delta", "delta": "hm"}),
        done("completed", None, 1),
    ]);
    assert_eq!(decode_all(&body, false).0, "<think>hm</think>");
}

#[test]
fn a_cut_main_pass_is_an_error_and_a_bounded_cut_an_answer() {
    let body = text(&["half a "], "incomplete", Some("max_output_tokens"));
    let (_, verdict, report) = decode_all(&body, false);
    let why = verdict.expect("an unbounded cut is an error");
    assert!(
        why.contains("without completing") && why.contains("max_output_tokens"),
        "{why}"
    );
    assert_eq!(
        report.lock().unwrap().stop_reason.as_deref(),
        Some("max_tokens")
    );
    let (out, verdict, report) = decode_all(&body, true);
    assert_eq!((out.as_str(), verdict), ("half a ", None));
    assert_eq!(
        report.lock().unwrap().stop_reason.as_deref(),
        Some("max_tokens")
    );
}

#[test]
fn no_terminal_event_is_a_cut_connection() {
    let body = sse(&[json!({"type": "response.output_text.delta", "delta": "x"})]);
    let why = decode_all(&body, false).1.expect("error");
    assert!(why.contains("connection cut mid-stream"), "{why}");
}

#[test]
fn response_failed_and_a_native_function_call_are_loud() {
    let body = sse(&[
        json!({"type": "response.failed", "response": {"error": {"message": "upstream died"}}}),
    ]);
    let why = decode_all(&body, false).1.expect("error");
    assert!(why.contains("upstream died"), "{why}");
    let body = sse(&[
        json!({"type": "response.output_item.added", "item": {"type": "function_call", "name": "send"}}),
    ]);
    let why = decode_all(&body, false).1.expect("error");
    assert!(
        why.contains("native function_call") && why.contains("{json}"),
        "{why}"
    );
}

/// The first error a pass raises when the endpoint answers 200, streams some text, then
/// sends `fault` — an `error` or `response.failed` event (issue #945).
async fn in_stream_fault(fault: Value) -> ProviderError {
    let (_srv, ep) = serve(sse(&[
        json!({"type": "response.created", "response": {"status": "in_progress"}}),
        json!({"type": "response.output_item.added", "item": {"type": "message"}}),
        json!({"type": "response.output_text.delta", "delta": "some"}),
        fault,
    ]))
    .await;
    let p = provider(ep, 16, Map::new());
    let mut s = p
        .chat(&msgs(), None)
        .await
        .map_err(|e| e.message)
        .expect("the stream opens");
    while let Some(ev) = s.next().await {
        if let Err(e) = ev {
            return e;
        }
    }
    panic!("the pass raised no error");
}

/// Both spellings of an in-stream failure for one `code`.
async fn in_stream_faults(code: &str) -> [ProviderError; 2] {
    [
        in_stream_fault(json!({"type": "error", "code": code, "message": "boom"})).await,
        in_stream_fault(json!({
            "type": "response.failed",
            "response": {"error": {"code": code, "message": "boom"}}
        }))
        .await,
    ]
}

#[tokio::test]
async fn an_in_stream_server_fault_is_transport() {
    for code in ["server_error", "rate_limit_exceeded", "overloaded_error"] {
        for e in in_stream_faults(code).await {
            assert!(e.is_transient(), "{code}: {e}");
            assert!(e.message.contains("boom"), "{e}");
        }
    }
}

#[tokio::test]
async fn an_in_stream_bad_request_stays_a_pass_failure() {
    for code in ["invalid_prompt", "invalid_request_error"] {
        for e in in_stream_faults(code).await {
            assert_eq!(
                e.class,
                fantastic_ai::provider::ErrorClass::Pass,
                "{code}: {e}"
            );
        }
    }
}

#[tokio::test]
async fn an_in_stream_refusal_is_permanent() {
    use fantastic_kernel::refusal::{NOT_FOUND, UNAUTHORIZED};
    for (code, want) in [
        ("invalid_api_key", UNAUTHORIZED),
        ("model_not_found", NOT_FOUND),
    ] {
        for e in in_stream_faults(code).await {
            assert_eq!(e.permanent_code(), Some(want), "{code}: {e}");
        }
    }
}

#[tokio::test]
async fn missing_key_endpoint_or_model_fail_loud_naming_it() {
    let mut p = provider("http://127.0.0.1:1/v1/responses".into(), 16, Map::new());
    p.key = Arc::new(Refused);
    let e = match p.chat(&msgs(), None).await {
        Err(e) => e,
        Ok(_) => panic!("a refused key must fail the pass"),
    };
    assert_eq!(
        e.message,
        "responses_backend: credentials creds/openai: no such ref"
    );
    assert_eq!(e.kind, "CredentialError");
    let p = provider(String::new(), 16, Map::new());
    assert!(drain(&p, None)
        .await
        .unwrap_err()
        .contains("no `endpoint` set"));
    let mut p = provider("http://127.0.0.1:1/v1/responses".into(), 16, Map::new());
    p.model = String::new();
    assert!(drain(&p, None)
        .await
        .unwrap_err()
        .contains("no `model` set"));
}

/// A record with no endpoint or no model guesses neither: the provider built from it
/// fails its pass naming the missing field.
#[tokio::test]
async fn a_provider_built_without_an_endpoint_or_a_model_fails_naming_it() {
    for field in ["endpoint", "model"] {
        // nothing listens there: a pass that was sent would fail as the link
        let mut meta = Map::new();
        meta.insert("endpoint".into(), json!("http://127.0.0.1:1/v1/responses"));
        meta.insert("model".into(), json!("m"));
        meta.remove(field);
        let p = build_provider_with(
            &Arc::new(Kernel::new()),
            &AgentId::from("r1"),
            meta,
            Arc::new(FixedKey("sk-test")),
            fantastic_ai::usage::Counter::default(),
        );
        let e = match p.chat(&msgs(), None).await {
            Ok(_) => panic!("a pass with no `{field}` must fail"),
            Err(e) => e,
        };
        assert_eq!(e.kind, "ValueError", "{field}: {e}");
        assert!(!e.is_transient(), "{field}: {e}");
        assert!(
            e.message.contains("responses_backend") && e.message.contains(&format!("`{field}`")),
            "{field}: {e}"
        );
    }
}

#[tokio::test]
async fn transport_retry_is_bounded_and_deliberate_answers_are_not_retried() {
    // a CDN error page twice, then success
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(521)
                .insert_header("content-type", "text/html")
                .set_body_string("<!DOCTYPE html>"),
        )
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(text(&["recovered"], "completed", None)),
        )
        .mount(&server)
        .await;
    let p = provider(format!("{}/v1/responses", server.uri()), 16, Map::new());
    assert_eq!(drain(&p, None).await.unwrap(), "recovered");
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
    // a JSON 404 is the endpoint answering: one request, loud
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(404)
                .insert_header("content-type", "application/json")
                .set_body_string("{\"error\": \"not found\"}"),
        )
        .mount(&server)
        .await;
    let p = provider(format!("{}/v1/responses", server.uri()), 16, Map::new());
    assert!(drain(&p, None).await.unwrap_err().contains("responses 404"));
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

/// The ref the agent's record names in the test credential store.
const KEY_REF: &str = "openai";

/// Store (or rotate) the agent's key, bound to the host of its endpoint.
async fn set_key(kernel: &Arc<Kernel>, tmp: &tempfile::TempDir, id: &AgentId, key: &str) {
    let endpoint = fantastic_ai::helpers::agent_meta(id, kernel)["endpoint"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    creds::set_key(kernel, tmp.path(), id.as_str(), KEY_REF, &endpoint, key).await;
}

/// A kernel with the ram store, the credential store, and one responses agent
/// pointed at `endpoint` whose `credentials` name the store's `openai` ref.
async fn mk_kernel(tmp: &tempfile::TempDir, endpoint: &str) -> (Arc<Kernel>, AgentId) {
    mk_kernel_with(tmp, endpoint, json!({})).await
}

/// [`mk_kernel`] with extra record fields — a stall test sets its read clock.
async fn mk_kernel_with(
    tmp: &tempfile::TempDir,
    endpoint: &str,
    extra: Value,
) -> (Arc<Kernel>, AgentId) {
    let mut kernel = Kernel::new();

    kernel.bundles.register(
        fantastic_ai_core::chat_bundle::HANDLER_MODULE,
        fantastic_ai_core::chat_bundle::AiChatBundle,
    );
    kernel.bundles.register(HANDLER_MODULE, ResponsesBundle);
    kernel.bundles.register(
        fantastic_ram_store::HANDLER_MODULE,
        fantastic_ram_store::RamStoreBundle::default(),
    );
    kernel
        .bundles
        .register(fantastic_credential_store::HANDLER_MODULE, creds::bundle());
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
    let id = format!(
        "resp_{}",
        tmp.path()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .replace('.', "_")
    );
    let mut memory = fantastic_ram_store::test_support::memory_meta(
        &kernel,
        &id,
        json!({"cli": {"call": ["*"]}}),
    )
    .await;
    creds::ensure_store(&kernel, tmp.path(), &id).await;
    creds::add_credentials(&mut memory, KEY_REF);
    let mut create = json!({
        "type": "create_agent",
        "parent_id": "kernel",
        "handler_module": HANDLER_MODULE,
        "id": id,
        "model": "test-model",
        "endpoint": endpoint,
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
    .await;
    (kernel, AgentId::from(id.as_str()))
}

#[tokio::test]
async fn reflect_sentence_is_exact() {
    let tmp = tempfile::TempDir::new().unwrap();
    let (kernel, id) = mk_kernel(&tmp, "http://127.0.0.1:1/v1/responses").await;
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(id, json!({"type": "reflect"}))],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["sentence"], MAN);
    assert_eq!(r["model"], "test-model");
    assert_eq!(r["endpoint"], "http://127.0.0.1:1/v1/responses");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn send_streams_tokens_raw_on_both_channels() {
    let server = MockServer::start().await;
    let body = sse(&[
        json!({"type": "response.created", "response": {"status": "in_progress"}}),
        json!({"type": "response.reasoning_text.delta", "delta": "pondering"}),
        json!({"type": "response.output_text.delta", "delta": "hel"}),
        json!({"type": "response.output_text.delta", "delta": "lo"}),
        done("completed", None, 12),
    ]);
    Mock::given(method("POST"))
        .and(path("/v1/responses"))
        .and(header("authorization", "Bearer sk-x"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(body),
        )
        .mount(&server)
        .await;
    let tmp = tempfile::TempDir::new().unwrap();
    let (kernel, id) = mk_kernel(&tmp, &format!("{}/v1/responses", server.uri())).await;
    set_key(&kernel, &tmp, &id, "sk-x").await;
    let chat = pair_chat(&kernel, &id).await; // the chat streams to its caller
    let mut rx = kernel.ensure_inbox(&chat);
    let k2 = Arc::clone(&kernel);
    let join = tokio::spawn(async move {
        fantastic_kernel::test_support::send_settled(
            &k2,
            vec![Item::new(
                chat,
                json!({"type": "send", "text": "hi", "client_id": "c"}),
            )],
        )
        .await
        .remove(0)
        .result
    });
    let mut tokens = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_millis(100), rx.recv()).await {
            Ok(Some(ev)) => {
                let ev = ev.payload;
                if ev["type"] == "token" {
                    tokens.push_str(ev["text"].as_str().unwrap_or(""));
                } else if ev["type"] == "status" && ev["phase"] == "done" {
                    break;
                }
            }
            Ok(None) => break,
            Err(_) => {}
        }
    }
    let r = join.await.unwrap();
    assert_eq!(
        tokens, "<think>pondering</think>hello",
        "streamed raw, both channels"
    );
    // the reply is the answer: thinking never leaves the agent (ai-core's
    // business, not this provider's)
    assert_eq!(r["accepted"], json!(true), "{r}");
    assert!(fantastic_ai::state::settle(&kernel, Duration::from_secs(20)).await);
    assert_eq!(
        last_answer(&kernel, &id).await,
        "hello"
    );
}

/// #970: a pass is priced at the record's `prices` from the usage the endpoint reports
/// (a dated model takes its undated id's entry): uncached + output = the total, by hand.
/// A record without `prices` makes the pass unpriced, never $0.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pass_is_priced_at_the_records_prices_and_unpriced_without_them() {
    async fn answer_row(extra: Value) -> Value {
        let body = sse(&[
            json!({"type": "response.output_text.delta", "delta": DONE_OK}),
            json!({"type": "response.completed",
                   "response": {"status": "completed", "usage": {"input_tokens": 1000, "output_tokens": 200}}}),
        ]);
        let (_server, ep) = serve(body).await;
        let tmp = tempfile::TempDir::new().unwrap();
        let (kernel, id) = mk_kernel_with(&tmp, &ep, extra).await;
        set_key(&kernel, &tmp, &id, "sk-x").await;
        let chat = pair_chat(&kernel, &id).await;
        fantastic_ai_core::never_ask_again(&kernel, &chat).await;
        send_once(&kernel, &id).await;
        let rows = chat_rows(&kernel, &id).await;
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
    let cost = answer_row(json!({"model": "test-model-20261201",
                                 "prices": {"test-model": {"input": 3.0, "output": 15.0}}}))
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
    let none = answer_row(json!({})).await;
    assert_eq!(none["unpriced"], json!(true), "{none}");
    assert!(
        none.get("usd").is_none() && none["running"].get("usd").is_none(),
        "never $0: {none}"
    );
}

/// #970: the `usage` verb counts the passes this kernel ran (the usage the endpoint
/// reports), priced at the record's `prices` (a dated model takes its undated id's
/// entry); `reset` answers the counts, then zeroes them, and the next pass counts from
/// zero. A record without `prices` answers the counts alone, never $0; one that prices
/// other models names this one unpriced.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_usage_verb_counts_the_passes_priced_and_reset_zeroes_them() {
    let body = sse(&[
        json!({"type": "response.output_text.delta", "delta": DONE_OK}),
        json!({"type": "response.completed",
               "response": {"status": "completed", "usage": {"input_tokens": 1000, "output_tokens": 200}}}),
    ]);
    let (_server, ep) = serve(body).await;
    async fn usage(kernel: &Arc<Kernel>, id: &AgentId, payload: Value) -> Value {
        fantastic_kernel::test_support::send_settled(kernel, vec![Item::new(id.clone(), payload)])
            .await
            .remove(0)
            .result
    }
    async fn provider(ep: &str, extra: Value) -> (Arc<Kernel>, AgentId, tempfile::TempDir) {
        let tmp = tempfile::TempDir::new().unwrap();
        let (kernel, id) = mk_kernel_with(&tmp, ep, extra).await;
        set_key(&kernel, &tmp, &id, "sk-x").await;
        (kernel, id, tmp)
    }
    let (kernel, id, _tmp) = provider(
        &ep,
        json!({"model": "test-model-20261201", "prices": {"test-model": {"input": 3.0, "output": 15.0}}}),
    )
    .await;
    assert_eq!(
        usage(&kernel, &id, json!({"type": "usage"})).await["requests"],
        json!(0)
    );
    let chat = pair_chat(&kernel, &id).await;
    fantastic_ai_core::never_ask_again(&kernel, &chat).await;
    send_once(&kernel, &id).await;
    send_once(&kernel, &id).await;
    let u = usage(&kernel, &id, json!({"type": "usage"})).await;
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
        usage(&kernel, &id, json!({"type": "usage", "reset": true})).await,
        u
    );
    assert_eq!(
        usage(&kernel, &id, json!({"type": "usage"})).await["requests"],
        json!(0)
    );
    send_once(&kernel, &id).await;
    let after = usage(&kernel, &id, json!({"type": "usage"})).await;
    assert_eq!(
        (after["requests"].clone(), after["prompt_tokens"].clone()),
        (json!(1), json!(1000)),
        "{after}"
    );
    let bad = usage(&kernel, &id, json!({"type": "usage", "reset": "yes"})).await;
    assert_eq!(bad["arg"], json!("reset"), "{bad}");
    // no prices: the counts alone, never $0
    let (kernel, id, _tmp) = provider(&ep, json!({})).await;
    let chat = pair_chat(&kernel, &id).await;
    fantastic_ai_core::never_ask_again(&kernel, &chat).await;
    send_once(&kernel, &id).await;
    let n = usage(&kernel, &id, json!({"type": "usage"})).await;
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
    // the reply named no cached tokens: unknown, not 0 hits
    assert_eq!(n["cache_read_tokens"], Value::Null, "{n}");
    assert!(
        n.get("cost_usd").is_none() && n.get("unpriced_models").is_none(),
        "{n}"
    );
    assert_eq!(n["by_model"]["test-model"]["requests"], json!(1), "{n}");
    // prices for other models only: this one is named unpriced
    let (kernel, id, _tmp) = provider(
        &ep,
        json!({"prices": {"llama-9": {"input": 1.0, "output": 1.0}}}),
    )
    .await;
    send_once(&kernel, &id).await;
    let o = usage(&kernel, &id, json!({"type": "usage"})).await;
    assert!(o.get("cost_usd").is_none(), "{o}");
    assert_eq!(o["unpriced_models"], json!(["test-model"]), "{o}");
}

/// `endpoint` is REQUIRED on the record — refused AT THE WRITE (the kind's
/// schema), naming the field and what it is, never only at the first pass.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_record_without_an_endpoint_is_refused_at_the_write_naming_it() {
    let tmp = tempfile::TempDir::new().unwrap();
    let (kernel, id) = mk_kernel(&tmp, "http://127.0.0.1:9/stub").await;
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "update_agent", "id": id.as_str(), "endpoint": ""}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["reason"], json!("bad_arg"), "{r}");
    assert_eq!(r["arg"], json!("endpoint"), "{r}");
}

/// `store:false` keeps the conversation ours and `model` is the record's — a
/// `sampling` key naming either is refused, never merged over it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sampling_may_not_override_what_the_provider_owns() {
    let tmp = tempfile::TempDir::new().unwrap();
    let (kernel, id) = mk_kernel(&tmp, "http://127.0.0.1:1/v1/responses").await;
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "update_agent", "id": id.as_str(),
                   "sampling": {"store": true, "temperature": 0.1, "model": "x"}}),
        )],
    )
    .await;
    let mut rxd = kernel.ensure_inbox(&pair_chat(&kernel, &id).await);
    send_once(&kernel, &id).await;
    // the failed pass names the refusal in its `failed` status
    let mut failed = Vec::new();
    while let Some(v) = rxd.try_recv() {
        if v.payload["type"] == "status" && v.payload["phase"] == "failed" {
            failed.push(
                v.payload["detail"]["error"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            );
        }
    }
    assert!(
        failed.iter().any(|e| e.contains(
            "responses_backend: `sampling` may not set model, store — those \
             are the pass's (`model`, the chat's `max_tokens` and `effort`) or the provider's own"
        )),
        "{failed:?}"
    );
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

/// The value of header `name` (case-insensitive) in a raw request head, as sent.
fn raw_header(head: &str, name: &str) -> Option<String> {
    let want = format!("{}:", name.to_ascii_lowercase());
    head.split("\r\n").find_map(|l| {
        l.to_ascii_lowercase().starts_with(&want).then(|| {
            l[want.len()..]
                .strip_prefix(' ')
                .unwrap_or(&l[want.len()..])
                .to_string()
        })
    })
}

/// Send one message, wait until every agent is quiet, and return the ack.
async fn send_once(kernel: &Arc<Kernel>, id: &AgentId) -> Value {
    let ack = fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(
            pair_chat(kernel, id).await,
            json!({"type": "send", "text": "go", "client_id": "t"}),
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
async fn chat_rows(kernel: &Arc<Kernel>, id: &AgentId) -> Vec<Value> {
    let chat = pair_chat(kernel, id).await;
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
async fn last_answer(kernel: &Arc<Kernel>, id: &AgentId) -> String {
    chat_rows(kernel, id)
        .await
        .iter()
        .rev()
        .find(|r| r["role"] == "assistant")
        .and_then(|r| r["content"].as_str())
        .unwrap_or_default()
        .to_string()
}

/// The contents of the chat's error rows: each failed pass's.
async fn error_rows(kernel: &Arc<Kernel>, id: &AgentId) -> Vec<String> {
    chat_rows(kernel, id)
        .await
        .iter()
        .filter(|r| r["kind"] == "error")
        .filter_map(|r| r["content"].as_str().map(str::to_string))
        .collect()
}

const DONE_OK: &str = "ok";

fn ok_response(_: usize) -> (Vec<u8>, bool) {
    full_response("text/event-stream", &text(&[DONE_OK], "completed", None))
}

/// A body cut mid-stream raises `stream: <reqwest's text ← every cause>`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_body_cut_mid_stream_raises_stream_and_the_cause_chain() {
    let (port, _log) = raw_stub(|_| {
        cut_response(
            "text/event-stream",
            "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"status\":\"in_progress\"}}\n\n",
        )
    })
    .await;
    let tmp = tempfile::TempDir::new().unwrap();
    let (kernel, id) = mk_kernel(&tmp, &format!("http://127.0.0.1:{port}/v1/responses")).await;
    set_key(&kernel, &tmp, &id, "sk").await;
    send_once(&kernel, &id).await;
    let errs = error_rows(&kernel, &id).await;
    assert!(
        errs.iter().any(|e| e.contains("stream: error decoding response body ← error reading a body from connection ← end of file before message length reached")),
        "{errs:?}"
    );
}

/// The key rides VERBATIM as `Authorization: Bearer <key>` (never trimmed: a key
/// with whitespace at an edge is refused by the reader, naming its ref); a key
/// ROTATED in the store rides the very next request (it is read per
/// request, never cached), and nothing pools.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_key_rides_verbatim_a_rotated_key_rides_next_and_nothing_pools() {
    let (port, log) = raw_stub(ok_response).await;
    let tmp = tempfile::TempDir::new().unwrap();
    let (kernel, id) = mk_kernel(&tmp, &format!("http://127.0.0.1:{port}/v1/responses")).await;
    set_key(&kernel, &tmp, &id, "sk-pad\tinner").await;
    send_once(&kernel, &id).await;
    assert_eq!(last_answer(&kernel, &id).await, DONE_OK);
    let first = log.heads().len();
    set_key(&kernel, &tmp, &id, "sk-next").await;
    send_once(&kernel, &id).await;
    assert_eq!(last_answer(&kernel, &id).await, DONE_OK);
    let heads = log.heads();
    assert!(first >= 1 && heads.len() > first, "{heads:#?}");
    for h in &heads[..first] {
        assert!(h.starts_with("POST /v1/responses HTTP/1.1\r\n"), "{h}");
        assert_eq!(
            raw_header(h, "authorization").as_deref(),
            Some("Bearer sk-pad\tinner"),
            "{h}"
        );
        assert_eq!(
            raw_header(h, "accept").as_deref(),
            Some("text/event-stream")
        );
    }
    for h in &heads[first..] {
        assert_eq!(
            raw_header(h, "authorization").as_deref(),
            Some("Bearer sk-next"),
            "a rotated key rides the next request: {h}"
        );
    }
    assert_eq!(
        log.conns(),
        heads.len(),
        "pool_max_idle_per_host(0): one connection per request"
    );
}

/// The unknown-type reply, as TEXT — a bare `{error}`; key order is wire.
#[tokio::test]
async fn unknown_type_wire_shape_is_byte_exact() {
    let tmp = tempfile::TempDir::new().unwrap();
    let (kernel, id) = mk_kernel(&tmp, "http://127.0.0.1:1/v1/responses").await;
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(id, json!({"type": "frob"}))],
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

/// A 200 whose body starts and then stops: the connection stays open and silent,
/// the stall under test. The read clock, not the connection, ends the pass (#177).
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
/// naming the stall, the seconds and the endpoint (#177).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stream_that_goes_quiet_fails_after_the_idle_window() {
    let (port, _log) = raw_stub(|_| {
        quiet_response(
            "text/event-stream",
            "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"status\":\"in_progress\"}}\n\n",
        )
    })
    .await;
    let tmp = tempfile::TempDir::new().unwrap();
    let endpoint = format!("http://127.0.0.1:{port}/v1/responses");
    let (kernel, id) = mk_kernel_with(&tmp, &endpoint, json!({"stream_idle_seconds": 0.2})).await;
    set_key(&kernel, &tmp, &id, "sk").await;
    let started = std::time::Instant::now();
    send_once(&kernel, &id).await;
    assert!(
        started.elapsed() < Duration::from_secs(30),
        "{:?}",
        started.elapsed()
    );
    let errs = error_rows(&kernel, &id).await;
    let err = errs
        .iter()
        .find(|e| e.contains("stream_stalled"))
        .map(String::as_str)
        .unwrap_or_default();
    assert!(err.contains("responses_backend: stream_stalled"), "{err}");
    assert!(err.contains("sent no bytes for 0.2s"), "{err}");
    assert!(err.contains(&endpoint), "{err}");
}

/// Headers that never come are the same stall: the window runs from the request
/// (#177).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_endpoint_that_never_answers_fails_after_the_idle_window() {
    let (port, _log) = raw_stub(|_| (Vec::new(), false)).await;
    let tmp = tempfile::TempDir::new().unwrap();
    let endpoint = format!("http://127.0.0.1:{port}/v1/responses");
    let (kernel, id) = mk_kernel_with(&tmp, &endpoint, json!({"stream_idle_seconds": 0.2})).await;
    set_key(&kernel, &tmp, &id, "sk").await;
    send_once(&kernel, &id).await;
    let errs = error_rows(&kernel, &id).await;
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
            "responses_backend",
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

#[test]
fn caching_takes_the_two_modes_and_refuses_anything_else() {
    // the same two modes as every backend
    let at_the_write = |mode: &str| {
        let meta = json!({"caching": mode});
        fantastic_kernel::verbs::check_record(
            "update_agent",
            "responses_backend",
            meta.as_object().unwrap(),
            &fantastic_kernel::declared::record::RECORD,
            &RECORD,
        )
    };
    for mode in ["none", "provider_cache"] {
        assert!(at_the_write(mode).is_ok(), "{mode}");
    }
    for mode in ["cleanup", "always"] {
        let refused = at_the_write(mode).expect_err("refused");
        assert_eq!(refused["arg"], json!("caching"), "{refused}");
    }
}

#[tokio::test]
async fn an_in_stream_error_with_only_a_type_is_classed_by_it() {
    for fault in [
        json!({"type": "error", "error": {"type": "server_error", "message": "boom"}}),
        json!({"type": "response.failed", "response": {"error": {"type": "server_error", "message": "boom"}}}),
    ] {
        let e = in_stream_fault(fault).await;
        assert!(e.is_transient(), "{e}");
    }
    let e =
        in_stream_fault(json!({"type": "error", "error": {"type": "whatever", "message": "boom"}}))
            .await;
    assert_eq!(e.class, fantastic_ai::provider::ErrorClass::Pass, "{e}");
}

/// THE WIRE the endpoint speaks (E96): a whole stream as the endpoint sends it, with the
/// full-text events after the deltas and the final response carrying the message again.
/// The answer is the deltas once; a reasoning stream before the first output delta is
/// the thought, closed before the answer; `sequence_number` and the `.done` text add
/// nothing; the request carries no native tools, `store:false` and no
/// `previous_response_id`.
#[tokio::test]
async fn a_whole_wire_stream_yields_the_deltas_once_and_the_request_is_stateless() {
    let mut seq = 0;
    let mut ev = |mut e: Value| {
        e["sequence_number"] = json!(seq);
        seq += 1;
        e
    };
    let final_response = json!({
        "object": "response", "status": "completed", "usage": {"input_tokens": 9},
        "output": [{"type": "message", "content": [{"type": "output_text", "text": "pong"}]}],
    });
    let body = sse(&[
        ev(json!({"type": "response.created", "response": {"status": "in_progress"}})),
        ev(json!({"type": "response.reasoning_text.delta", "delta": "think"})),
        ev(json!({"type": "response.reasoning_text.done", "text": "think"})),
        ev(json!({"type": "response.output_item.added", "item": {"type": "message"}})),
        ev(json!({"type": "response.output_text.delta", "delta": "po"})),
        ev(json!({"type": "response.output_text.delta", "delta": "ng"})),
        ev(json!({"type": "response.output_text.done", "text": "pong"})),
        ev(json!({"type": "response.completed", "response": final_response})),
    ]);
    let (out, verdict, report) = decode_all(&body, false);
    assert_eq!((out.as_str(), verdict), ("<think>think</think>pong", None));
    assert_eq!(report.lock().unwrap().prompt_tokens, Some(9));
    assert_eq!(
        report.lock().unwrap().stop_reason.as_deref(),
        Some("completed")
    );

    let (server, ep) = serve(body).await;
    let p = provider(ep, 900, Map::new());
    assert_eq!(drain(&p, None).await.unwrap(), "<think>think</think>pong");
    let reqs = server.received_requests().await.unwrap();
    let sent: Map<String, Value> = serde_json::from_slice(&reqs[0].body).unwrap();
    assert_eq!(sent["stream"], true);
    assert_eq!(sent["store"], false);
    for key in ["tools", "previous_response_id"] {
        assert!(!sent.contains_key(key), "{key} must not be sent");
    }
}

/// A bounded cut as the endpoint ends it (E96): `response.incomplete` with reason
/// `max_output_tokens` is the end of a side call's answer, and the report names the cut.
#[test]
fn a_max_output_tokens_cut_ends_incomplete_and_is_reported_as_a_cut() {
    let body = text(&["pon"], "incomplete", Some("max_output_tokens"));
    let (out, verdict, report) = decode_all(&body, true);
    assert_eq!((out.as_str(), verdict), ("pon", None));
    assert_eq!(
        report.lock().unwrap().stop_reason.as_deref(),
        Some("max_tokens")
    );
}

/// The provider's ratatui view draws its default model and the models it lists, one read each.
#[test]
fn provider_ratatui_view_draws_default_and_models() {
    let source = fantastic_kernel::bundle::Handler::ratatui(
        &crate::ResponsesBundle,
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

/// IMAGES (#622) on the Responses wire: a user message whose image parts carry their
/// bytes gets an `input_image` part per image, a `data:` URL each, before its
/// `input_text`; an image with no text sends no text part; a message with no image is
/// as before, and one whose image went as alt text stays plain text.
#[test]
fn an_image_is_an_input_image_part_before_the_text() {
    let (_, items) = to_responses(&[
        json!({"role": "user", "content": "look", "images": [
            {"type": "image", "ref": 5, "media_type": "image/png", "data": "/wAQ"},
            {"type": "image", "ref": 6, "media_type": "image/jpeg", "data": "AAEC"},
        ]}),
        json!({"role": "user", "content": "", "images": [{"ref": 7, "media_type": "image/png", "data": "AAEC"}]}),
        json!({"role": "user", "content": "[image 8: a red door]"}),
    ]);
    assert_eq!(
        items,
        vec![
            json!({"type": "message", "role": "user", "content": [
                {"type": "input_image", "image_url": "data:image/png;base64,/wAQ"},
                {"type": "input_image", "image_url": "data:image/jpeg;base64,AAEC"},
                {"type": "input_text", "text": "look"},
            ]}),
            json!({"type": "message", "role": "user", "content": [
                {"type": "input_image", "image_url": "data:image/png;base64,AAEC"},
            ]}),
            json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": "[image 8: a red door]"}]}),
        ]
    );
}

/// The binary entry (#622): a `complete` with `image` keeps its bytes for the request's
/// `complete`, answers `{rid, image, bytes}` and calls no server; without the bytes it is
/// refused naming `data`.
#[tokio::test]
async fn an_image_on_the_binary_path_is_kept_for_its_request() {
    use fantastic_kernel::bundle::Handler as _;
    let kernel = Arc::new(Kernel::new());
    let agent = AgentId::from("r1");
    let call = || {
        metered::Call::Complete(
            serde_json::from_value(
                json!({"rid": "c~1", "image": {"ref": "5", "media_type": "image/png"}}),
            )
            .unwrap(),
        )
    };
    let body = fantastic_kernel::outcome::Blob::key("data", vec![0xff, 0x00, 0x10]);
    let (r, out) = ResponsesBundle
        .handle_binary(&agent, call(), Some(body), &kernel)
        .await
        .unwrap();
    assert_eq!(r, Some(json!({"rid": "c~1", "image": "5", "bytes": 3})));
    assert!(out.is_none());
    assert!(!fantastic_ai::image_bytes::take(&kernel, "r1", "c~1").is_empty());
    let (r, _) = ResponsesBundle
        .handle_binary(&agent, call(), None, &kernel)
        .await
        .unwrap();
    let r = r.unwrap();
    assert_eq!(r["arg"], "data", "{r}");
    assert_eq!(r["reason"], fantastic_kernel::refusal::MISSING_ARG, "{r}");
}

/// IMAGE SUPPORT (#622) is set in the provider's config, never detected: with no
/// `capabilities` setting the model has no images; the setting turns it on with its
/// limits as written, and a model it does not name stays off.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn image_support_comes_from_the_capabilities_setting_not_detection() {
    async fn ask(kernel: &Arc<Kernel>, to: &str, payload: Value) -> Value {
        fantastic_kernel::test_support::send_settled(
            kernel,
            vec![Item::new(AgentId::from(to), payload)],
        )
        .await
        .remove(0)
        .result
    }
    let tmp = tempfile::TempDir::new().unwrap();
    let (kernel, id) = mk_kernel_with(
        &tmp,
        "http://127.0.0.1:1/v1/responses",
        json!({"model": "vis", "models": ["vis", "txt"]}),
    )
    .await;
    let id = id.as_str().to_string();
    let r = ask(&kernel, &id, json!({"type": "reflect"})).await;
    assert_eq!(
        r["capabilities"],
        json!({"vis": {"images": false}, "txt": {"images": false}}),
        "{r}"
    );
    let c = ask(&kernel, &id, json!({"type": "capabilities"})).await;
    assert_eq!(c["capabilities"], r["capabilities"], "{c}");
    assert_eq!(c["model"], json!("vis"), "{c}");

    let store = fantastic_ai::helpers::agent_meta(&AgentId::from(id.as_str()), &kernel)
        ["memory_store_id"]
        .as_str()
        .expect("store")
        .to_string();
    let kept =
        json!({"vis": {"images": true, "max_images": 4, "max_bytes": 1000, "max_pixels": 2000}});
    let w = fantastic_kernel::test_support::as_agent(AgentId::from(id.as_str()), async {
        ask(&kernel, &store, json!({"type": "append", "rows": [{"kind": "setting", "name": "capabilities", "value": kept}]})).await
    })
    .await;
    assert!(w.get("error").is_none(), "{w}");
    let r = ask(&kernel, &id, json!({"type": "reflect"})).await;
    assert_eq!(r["capabilities"]["vis"], kept["vis"], "{r}");
    assert_eq!(r["capabilities"]["txt"], json!({"images": false}), "{r}");
}

/// A `max_tokens` the prompt might not leave room for in the record's `context_window` is not
/// sent (#1319): a server that counts both against one window would refuse the request.
#[tokio::test]
async fn a_cap_the_window_has_no_room_for_is_not_sent() {
    let (server, ep) = serve(text(&["ok"], "completed", None)).await;
    let meta = json!({"endpoint": ep, "model": "m", "max_tokens": 64000, "context_window": 65536});
    let p = build_provider_with(
        &Arc::new(Kernel::new()),
        &AgentId::from("resp_window"),
        meta.as_object().cloned().unwrap(),
        Arc::new(FixedKey("k")),
        fantastic_ai::usage::Counter::default(),
    );
    let user = |text: String| [json!({"role": "user", "content": text})];
    for (msgs, bound) in [
        (user("x".repeat(6000)), None),
        (user("x".repeat(6000)), Some(64000)),
        (user("hi".into()), None),
    ] {
        let mut s = p.chat(&msgs, bound).await.map_err(|e| e.message).unwrap();
        while s.next().await.is_some() {}
    }
    let caps: Vec<Value> = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|r| serde_json::from_slice::<Value>(&r.body).unwrap()["max_output_tokens"].clone())
        .collect();
    assert_eq!(caps, [Value::Null, json!(64000), json!(64000)]);
}

/// A DROPPED STREAM IS THE LINK (#1320): a body that breaks, and one that closes before its
/// terminal event, are transient; a terminal event that says incomplete is the pass's own.
#[tokio::test]
async fn a_dropped_stream_is_a_link_failure_and_an_incomplete_answer_is_not() {
    let first = |ep: String| async move {
        let p = provider(ep, 100, Map::new());
        let mut s = p.chat(&msgs(), None).await.map_err(|e| e.message).unwrap();
        loop {
            match s.next().await.expect("the stream raises") {
                Ok(_) => {}
                Err(e) => return e,
            }
        }
    };
    let half = sse(&[json!({"type": "response.output_text.delta", "delta": "half"})]);
    let body = half.clone();
    let (port, _log) = raw_stub(|_| cut_response("text/event-stream", "event: x\n\n")).await;
    let broken = first(format!("http://127.0.0.1:{port}/v1/responses")).await;
    let (_closed, ep) = serve(body).await;
    let closed = first(ep).await;
    let (_cut, ep) = serve(text(&["x"], "incomplete", Some("max_output_tokens"))).await;
    let incomplete = first(ep).await;
    assert_eq!(
        [&broken, &closed, &incomplete].map(ProviderError::is_transient),
        [true, true, false],
        "{broken} / {closed} / {incomplete}"
    );
    // only the pass cut at its output bound hands its text over (#1320)
    assert_eq!(
        [&broken, &closed, &incomplete].map(|e| e.text.is_some()),
        [false, false, true]
    );
}

/// The body one pass of a provider with the record fields `extra` sends.
async fn sent_with(extra: Value) -> Value {
    let (server, ep) = serve(text(&["ok"], "completed", None)).await;
    let mut meta = json!({"endpoint": ep, "model": "m"});
    for (k, v) in extra.as_object().cloned().unwrap() {
        meta[k] = v;
    }
    let p = build_provider_with(
        &Arc::new(Kernel::new()),
        &AgentId::from("resp_sent"),
        meta.as_object().cloned().unwrap(),
        Arc::new(FixedKey("k")),
        fantastic_ai::usage::Counter::default(),
    );
    let mut s = p.chat(&msgs(), None).await.map_err(|e| e.message).unwrap();
    while s.next().await.is_some() {}
    let sent = server.received_requests().await.unwrap();
    serde_json::from_slice(&sent[0].body).unwrap()
}

/// The knobs the Responses API takes are sent (#1320); a key `sampling` names too is the
/// runner's own spelling and stands.
#[tokio::test]
async fn the_records_temperature_and_top_p_are_sent() {
    let b = sent_with(json!({"temperature": 1.0, "top_p": 0.99, "sampling": {"top_p": 0.5}})).await;
    assert_eq!(
        (&b["temperature"], &b["top_p"]),
        (&json!(1.0), &json!(0.5)),
        "{b}"
    );
}

/// A record with no `max_tokens` asks for the shared default budget (#1320).
#[tokio::test]
async fn a_record_with_no_max_tokens_asks_for_the_shared_default() {
    let b = sent_with(json!({})).await;
    assert_eq!(
        b["max_output_tokens"],
        json!(fantastic_ai::constants::DEFAULT_PASS_TOKENS),
        "{b}"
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
                .set_body_string(
                    "data: {\"type\":\"response.output_text.delta\",\"delta\":\"hi\"}\n\n",
                ),
        )
        .mount(&server)
        .await;
    let kernel = Arc::new(Kernel::new());
    let mut p = provider(server.uri(), 100, Map::new());
    p.usage = fantastic_ai::usage::counter(&kernel, "cut");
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
        let p = provider(format!("{}/v1/responses", server.uri()), 64, Map::new());
        let e = match p.chat(&msgs(), None).await {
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

/// The provider's view for the page: the one every backend ships, told what this one needs.
#[test]
fn renderer_is_declared() {
    let source = fantastic_kernel::bundle::Handler::renderer(
        &crate::ResponsesBundle,
        &serde_json::Map::new(),
    )
    .expect("a renderer");
    assert!(
        source.contains("export function providerShape("),
        "{source}"
    );
    assert!(source
        .ends_with("export const mount = mountWith([\"endpoint\",\"model\",\"credentials\"]);\n"));
}

/// The model list stands beside `/responses`, read with the provider's key; an endpoint of
/// another form has none.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_models_verb_lists_the_servers_models() {
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};
    async fn models(kernel: &Arc<Kernel>, id: &AgentId) -> Value {
        let it = Item::new(id.clone(), json!({"type": "models"}));
        let mut out = fantastic_kernel::test_support::send_settled(kernel, vec![it]).await;
        out.remove(0).result
    }
    let srv = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(header("authorization", "Bearer k-1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "m-1"}]})))
        .mount(&srv)
        .await;
    let tmp = tempfile::TempDir::new().unwrap();
    let (kernel, id) = mk_kernel(&tmp, &format!("{}/v1/responses", srv.uri())).await;
    set_key(&kernel, &tmp, &id, "k-1").await;
    let r = models(&kernel, &id).await;
    assert_eq!(r["models"], json!(["m-1"]), "{r}");

    let tmp = tempfile::TempDir::new().unwrap();
    let (kernel, id) = mk_kernel(&tmp, &format!("{}/v1", srv.uri())).await;
    set_key(&kernel, &tmp, &id, "k-1").await;
    let r = models(&kernel, &id).await;
    assert!(
        r["error"]
            .as_str()
            .is_some_and(|e| e.contains("/responses")),
        "{r}"
    );
}
