//! vllm_backend — the wire it speaks, the passes it must not lose, and the
//! KV-cache session table it keeps per endpoint.
//!
//! Every behaviour here traces to a measured failure on a live vLLM (the
//! production deployment, Qwen3.8-27B-FP8, vLLM 0.27.1): a dropped thought
//! channel, a pass spent thinking with no answer, a stream that died without
//! saying so, a system message the template refused, and a cache that only pays
//! off while the live set stays under the server's KV ceiling.

use super::*;
use fantastic_ai::credentials::CredentialError;
use fantastic_kernel::{Agent, Item};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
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

fn sse(chunks: &[Value], done: bool) -> String {
    let mut lines: Vec<String> = chunks.iter().map(|c| format!("data: {c}")).collect();
    if done {
        lines.push("data: [DONE]".to_string());
    }
    lines.join("\n\n") + "\n\n"
}

fn delta(finish: Option<&str>, d: Value) -> Value {
    json!({"choices": [{"delta": d, "finish_reason": finish}]})
}

/// A mock vLLM under its OWN path prefix. The session tables are process-global
/// and keyed by endpoint; a port the OS reuses
/// across tests would otherwise hand one test another's live conversations.
async fn server_with(body: String, status: u16) -> (MockServer, String) {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(format!("/t{n}/v1/chat/completions")))
        .respond_with(ResponseTemplate::new(status).set_body_raw(body, "text/event-stream"))
        .mount(&server)
        .await;
    let endpoint = format!("{}/t{n}/v1", server.uri());
    (server, endpoint)
}

/// The reader of a record with no `credentials`: no key, no header.
struct NoKey;

#[async_trait]
impl KeySource for NoKey {
    async fn key(&self, _endpoint: &str) -> Result<Option<String>, CredentialError> {
        Ok(None)
    }
}

/// A reader handing out `keys` in pass, recording the endpoint each read was
/// for.
struct Keys {
    keys: Mutex<VecDeque<&'static str>>,
    asked: Mutex<Vec<String>>,
}

#[async_trait]
impl KeySource for Keys {
    async fn key(&self, endpoint: &str) -> Result<Option<String>, CredentialError> {
        self.asked.lock().unwrap().push(endpoint.to_string());
        Ok(self.keys.lock().unwrap().pop_front().map(str::to_string))
    }
}

fn provider(endpoint: &str) -> VllmProvider {
    provider_on(&Arc::new(Kernel::new()), endpoint)
}

/// A provider on `endpoint` whose tables, budgets and counts live on `kernel`.
fn provider_on(kernel: &Arc<Kernel>, endpoint: &str) -> VllmProvider {
    let sampling = sampling(&Map::new());
    VllmProvider {
        kernel: Arc::clone(kernel),
        agent_id: format!("agent@{endpoint}"),
        usage: fantastic_ai::usage::counter(kernel, &format!("agent@{endpoint}")),
        endpoint: endpoint.trim_end_matches('/').to_string(),
        model: "qwen3.8-27b".to_string(),
        key: Arc::new(NoKey),
        max_tokens: 8000,
        window: None,
        kv_slots: 7,
        kv_overflow: "evict".to_string(),
        dialect: "vllm".to_string(),
        kv_ttl: KV_TTL,
        sampling,
        budget: None,
        effort: None,
        connect_timeout: CONNECT_TIMEOUT,
        read_clock: READ_TIMEOUT,
        report: ReportCell::default(),
    }
}

fn hi() -> Vec<Value> {
    vec![json!({"role": "user", "content": "hi"})]
}

async fn drain(
    p: &VllmProvider,
    messages: &[Value],
    max_tokens: Option<i64>,
) -> Result<String, ProviderError> {
    let mut stream = p.chat(messages, max_tokens).await?;
    let mut out = String::new();
    while let Some(ev) = stream.next().await {
        match ev? {
            ProviderEvent::Token(t) => out.push_str(&t),
        }
    }
    Ok(out)
}

async fn bodies(server: &MockServer) -> Vec<Value> {
    server
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .map(|r| serde_json::from_slice(&r.body).expect("json body"))
        .collect()
}

// ─── the stream ─────────────────────────────────────────────────────────────

#[tokio::test]
async fn the_thought_channel_is_wrapped_once_not_dropped() {
    let think_open = fantastic_ai::grammar::Grammar::shipped().think_open();
    let think_close = fantastic_ai::grammar::Grammar::shipped().think_close();
    let body = sse(
        &[
            delta(None, json!({"reasoning_content": "let me "})),
            // the other spelling a version may use
            delta(None, json!({"reasoning": "think"})),
            delta(None, json!({"content": "answer"})),
            delta(Some("stop"), json!({})),
            // the usage-only chunk
            json!({"choices": [], "usage": {"prompt_tokens": 42}}),
        ],
        true,
    );
    let (_server, endpoint) = server_with(body, 200).await;
    let p = provider(&endpoint);
    let out = drain(&p, &hi(), None).await.expect("stream");
    assert_eq!(out, format!("{think_open}let me think{think_close}answer"));
    let r = p.report();
    assert_eq!(
        (r.stop_reason.as_deref(), r.prompt_tokens),
        (Some("stop"), Some(42))
    );
}

#[tokio::test]
async fn a_cut_main_pass_fails_naming_the_cut() {
    // the record's bound hit on a MAIN pass: it did not finish — never an answer
    let body = sse(
        &[
            delta(None, json!({"content": "half"})),
            delta(Some("length"), json!({})),
        ],
        true,
    );
    let (_server, endpoint) = server_with(body, 200).await;
    let p = provider(&endpoint);
    let e = drain(&p, &hi(), None)
        .await
        .expect_err("a cut main pass fails");
    assert!(e.message.contains("cut at max_tokens=8000"), "{e}");
    // the cut hands the text over: its error is marked for the reader to fill
    assert!(e.text.is_some());
    assert_eq!(p.report().stop_reason.as_deref(), Some("max_tokens"));
}

#[tokio::test]
async fn a_cut_bounded_side_call_is_its_answer() {
    // a fold summary passes its own bound: stopping there is what it asked for
    let body = sse(
        &[
            delta(None, json!({"content": "half"})),
            delta(Some("length"), json!({})),
        ],
        true,
    );
    let (_server, endpoint) = server_with(body, 200).await;
    let p = provider(&endpoint);
    assert_eq!(drain(&p, &hi(), Some(50)).await.expect("stream"), "half");
    assert_eq!(p.report().stop_reason.as_deref(), Some("max_tokens"));
}

#[tokio::test]
async fn a_stream_that_ends_without_finish_reason_is_an_error() {
    // vLLM died mid-answer: the text so far must never read as a completion
    let body = sse(&[delta(None, json!({"content": "partial"}))], false);
    let (_server, endpoint) = server_with(body, 200).await;
    let p = provider(&endpoint);
    let e = drain(&p, &hi(), None).await.expect_err("no finish");
    assert!(e.message.contains("without a finish_reason"), "{e}");
}

/// A raw HTTP server writing `pieces` as separate TCP writes, then closing.
/// Reads the whole request first so the close is clean.
async fn raw_server(pieces: Vec<Vec<u8>>) -> String {
    raw_server_with_head(
        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
        pieces,
        true,
    )
    .await
}

/// A chunked 200 head: the body is framed by hand with [`http_chunk`].
const CHUNKED_HEAD: &[u8] = b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\
    transfer-encoding: chunked\r\nconnection: close\r\n\r\n";

/// One HTTP/1.1 chunk: its size in hex, the payload, the CRLF.
fn http_chunk(payload: &str) -> Vec<u8> {
    format!("{:x}\r\n{payload}\r\n", payload.len()).into_bytes()
}

/// A raw HTTP server writing `head` then `pieces` as separate TCP writes. With
/// `then_close` the socket closes after them; without it the server goes silent.
async fn raw_server_with_head(
    head: &'static [u8],
    pieces: Vec<Vec<u8>>,
    then_close: bool,
) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut req = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let n = sock.read(&mut buf).await.unwrap();
            if n == 0 {
                break;
            }
            req.extend_from_slice(&buf[..n]);
            if let Some(h) = req.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&req[..h]).to_lowercase();
                let len = head
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length:"))
                    .and_then(|v| v.trim().parse::<usize>().ok())
                    .unwrap_or(0);
                if req.len() >= h + 4 + len {
                    break;
                }
            }
        }
        sock.write_all(head).await.unwrap();
        for p in pieces {
            sock.write_all(&p).await.unwrap();
            sock.flush().await.unwrap();
        }
        if then_close {
            sock.shutdown().await.ok();
        } else {
            tokio::time::sleep(Duration::from_secs(600)).await;
        }
    });
    format!("http://{addr}/v1")
}

fn long_reasoning(n: usize) -> Vec<Value> {
    (0..n)
        .map(|_| delta(None, json!({"reasoning_content": "t"})))
        .collect()
}

#[tokio::test]
async fn llama_final_chunk_with_timings() {
    // llama.cpp: the finish chunk has an empty delta plus timings and usage
    let body = sse(
        &[
            delta(None, json!({"content": "ok"})),
            json!({"choices": [{"delta": {}, "finish_reason": "stop"}],
                   "timings": {"predicted_n": 1},
                   "usage": {"prompt_tokens": 5, "completion_tokens": 1}}),
        ],
        true,
    );
    let (_server, endpoint) = server_with(body, 200).await;
    let p = provider(&endpoint);
    assert_eq!(drain(&p, &hi(), None).await.expect("stream"), "ok");
    assert_eq!(p.report().stop_reason.as_deref(), Some("stop"));
}

#[tokio::test]
async fn llama_usage_chunk_with_empty_choices_after_finish() {
    let body = sse(
        &[
            delta(None, json!({"content": "ok"})),
            delta(Some("stop"), json!({})),
            json!({"choices": [], "usage": {"prompt_tokens": 5, "completion_tokens": 1}}),
        ],
        true,
    );
    let (_server, endpoint) = server_with(body, 200).await;
    let p = provider(&endpoint);
    assert_eq!(drain(&p, &hi(), None).await.expect("stream"), "ok");
    assert_eq!(p.report().stop_reason.as_deref(), Some("stop"));
}

#[tokio::test]
async fn llama_long_reasoning_run() {
    let think_open = fantastic_ai::grammar::Grammar::shipped().think_open();
    let think_close = fantastic_ai::grammar::Grammar::shipped().think_close();
    let mut chunks = long_reasoning(12_000);
    chunks.push(delta(None, json!({"content": "done"})));
    chunks.push(delta(Some("stop"), json!({})));
    let (_server, endpoint) = server_with(sse(&chunks, true), 200).await;
    let p = provider(&endpoint);
    let out = drain(&p, &hi(), None).await.expect("stream");
    assert_eq!(
        out,
        format!("{think_open}{}{think_close}done", "t".repeat(12_000))
    );
    assert_eq!(p.report().stop_reason.as_deref(), Some("stop"));
}

#[tokio::test]
async fn llama_issue_208_synthetic_stream() {
    // the issue's shape: 8,892 one-token reasoning deltas, content, a finish
    // chunk with timings and usage, [DONE], delivered in uneven TCP writes
    let mut chunks = long_reasoning(8_892);
    chunks.push(delta(None, json!({"content": "answer"})));
    chunks.push(json!({"choices": [{"delta": {}, "finish_reason": "stop"}],
                       "timings": {"predicted_n": 8_893},
                       "usage": {"prompt_tokens": 120, "completion_tokens": 8_893}}));
    let bytes = sse(&chunks, true).into_bytes();
    let mut pieces = Vec::new();
    let (mut i, mut step) = (0usize, 1usize);
    while i < bytes.len() {
        let end = (i + step).min(bytes.len());
        pieces.push(bytes[i..end].to_vec());
        i = end;
        step = step * 7 % 997 + 1;
    }
    let endpoint = raw_server(pieces).await;
    let p = provider(&endpoint);
    let out = drain(&p, &hi(), None).await.expect("stream");
    assert!(out.ends_with("answer"), "{out}");
    assert_eq!(p.report().stop_reason.as_deref(), Some("stop"));
}

#[tokio::test]
async fn llama_large_and_split_chunks() {
    let bytes = sse(
        &[
            delta(None, json!({"content": "ab"})),
            delta(None, json!({"content": "cd"})),
            delta(Some("stop"), json!({})),
        ],
        true,
    )
    .into_bytes();
    // one event split across TCP writes mid-line
    let split = raw_server(vec![bytes[..15].to_vec(), bytes[15..].to_vec()]).await;
    let p = provider(&split);
    assert_eq!(drain(&p, &hi(), None).await.expect("split"), "abcd");
    // several events in one write
    let whole = raw_server(vec![bytes.clone()]).await;
    let p = provider(&whole);
    assert_eq!(drain(&p, &hi(), None).await.expect("whole"), "abcd");
}

#[tokio::test]
async fn llama_keepalive_comments() {
    let c1 = delta(None, json!({"content": "o"})).to_string();
    let c2 = delta(None, json!({"content": "k"})).to_string();
    let c3 = delta(Some("stop"), json!({})).to_string();
    let body =
        format!("data: {c1}\n\n: ping\n\ndata: {c2}\n\n: ping\n\ndata: {c3}\n\ndata: [DONE]\n\n");
    let (_server, endpoint) = server_with(body, 200).await;
    let p = provider(&endpoint);
    assert_eq!(drain(&p, &hi(), None).await.expect("stream"), "ok");
}

#[tokio::test]
async fn llama_clean_close_without_trailing_blank_line() {
    let c1 = delta(None, json!({"content": "ok"})).to_string();
    let c2 = delta(Some("stop"), json!({})).to_string();
    let body = format!("data: {c1}\n\ndata: {c2}\n\ndata: [DONE]");
    let (_server, endpoint) = server_with(body, 200).await;
    let p = provider(&endpoint);
    assert_eq!(drain(&p, &hi(), None).await.expect("stream"), "ok");
    assert_eq!(p.report().stop_reason.as_deref(), Some("stop"));
}

#[tokio::test]
async fn llama_crlf_line_endings() {
    let body = sse(
        &[
            delta(None, json!({"content": "ok"})),
            delta(Some("stop"), json!({})),
        ],
        true,
    )
    .replace('\n', "\r\n");
    let (_server, endpoint) = server_with(body, 200).await;
    let p = provider(&endpoint);
    assert_eq!(drain(&p, &hi(), None).await.expect("stream"), "ok");
}

#[tokio::test]
async fn a_stream_cut_before_finish_is_still_dropped() {
    // a truly cut body: no finish, no [DONE] — still the dropped error, transport
    let cut = format!("data: {}\n\n", delta(None, json!({"content": "partial"})));
    let endpoint = raw_server(vec![cut.into_bytes()]).await;
    let p = provider(&endpoint);
    let e = drain(&p, &hi(), None).await.expect_err("cut stream");
    assert!(e.message.contains("without a finish_reason"), "{e}");
    assert!(e.is_transient(), "{e}");
}

#[tokio::test]
async fn an_http_error_names_the_endpoint_and_the_body() {
    let (_server, endpoint) = server_with("{\"error\":\"bad effort\"}".to_string(), 400).await;
    let p = provider(&endpoint);
    let e = drain(&p, &hi(), None).await.expect_err("400");
    assert!(e.message.contains("answered HTTP 400: "), "{e}");
    assert!(e.message.contains("bad effort"), "{e}");
}

#[tokio::test]
async fn a_refused_connection_says_vllm_is_not_listening_yet() {
    // port 1: nothing listens — the host answers RST
    let p = provider("http://127.0.0.1:1/v1");
    let e = drain(&p, &hi(), None).await.expect_err("refused");
    assert!(e.message.contains("not listening yet"), "{e}");
}

#[tokio::test]
async fn a_stream_dropped_mid_answer_says_vllm_died() {
    // Headers, then half a chunk, then the socket closes — a vLLM that died
    // while streaming.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 4096];
        let _ = sock.read(&mut buf).await;
        let _ = sock
            .write_all(
                b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\
                  transfer-encoding: chunked\r\n\r\n20\r\ndata: {\"cho",
            )
            .await;
        let _ = sock.shutdown().await;
    });
    let p = provider(&format!("http://{addr}/v1"));
    let e = drain(&p, &hi(), None).await.expect_err("dropped");
    assert!(e.message.contains("died or restarted"), "{e}");
    // the underlying socket error is named, so a gym log can say what broke
    assert!(e.message.contains("(cause:"), "{e}");
}

#[tokio::test]
async fn a_body_error_after_finish_reason_is_a_normal_answer() {
    // vLLM said the answer was finished, then the tunnel closed the chunked body
    // without its terminating 0-chunk: the answer is complete, not a dropped stream
    let finished = format!(
        "data: {}\n\n",
        delta(Some("stop"), json!({"content": "answer"}))
    );
    let timings = format!(
        "data: {}\n\n",
        json!({"choices": [], "timings": {"predicted_n": 3}})
    );
    let endpoint = raw_server_with_head(
        CHUNKED_HEAD,
        vec![http_chunk(&finished), http_chunk(&timings)],
        true,
    )
    .await;
    let p = provider(&endpoint);
    assert_eq!(
        drain(&p, &hi(), None).await.expect("a complete answer"),
        "answer"
    );
    assert_eq!(p.report().stop_reason.as_deref(), Some("stop"));
}

#[tokio::test]
async fn a_main_pass_cut_still_fails_when_the_body_errors_after_length_finish() {
    // the same abrupt close after finish_reason `length`: the pass was cut at its
    // bound, so the cut error stands — the swallowed close must not turn it into an answer
    let cut = format!(
        "data: {}\n\n",
        delta(Some("length"), json!({"content": "half"}))
    );
    let endpoint = raw_server_with_head(CHUNKED_HEAD, vec![http_chunk(&cut)], true).await;
    let p = provider(&endpoint);
    let e = drain(&p, &hi(), None)
        .await
        .expect_err("a cut main pass fails");
    assert!(e.message.contains("cut at max_tokens=8000"), "{e}");
}

#[tokio::test]
async fn a_last_data_line_without_newline_is_decoded() {
    // the finish chunk arrives as the last bytes, with no newline, and the body
    // closes cleanly: the line is still decoded and the answer ends normally
    let last = format!(
        "data: {}",
        delta(Some("stop"), json!({"content": "answer"}))
    );
    let endpoint = raw_server(vec![last.into_bytes()]).await;
    let p = provider(&endpoint);
    assert_eq!(
        drain(&p, &hi(), None).await.expect("a complete answer"),
        "answer"
    );
}

/// A data line that is no JSON fails the pass, in mid-stream and as the last line of a
/// body that closes with no newline: the text before it is streamed, the line's own error
/// is the last event, and what the server sent after it is never read.
#[tokio::test]
async fn a_malformed_line_fails_the_pass_and_ends_the_stream() {
    let half = sse(&[delta(None, json!({"content": "half"}))], false);
    let rest = sse(&[delta(Some("stop"), json!({"content": " more"}))], true);
    for body in [
        format!("{half}data: {{\"choices\": [\n\n{rest}"),
        format!("{half}data: {{\"choices\": ["),
    ] {
        let (_server, endpoint) = server_with(body.clone(), 200).await;
        let p = provider(&endpoint);
        let mut stream = p
            .chat(&hi(), None)
            .await
            .map_err(|e| e.message)
            .expect("the server answered 200");
        let (mut text, mut errs) = (String::new(), Vec::new());
        while let Some(ev) = stream.next().await {
            match ev {
                Ok(ProviderEvent::Token(t)) => text.push_str(&t),
                Err(e) => errs.push(e),
            }
        }
        assert_eq!(text, "half", "{body}");
        assert_eq!(errs.len(), 1, "{body}: {errs:?}");
        assert_eq!(errs[0].kind, "JSONDecodeError", "{body}: {errs:?}");
        assert!(!errs[0].is_transient(), "{body}: {errs:?}");
    }
}

#[tokio::test]
async fn a_timeout_after_finish_is_still_a_stall() {
    // a finished answer followed by silence is still a stall on the read clock
    let finished = format!(
        "data: {}\n\n",
        delta(Some("stop"), json!({"content": "answer"}))
    );
    let ep = raw_server_with_head(
        b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\n",
        vec![finished.into_bytes()],
        false,
    )
    .await;
    let mut p = provider(&ep);
    p.read_clock = 0.2;
    let e = drain(&p, &hi(), None).await.expect_err("stalled");
    assert!(e.message.contains("stream_stalled"), "{e}");
    assert!(e.message.contains("sent no bytes for 0.2s"), "{e}");
}

#[test]
fn each_connection_failure_says_what_it_means() {
    let t = |connect, timeout| {
        classify(connect, timeout, "http://gpu:8000/v1", 5.0, 900.0, None).message
    };
    assert!(t(true, true).contains("within connect_timeout=5s — the instance is STOPPED"));
    assert!(t(true, false).contains("not listening yet"));
    assert!(t(false, true)
        .contains("http://gpu:8000/v1 sent no bytes for 900s; this pass is NOT complete"));
    assert!(t(false, true).contains("stream_stalled"));
    assert!(t(false, false).contains("died or restarted"));
}

#[test]
fn a_timeout_is_printed_with_the_g_format() {
    assert_eq!(py_g(5.0), "5");
    assert_eq!(py_g(900.0), "900");
    assert_eq!(py_g(2.5), "2.5");
    assert_eq!(py_g(0.25), "0.25");
}

// ─── the request ────────────────────────────────────────────────────────────

/// A cap that is the whole window sends no `max_tokens`: vLLM counts
/// prompt AND output against one window, so a pass capped at the window asks for
/// the rest of it — no `max_tokens`; a side call keeps its own bound; a cap below
/// the window is sent as set.
#[tokio::test]
async fn a_cap_that_is_the_whole_window_sends_no_max_tokens() {
    let (server, endpoint) = server_with(sse(&[delta(Some("stop"), json!({}))], true), 200).await;
    let mut p = provider(&endpoint);
    p.max_tokens = 262144;
    p.window = Some(262144);
    drain(&p, &hi(), None).await.expect("pass");
    drain(&p, &hi(), Some(2000)).await.expect("side call");
    let sent = bodies(&server).await;
    assert!(sent[0].get("max_tokens").is_none(), "{:?}", sent[0]);
    assert_eq!(sent[1]["max_tokens"], json!(2000));
    let (server2, endpoint2) = server_with(sse(&[delta(Some("stop"), json!({}))], true), 200).await;
    let mut q = provider(&endpoint2);
    q.window = Some(262144);
    drain(&q, &hi(), None).await.expect("pass");
    assert_eq!(bodies(&server2).await[0]["max_tokens"], json!(8000));
}

/// A cap the prompt leaves no room for sends no `max_tokens`: 64000 on
/// a 65536 window with a 1537-token prompt is refused by vLLM. The prompt's bound
/// plus the cap past the window asks for the rest of it; a prompt that leaves the
/// room keeps the cap.
#[tokio::test]
async fn a_cap_the_prompt_leaves_no_room_for_sends_no_max_tokens() {
    let (server, endpoint) = server_with(sse(&[delta(Some("stop"), json!({}))], true), 200).await;
    let mut p = provider(&endpoint);
    p.max_tokens = 64000;
    p.window = Some(65536);
    let big = vec![json!({"role": "user", "content": "x".repeat(6000)})];
    drain(&p, &big, None).await.expect("big");
    assert_eq!(
        prompt_bound(&big),
        4 + 6000 + fantastic_ai::context::MESSAGE_OVERHEAD
    );
    drain(&p, &hi(), None).await.expect("small");
    let sent = bodies(&server).await;
    assert!(sent[0].get("max_tokens").is_none(), "{:?}", sent[0]);
    assert_eq!(sent[1]["max_tokens"], json!(64000));
}

#[tokio::test]
async fn the_body_carries_no_default_sampling_and_only_what_the_record_set() {
    let (server, endpoint) = server_with(sse(&[delta(Some("stop"), json!({}))], true), 200).await;
    let mut p = provider(&endpoint);
    p.sampling.insert("seed".into(), json!(7));
    drain(&p, &hi(), None).await.expect("stream");
    let body = &bodies(&server).await[0];
    assert_eq!(body["model"], json!("qwen3.8-27b"));
    assert_eq!(body["max_tokens"], json!(8000));
    assert_eq!(body["stream"], json!(true));
    assert_eq!(body["stream_options"], json!({"include_usage": true}));
    // no sampling of our own: an unset knob is left to the server (the model card)
    for k in ["temperature", "top_p", "top_k", "reasoning_effort"] {
        assert!(body.get(k).is_none(), "{k} sent: {body:?}");
    }
    assert_eq!(body["seed"], json!(7));
    // never defaulted: a penalty is sent only when the record sets one
    assert!(body.get("presence_penalty").is_none());
    assert!(body.get("frequency_penalty").is_none());
}

#[tokio::test]
async fn every_system_message_becomes_one_at_index_0() {
    let msgs = vec![
        json!({"role": "system", "content": "A"}),
        json!({"role": "user", "content": "q"}),
        json!({"role": "system", "content": "B"}),
    ];
    assert_eq!(
        one_system_message(&msgs),
        vec![
            json!({"role": "system", "content": "A\n\nB"}),
            json!({"role": "user", "content": "q"}),
        ]
    );
    let (server, endpoint) = server_with(sse(&[delta(Some("stop"), json!({}))], true), 200).await;
    let p = provider(&endpoint);
    drain(&p, &msgs, None).await.expect("stream");
    let roles: Vec<Value> = bodies(&server).await[0]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["role"].clone())
        .collect();
    assert_eq!(roles, vec![json!("system"), json!("user")]);
}

#[tokio::test]
async fn a_budget_not_below_the_pass_halves_and_none_below_the_floor() {
    // a cap of 8192 on a pass the window bounds at 8000 could never fire
    let (server, endpoint) = server_with(sse(&[delta(Some("stop"), json!({}))], true), 200).await;
    let mut p = provider(&endpoint);
    p.budget = Some(8192);
    drain(&p, &hi(), None).await.expect("pass"); // max_tokens 8000 → min(8192, 4000)
    drain(&p, &hi(), Some(2000)).await.expect("fold"); // → min(8192, 1000)
    drain(&p, &hi(), Some(40)).await.expect("tiny"); // half is 20, under the floor → none
    let sent: Vec<Value> = bodies(&server)
        .await
        .iter()
        .map(|b| b["thinking_token_budget"].clone())
        .collect();
    assert_eq!(sent, vec![json!(4000), json!(1000), Value::Null]);
    let last = shared(&p.kernel)
        .last
        .lock()
        .unwrap()
        .get(&p.agent_id)
        .copied();
    assert_eq!(last, Some(None));
}

/// A pass with no thinking cap (#782) sends none: the backend adds no default of its own.
#[tokio::test]
async fn a_pass_with_no_budget_sends_none() {
    let (server, endpoint) = server_with(sse(&[delta(Some("stop"), json!({}))], true), 200).await;
    let p = provider(&endpoint);
    drain(&p, &hi(), None).await.expect("pass");
    let body = bodies(&server).await.remove(0);
    assert!(body.get("thinking_token_budget").is_none(), "{body}");
    assert!(
        p.enforces_thinking_budget(),
        "vLLM ends the thinking itself"
    );
}

#[tokio::test]
async fn the_passs_cap_rules_the_pass_and_halves_on_a_side_call() {
    // the proxy runs' 8000: a main pass sends it as set; a fold summary bounded
    // at 2000 gets 1000 instead of being refused; a tiny call gets none
    let (server, endpoint) = server_with(sse(&[delta(Some("stop"), json!({}))], true), 200).await;
    let mut p = provider(&endpoint);
    p.budget = Some(8000);
    p.max_tokens = 65536;
    drain(&p, &hi(), None).await.expect("pass");
    drain(&p, &hi(), Some(2000)).await.expect("fold");
    drain(&p, &hi(), Some(300)).await.expect("tiny");
    let sent: Vec<Value> = bodies(&server)
        .await
        .iter()
        .map(|b| b["thinking_token_budget"].clone())
        .collect();
    assert_eq!(sent, vec![json!(8000), json!(1000), Value::Null]);
}

/// THE EFFORT (#965) on vLLM, per call form (a pass, and a side call bounded by its own
/// `max_tokens`), on every dialect: each level lands as `reasoning_effort`, the
/// chat-template input, and `max` as its top, `high`; no effort sends none. `configure`
/// reads it from the pass's knobs.
#[test]
fn each_effort_lands_as_reasoning_effort() {
    for dialect in DIALECTS {
        for (e, wire) in [
            (Effort::Low, "low"),
            (Effort::Medium, "medium"),
            (Effort::High, "high"),
            (Effort::Max, "high"),
        ] {
            let mut p = provider("http://unused/v1");
            p.dialect = dialect.into();
            p.effort = Some(e);
            for side_call in [false, true] {
                let b = p.body(&hi(), 8000, side_call).expect("body");
                assert_eq!(
                    b["reasoning_effort"],
                    json!(wire),
                    "{dialect} {e:?} side={side_call}: {b}"
                );
            }
        }
        let mut p = provider("http://unused/v1");
        p.dialect = dialect.into();
        let b = p.body(&hi(), 8000, false).expect("body");
        assert!(
            b.get("reasoning_effort").is_none(),
            "{dialect}: no effort, none sent: {b}"
        );
    }
    let pass = obj(
        json!({"endpoint": "http://x/v1", "model": "m", "context_window": 32768, "kv_slots": 2,
                         "kv_overflow": "evict", "effort": "max"}),
    );
    let p = configure(
        &Arc::new(Kernel::new()),
        &AgentId::from("a"),
        &pass,
        Arc::new(NoKey),
        fantastic_ai::usage::Counter::default(),
    )
    .expect("configured");
    assert_eq!(p.effort, Some(Effort::Max));
}

#[test]
fn the_budget_goes_out_under_the_dialects_name() {
    // one explicit budget, three servers: each gets it under its own name
    let mut p = provider("http://unused/v1");
    p.budget = Some(4000);
    p.dialect = "vllm".into();
    let b = p.body(&hi(), 8000, false).expect("vllm body");
    assert_eq!(b["thinking_token_budget"], json!(4000));
    assert!(b.get("reasoning_budget_tokens").is_none());

    p.dialect = "strata".into();
    let b = p.body(&hi(), 8000, false).expect("strata body");
    assert_eq!(b["reasoning_budget_tokens"], json!(4000));
    assert!(b.get("thinking_token_budget").is_none());

    p.dialect = "llamacpp".into();
    let b = p.body(&hi(), 8000, false).expect("llamacpp body");
    assert!(b.get("thinking_token_budget").is_none());
    assert!(b.get("reasoning_budget_tokens").is_none());
}

/// What a write of `meta` to this bundle's record answers: the engine's refusal of a
/// field, else the bundle's own check on the merged record. `None`: taken.
pub(crate) fn at_the_write(
    meta: &Map<String, Value>,
    record: &Map<String, Value>,
) -> Option<String> {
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
fn validate_refuses_a_bad_dialect_and_the_harness_caps_a_llamacpp_pass() {
    let record = serde_json::Map::new();
    let meta = json!({"server_dialect": "bogus"});
    let msg = at_the_write(meta.as_object().unwrap(), &record).expect("refused");
    assert!(msg.contains("server_dialect"), "{msg}");

    let meta = json!({
        "endpoint": "http://x/v1",
        "memory_store_id": "mem_test",
        "kv_overflow": "evict",
        "server_dialect": "strata",
    });
    assert!(at_the_write(meta.as_object().unwrap(), &record).is_none());

    // the cap is the pass's (#782: half the chat's max_tokens): a llamacpp server takes none
    // per request, so the harness cuts the stream at it instead of the pass ignoring it
    let pass = obj(
        json!({"endpoint": "http://x/v1", "model": "m", "context_window": 32768, "kv_slots": 2,
                         "kv_overflow": "evict", "server_dialect": "llamacpp", "max_tokens": 8000}),
    );
    let p = configure(
        &Arc::new(Kernel::new()),
        &AgentId::from("a"),
        &pass,
        Arc::new(NoKey),
        fantastic_ai::usage::Counter::default(),
    )
    .expect("configured");
    assert_eq!(p.budget, Some(4000));
    assert!(!p.enforces_thinking_budget(), "the harness enforces it");
    for dialect in ["vllm", "strata"] {
        let mut on = pass.clone();
        on.insert("server_dialect".into(), json!(dialect));
        let p = configure(
            &Arc::new(Kernel::new()),
            &AgentId::from("a"),
            &on,
            Arc::new(NoKey),
            fantastic_ai::usage::Counter::default(),
        )
        .expect("configured");
        assert!(
            p.enforces_thinking_budget(),
            "{dialect} ends the thinking itself"
        );
    }
}

/// THE PASS'S KNOBS (#632): `configure` reads the sampling and the output budget from the
/// map `complete` builds — the provider's record with its own knobs — and a provider that
/// names no max_tokens gets the server's default (260000, never above the
/// window) and no thinking cap (#860).
#[test]
fn a_pass_takes_the_providers_knobs_and_leaves_the_rest_to_the_server() {
    let base = json!({"endpoint": "http://x/v1", "model": "m", "context_window": 32768, "kv_slots": 2, "kv_overflow": "evict"});
    let mut pass = obj(base.clone());
    pass.extend(obj(
        json!({"temperature": 0.9, "top_k": 5, "seed": 11, "max_tokens": 4096}),
    ));
    let p = configure(
        &Arc::new(Kernel::new()),
        &AgentId::from("a"),
        &pass,
        Arc::new(NoKey),
        fantastic_ai::usage::Counter::default(),
    )
    .expect("configured");
    assert_eq!(p.max_tokens, 4096);
    assert_eq!(
        (
            p.sampling["temperature"].clone(),
            p.sampling["top_k"].clone()
        ),
        (json!(0.9), json!(5))
    );
    assert!(
        p.sampling.get("top_p").is_none(),
        "an unset knob is not defaulted"
    );
    assert_eq!(p.sampling["seed"], json!(11), "a passthrough knob");
    assert_eq!(p.budget, Some(2048), "the cap, half the chat's max_tokens");
    let p = configure(
        &Arc::new(Kernel::new()),
        &AgentId::from("a"),
        &obj(base),
        Arc::new(NoKey),
        fantastic_ai::usage::Counter::default(),
    )
    .expect("configured");
    assert_eq!(
        (p.budget, p.max_tokens),
        (None, 32768),
        "no cap, 260000 bounded by the window"
    );
    assert!(
        p.sampling.get("temperature").is_none(),
        "no default temperature"
    );
}

// ─── the KV-cache session table ─────────────────────────────────────────────

#[test]
fn evict_rotates_the_least_recently_used_conversation_out() {
    let mut t = SessionTable::default();
    for (i, k) in ["a", "b", "c"].iter().enumerate() {
        #[allow(clippy::cast_precision_loss)]
        let now = i as f64;
        assert_eq!(t.admit(k, 3, "evict", 1800.0, now).unwrap(), None);
    }
    t.admit("a", 3, "evict", 1800.0, 10.0).unwrap(); // a used again: b is the idlest
    assert_eq!(
        t.admit("d", 3, "evict", 1800.0, 11.0).unwrap().as_deref(),
        Some("b")
    );
    assert_eq!(t.view()["conversations"], json!(["c", "a", "d"]));
    assert_eq!(t.view()["evicted"], json!(1));
}

#[test]
fn reject_refuses_the_newcomer_and_names_when_to_retry() {
    let mut t = SessionTable::default();
    t.admit("a", 1, "reject", 1800.0, 0.0).unwrap();
    let e = t.admit("b", 1, "reject", 1800.0, 100.0).unwrap_err();
    assert!(e.message.contains("retry in ~1700s"), "{e}");
    assert_eq!(e.kind, "KvSlotsFull");
    assert_eq!(t.view()["conversations"], json!(["a"]));
    assert_eq!(t.view()["rejected"], json!(1));
}

#[test]
fn an_idle_conversation_frees_its_slot_after_the_ttl() {
    let mut t = SessionTable::default();
    t.admit("a", 1, "reject", 60.0, 0.0).unwrap();
    assert_eq!(t.admit("b", 1, "reject", 60.0, 61.0).unwrap(), None);
    assert_eq!(t.view()["conversations"], json!(["b"]));
}

#[tokio::test]
async fn the_table_is_shared_per_endpoint_across_agents() {
    // two agents on ONE endpoint share the count; a second endpoint does not
    let ok = sse(&[delta(Some("stop"), json!({}))], true);
    let (_one, shared) = server_with(ok.clone(), 200).await;
    let (_two, elsewhere) = server_with(ok, 200).await;
    let kernel = Arc::new(Kernel::new());
    let mut p1 = provider_on(&kernel, &shared);
    let mut p2 = provider_on(&kernel, &shared);
    let mut other = provider_on(&kernel, &elsewhere);
    for p in [&mut p1, &mut p2, &mut other] {
        p.kv_slots = 1;
        p.kv_overflow = "reject".to_string();
    }
    let first = vec![json!({"role": "user", "content": "first"})];
    let second = vec![json!({"role": "user", "content": "second"})];
    drain(&p1, &first, None).await.expect("admitted");
    let e = drain(&p2, &second, None).await.expect_err("full");
    assert_eq!(e.kind, "KvSlotsFull");
    drain(&other, &second, None)
        .await
        .expect("another endpoint");
    // the SAME conversation on the full endpoint is already live: admitted
    drain(&p2, &first, None).await.expect("same conversation");
}

#[tokio::test]
async fn side_calls_take_no_kv_slot() {
    // folds on a one-slot reject endpoint must not fill the table (#184)
    let ok = sse(&[delta(Some("stop"), json!({}))], true);
    let (_server, endpoint) = server_with(ok, 200).await;
    let mut p = provider(&endpoint);
    p.kv_slots = 1;
    p.kv_overflow = "reject".to_string();
    for i in 0..3 {
        let fold = vec![json!({"role": "user", "content": format!("summarize part {i}")})];
        drain(&p, &fold, Some(64))
            .await
            .expect("a side call is never refused");
    }
    let message = vec![json!({"role": "user", "content": "the conversation"})];
    drain(&p, &message, None)
        .await
        .expect("the one slot is still free");
    let live = with_table(&p.kernel, &endpoint, |t| t.view());
    assert_eq!(
        live["conversations"].as_array().map(Vec::len),
        Some(1),
        "{live:?}"
    );
}

#[test]
fn a_conversation_is_its_prefix() {
    let base = vec![
        json!({"role": "system", "content": "S"}),
        json!({"role": "user", "content": "U"}),
    ];
    let mut grown = base.clone();
    grown.push(json!({"role": "assistant", "content": "A"}));
    grown.push(json!({"role": "user", "content": "U2"}));
    assert_eq!(conversation_key(&base), conversation_key(&grown)); // append-only: same
    let rewritten = vec![json!({"role": "system", "content": "S2"}), base[1].clone()];
    assert_ne!(conversation_key(&rewritten), conversation_key(&base));
    // sha256("S\x00U").hexdigest()[:16]
    assert_eq!(conversation_key(&base).len(), 16);
}

// ─── the write ──────────────────────────────────────────────────────────────

fn obj(v: Value) -> Map<String, Value> {
    v.as_object().cloned().unwrap_or_default()
}

#[test]
fn a_write_the_backend_cannot_honour_is_refused() {
    let cases = [
        (json!({"kv_overflow": "drop"}), json!({}), "kv_overflow"),
        (json!({"kv_slots": 0}), json!({}), "kv_slots"),
        (json!({"context_window": true}), json!({}), "context_window"),
        (json!({"kv_ttl": -1}), json!({}), "kv_ttl"),
    ];
    for (meta, record, fragment) in cases {
        let why = at_the_write(&obj(meta.clone()), &obj(record)).unwrap_or_default();
        assert!(why.contains(fragment), "{meta}: {why}");
    }
}

#[test]
fn a_record_missing_required_fields_is_refused_at_create_naming_one() {
    // what a model spawning a sub-AI wrote (E37): the fields it could see
    let meta = json!({
        "endpoint": "http://vllm.test/v1",
        "model": "qwen3.8-27b",
        "context_window": 65536,
    });
    let refused = fantastic_kernel::verbs::check_record(
        "create_agent",
        NAME,
        &obj(meta.clone()),
        &fantastic_kernel::declared::record::RECORD,
        &RECORD,
    )
    .expect_err("refused");
    assert_eq!(refused["reason"], json!("missing_arg"), "{refused}");
    assert_eq!(refused["arg"], json!("kv_overflow"), "{refused}");
    // an update to a complete record is judged on the MERGED state
    let mut full = obj(meta);
    full.insert("kv_overflow".into(), json!("evict"));
    full.insert("memory_store_id".into(), json!("memory"));
    assert_eq!(at_the_write(&obj(json!({"kv_slots": 3})), &full), None);
}

#[test]
fn a_consistent_write_passes() {
    let meta = json!({
        "endpoint": "http://vllm.test/v1",
        "model": "qwen3.8-27b",
        "context_window": 262144,
        "kv_slots": 6,
        "kv_overflow": "evict",
        "server_dialect": "strata",
        "memory_store_id": "memory",
    });
    assert_eq!(validate(&obj(meta), &Map::new()), None);
}

// ─── through the kernel ─────────────────────────────────────────────────────

fn unique_id(tmp: &TempDir) -> String {
    format!(
        "v_{}",
        tmp.path()
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default()
            .replace('.', "_")
    )
}

async fn mk_kernel(tmp: &TempDir) -> Arc<Kernel> {
    let mut kernel = Kernel::new();

    kernel.bundles.register(
        fantastic_ai_core::chat_bundle::HANDLER_MODULE,
        fantastic_ai_core::chat_bundle::AiChatBundle,
    );
    kernel.bundles.register(HANDLER_MODULE, VllmBundle);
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
    kernel
}

async fn create(kernel: &Arc<Kernel>, meta: Value) -> Value {
    let mut payload = json!({
        "type": "create_agent",
        "parent_id": "kernel",
        "handler_module": HANDLER_MODULE,
    });
    for (k, v) in obj(meta) {
        payload[k] = v;
    }
    fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(AgentId::from("kernel_state"), payload)],
    )
    .await
    .remove(0)
    .result
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_kernel_refuses_a_bad_record_at_the_write() {
    let tmp = TempDir::new().unwrap();
    let kernel = mk_kernel(&tmp).await;
    let r = create(&kernel, json!({"id": unique_id(&tmp), "kv_slots": 4})).await;
    // the record is checked by its own bundle's declaration first (no endpoint here)
    assert_eq!(r["reason"], json!("missing_arg"), "{r}");
    assert_eq!(r["arg"], json!("endpoint"), "{r}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reflect_shows_the_effective_posture_and_the_shared_table() {
    let tmp = TempDir::new().unwrap();
    let kernel = mk_kernel(&tmp).await;
    let id = unique_id(&tmp);
    // an endpoint no other test names, so the shared table starts empty
    let endpoint = format!("http://{id}.test/v1");
    let r = create(
        &kernel,
        json!({
            "id": id, "endpoint": endpoint, "model": "qwen3.8-27b",
            "kv_slots": 7, "kv_overflow": "evict", "memory_store_id": "memory",
            "context_window": 262144,
        }),
    )
    .await;
    assert_eq!(r["id"], json!(id), "{r}");
    let out = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from(id.as_str()),
            json!({"type": "reflect"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(out["sentence"], json!(MAN));
    // WHERE its key is read: absent here, shown as null (a pointer, never a secret).
    assert_eq!(out.get("credentials"), Some(&Value::Null), "{out}");
    assert_eq!(out["last_thinking_budget"], Value::Null);
    assert_eq!(out["connect_timeout"], json!(5.0));
    assert_eq!(out["read_timeout"], json!(900.0));
    assert_eq!(
        out["kv"],
        json!({
            "slots": 7, "overflow": "evict", "ttl": 1800.0,
            "live": 0, "conversations": [], "evicted": 0, "rejected": 0,
        }),
        "{out}"
    );
}

// ─── the key (an HTTPS door in front of the GPU) ────────────────────────────

/// No `credentials`: NO header at all (a keyless local vLLM); with them: Bearer,
/// read before EACH request — a rotated key is used by the next one, and the
/// reader is told the endpoint it is for (the store pins its host).
#[tokio::test]
async fn the_key_rides_as_a_bearer_header_only_when_set() {
    let ok = sse(&[delta(Some("stop"), json!({"content": "ok"}))], true);
    let (s1, ep1) = server_with(ok.clone(), 200).await;
    assert_eq!(drain(&provider(&ep1), &hi(), None).await.unwrap(), "ok");
    let (s2, ep2) = server_with(ok.clone(), 200).await;
    let keys = Arc::new(Keys {
        keys: Mutex::new(VecDeque::from(["k-123", "k-rotated"])),
        asked: Mutex::new(Vec::new()),
    });
    let mut p = provider(&ep2);
    p.key = Arc::clone(&keys) as Arc<dyn KeySource>;
    assert_eq!(drain(&p, &hi(), None).await.unwrap(), "ok");
    assert_eq!(
        drain(&p, &[json!({"role": "user", "content": "again"})], None)
            .await
            .unwrap(),
        "ok"
    );
    assert_eq!(*keys.asked.lock().unwrap(), vec![ep2.clone(), ep2.clone()]);
    let auth = |reqs: Vec<wiremock::Request>| {
        reqs.iter()
            .map(|r| {
                r.headers
                    .get("authorization")
                    .map(|v| v.to_str().unwrap().to_string())
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(auth(s1.received_requests().await.unwrap()), vec![None]);
    assert_eq!(
        auth(s2.received_requests().await.unwrap()),
        vec![
            Some("Bearer k-123".to_string()),
            Some("Bearer k-rotated".to_string())
        ]
    );
}

#[tokio::test]
async fn a_refused_key_says_to_name_credentials() {
    let (_s, ep) = server_with("unauthorized".to_string(), 401).await;
    let err = drain(&provider(&ep), &hi(), None).await.unwrap_err();
    assert!(
        err.message.contains("HTTP 401") && err.message.contains("`credentials`"),
        "{}",
        err.message
    );
    assert_eq!(
        err.message,
        format!(
            "vllm_backend: {} answered HTTP 401 — the door wants a key: name it in \
             `credentials` (its `store` and `ref`): unauthorized",
            ep.trim_end_matches('/')
        )
    );
}

/// #970: an optional `prices` of Anthropic's shape; a bad entry is refused at the write.
#[test]
fn the_record_takes_optional_prices_of_anthropics_shape() {
    let declared = fantastic_kernel::verbs::record_fields(&RECORD);
    let f = declared["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"] == "prices")
        .cloned()
        .expect("prices is declared");
    assert_eq!(f["required"], json!(false));
    let check = |prices: Value| {
        let m = json!({"endpoint": "http://x.test/v1", "kv_overflow": "evict", "memory_store_id": "memory", "prices": prices});
        fantastic_kernel::verbs::check_record(
            "update_agent",
            NAME,
            m.as_object().unwrap(),
            &fantastic_kernel::declared::record::RECORD,
            &RECORD,
        )
        .err()
        .map(|r| fantastic_kernel::refusal::error_text(&r).unwrap_or_default())
    };
    assert_eq!(
        check(json!({"m": {"input": 0.2, "output": 1.0, "cache_read": 0.02}})),
        None
    );
    assert!(check(json!({"m": {"input": 0.2}})).is_some_and(|e| e.contains("prices.m.output")));
    assert!(check(json!({"m": {"input": "x", "output": 1.0}}))
        .is_some_and(|e| e.contains("prices.m.input")));
}

#[test]
fn the_record_takes_optional_credentials() {
    let declared = fantastic_kernel::verbs::record_fields(&RECORD);
    let f = declared["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"] == "credentials")
        .cloned()
        .unwrap();
    assert_eq!(f["required"], json!(false));
    assert!(declared["fields"]
        .as_array()
        .unwrap()
        .iter()
        .all(|f| f["name"] != "key_var"));
}

// ─── PINS ───────────────────────────────────────────────────────────────────

/// The unknown-type reply, as TEXT — a bare `{error}`; key order is wire.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unknown_type_wire_shape_is_byte_exact() {
    let tmp = TempDir::new().unwrap();
    let kernel = mk_kernel(&tmp).await;
    let id = unique_id(&tmp);
    let r = create(
        &kernel,
        json!({"id": id, "endpoint": format!("http://{id}.test/v1"), "model": "m",
               "kv_slots": 2, "kv_overflow": "evict",
               "memory_store_id": "memory", "context_window": 262144}),
    )
    .await;
    assert_eq!(r["id"], json!(id), "{r}");
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from(id.as_str()),
            json!({"type": "frob"}),
        )],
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

/// The per-agent `last_thinking_budget` is THIS agent's (a sibling of the same
/// kind reads null), and `on_delete` frees it: an agent re-created under the
/// same id starts with none.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_last_budget_is_per_agent_and_freed_on_delete() {
    let (_server, endpoint) = server_with(
        sse(
            &[delta(
                Some("stop"),
                json!({"content": "ok"}),
            )],
            true,
        ),
        200,
    )
    .await;
    let tmp = TempDir::new().unwrap();
    let kernel = mk_kernel(&tmp).await;
    let id = unique_id(&tmp);
    let sib = format!("{id}_sib");
    let memory = fantastic_ram_store::test_support::memory_meta(
        &kernel,
        &id,
        json!({"cli": {"call": ["*"]}}),
    )
    .await;
    let mut meta = json!({"id": id, "endpoint": endpoint, "model": "m",
                          "kv_slots": 4, "kv_overflow": "evict", "context_window": 262144});
    for (k, v) in memory {
        meta[k] = v;
    }
    let r = create(&kernel, meta.clone()).await;
    assert_eq!(r["id"], json!(id), "{r}");
    let r = create(
        &kernel,
        json!({"id": sib, "endpoint": endpoint, "model": "m",
               "kv_slots": 4, "kv_overflow": "evict", "memory_store_id": "memory",
               "context_window": 262144}),
    )
    .await;
    assert_eq!(r["id"], json!(sib), "{r}");
    let last = |who: String| {
        let kernel = Arc::clone(&kernel);
        async move {
            fantastic_kernel::test_support::send_settled(
                &kernel,
                vec![Item::new(
                    AgentId::from(who.as_str()),
                    json!({"type": "reflect"}),
                )],
            )
            .await
            .remove(0)
            .result["last_thinking_budget"]
                .clone()
        }
    };
    let chat = pair_chat(&kernel, &AgentId::from(id.as_str())).await;
    // the provider names max_tokens (#632), so its pass carries a cap: half of it (#860)
    let set = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "update_agent", "id": id.as_str(), "max_tokens": 16384}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert!(set.get("error").is_none(), "{set}");
    let out = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            chat.clone(),
            json!({"type": "send", "text": "hi", "client_id": "t"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(out["accepted"], json!(true), "{out}");
    assert!(fantastic_ai::state::settle(&kernel, std::time::Duration::from_secs(20)).await);
    let rows = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(chat, json!({"type": "rows"}))],
    )
    .await
    .remove(0)
    .result;
    let answer = rows["rows"]
        .as_array()
        .and_then(|rs| rs.iter().rev().find(|r| r["role"] == "assistant"))
        .and_then(|r| r["content"].as_str())
        .unwrap_or_default()
        .to_string();
    assert_eq!(answer, "ok", "{rows}");
    // Let the chain settle, or a pass that lands after the delete below records a
    // budget for the re-created id.
    let mut quiet = 0;
    for _ in 0..500 {
        let st = fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(
                pair_chat(&kernel, &AgentId::from(id.as_str())).await,
                json!({"type": "status"}),
            )],
        )
        .await
        .remove(0)
        .result;
        quiet = if st["generating"] == json!(false) && st["current"].is_null() {
            quiet + 1
        } else {
            0
        };
        if quiet >= 5 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(quiet >= 5, "the chain never settled");
    let mine = last(id.clone()).await;
    assert_eq!(mine, json!(8192), "the pass recorded what it sent");
    assert_eq!(
        last(sib.clone()).await,
        Value::Null,
        "a sibling shares nothing"
    );
    let gone = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "delete_agent", "id": id}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert!(gone.get("error").is_none(), "{gone}");
    let r = create(&kernel, meta).await;
    assert_eq!(r["id"], json!(id), "{r}");
    assert_eq!(last(id.clone()).await, Value::Null, "freed on delete");
}

/// A server that sends its headers and one fragment of a line, then goes silent.
async fn quiet_server(headers_only: bool) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 4096];
        let _ = sock.read(&mut buf).await;
        if headers_only {
            // the stall before any answer: no bytes at all
            tokio::time::sleep(Duration::from_secs(600)).await;
            return;
        }
        let _ = sock
            .write_all(
                b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\
                  transfer-encoding: chunked\r\n\r\n20\r\ndata: {\"cho",
            )
            .await;
        tokio::time::sleep(Duration::from_secs(600)).await;
    });
    format!("http://{addr}/v1")
}

/// A stream that goes quiet fails after the record's `stream_idle_seconds`, naming
/// the stall, the seconds and the endpoint (#177).
#[tokio::test]
async fn a_stream_that_goes_quiet_stalls_on_the_read_clock() {
    let ep = quiet_server(false).await;
    let mut p = provider(&ep);
    p.read_clock = 0.2;
    let e = drain(&p, &hi(), None).await.expect_err("stalled");
    assert!(e.message.contains("stream_stalled"), "{e}");
    assert!(e.message.contains("sent no bytes for 0.2s"), "{e}");
    assert!(e.message.contains(&ep), "{e}");
}

/// Headers that never come are the same stall (#177).
#[tokio::test]
async fn a_server_that_never_answers_stalls_on_the_read_clock() {
    let ep = quiet_server(true).await;
    let mut p = provider(&ep);
    p.read_clock = 0.2;
    let e = drain(&p, &hi(), None).await.expect_err("stalled");
    assert!(e.message.contains("stream_stalled"), "{e}");
    assert!(e.message.contains("sent no bytes for 0.2s"), "{e}");
}

/// `stream_idle_seconds` is a positive number of seconds, refused at the write
/// otherwise; a record without it keeps its `read_timeout` as the read clock (#177).
#[test]
fn stream_idle_seconds_is_validated_and_read_clock_defaults_to_read_timeout() {
    let meta = |v: Value| {
        let mut m = Map::new();
        m.insert("stream_idle_seconds".to_string(), v);
        m
    };
    for bad in [json!(0), json!(-1), json!("soon"), json!(true)] {
        let msg = at_the_write(&meta(bad.clone()), &Map::new())
            .unwrap_or_else(|| panic!("{bad} is refused"));
        assert!(msg.contains("stream_idle_seconds"), "{msg}");
    }
    assert_eq!(read_clock_of(&Map::new(), 900.0), 900.0);
    assert_eq!(read_clock_of(&meta(json!(2.5)), 900.0), 2.5);
}

// ─── usage (#192) ───────────────────────────────────────────────────────────

#[test]
fn the_final_usage_chunk_adds_its_tokens_to_the_answered_request() {
    let kernel = Kernel::new();
    let usage = fantastic_ai::usage::counter(&kernel, "u1");
    usage.request();
    let mut st = SseState::new(
        ReportCell::default(),
        usage,
        "http://u.test/v1".into(),
        (5.0, 60.0),
        None,
    );
    let mut out = VecDeque::new();
    let chunk = r#"data: {"choices":[],"usage":{"prompt_tokens":120,"completion_tokens":30}}"#;
    assert!(!st.decode_line(chunk, &mut out).expect("decoded"));
    assert!(!st
        .decode_line(
            r#"data: {"choices":[{"delta":{"content":"hi"}}]}"#,
            &mut out
        )
        .expect("decoded"));
    let n = fantastic_ai::usage::now(&kernel, "u1", NAME);
    assert_eq!(
        (
            n["requests"].clone(),
            n["input_tokens"].clone(),
            n["prompt_tokens"].clone(),
            n["output_tokens"].clone()
        ),
        (json!(1), json!(120), json!(120), json!(30)),
        "{n}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_usage_verb_shows_the_counts_reset_zeroes_them_and_delete_drops_them() {
    let tmp = TempDir::new().unwrap();
    let kernel = mk_kernel(&tmp).await;
    let id = unique_id(&tmp);
    let r = create(
        &kernel,
        json!({
            "id": id, "endpoint": format!("http://{id}.test/v1"), "model": "qwen3.8-27b",
            "kv_slots": 2, "kv_overflow": "evict",
            "memory_store_id": "memory", "context_window": 262144,
        }),
    )
    .await;
    assert_eq!(r["id"], json!(id), "{r}");
    // no loader runs here: the agent's directory, which its usage file is written in, is made here
    std::fs::create_dir_all(tmp.path().join(".fantastic/agents").join(&id)).unwrap();
    let counts = fantastic_ai::usage::counter(&kernel, &id);
    counts.request();
    counts.add(250, 30);
    counts.request();
    counts.add(250, 40);
    let ask = |payload: Value| {
        let kernel = Arc::clone(&kernel);
        let id = id.clone();
        async move {
            fantastic_kernel::test_support::send_settled(
                &kernel,
                vec![Item::new(AgentId::from(id.as_str()), payload)],
            )
            .await
            .remove(0)
            .result
        }
    };
    let want = ask(json!({"type": "usage"})).await;
    assert_eq!(
        (
            want["requests"].clone(),
            want["prompt_tokens"].clone(),
            want["output_tokens"].clone()
        ),
        (json!(2), json!(500), json!(70)),
        "{want}"
    );
    assert_eq!(
        want["by_model"]["qwen3.8-27b"]["requests"],
        json!(2),
        "the record's model: {want}"
    );
    assert_eq!(ask(json!({"type": "reflect"})).await["usage"], want);
    assert_eq!(ask(json!({"type": "usage", "reset": true})).await, want);
    assert_eq!(ask(json!({"type": "usage"})).await["requests"], json!(0));
    let bad = ask(json!({"type": "usage", "reset": "yes"})).await;
    assert_eq!(bad["arg"], json!("reset"), "{bad}");
    counts.request();
    counts.add(9, 9);
    let gone = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "delete_agent", "id": id}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(gone["deleted"], json!(true), "{gone}");
    assert_eq!(
        fantastic_ai::usage::now(&kernel, &id, NAME)["requests"],
        json!(0)
    );
}

/// Bedrock's OpenAI wire splits the prompt in `prompt_tokens_details`: the cache write and
/// the cache read count beside the prompt.
#[test]
fn the_usage_chunks_cache_split_counts_its_writes_and_reads() {
    let kernel = Kernel::new();
    let usage = fantastic_ai::usage::counter(&kernel, "u1");
    usage.request();
    let mut st = SseState::new(
        ReportCell::default(),
        usage,
        "http://u.test/v1".into(),
        (5.0, 60.0),
        None,
    );
    let mut out = VecDeque::new();
    let first = r#"data: {"choices":[],"usage":{"prompt_tokens":5323,"completion_tokens":45,"prompt_tokens_details":{"cache_write_tokens":5319,"cached_tokens":0}}}"#;
    let second = r#"data: {"choices":[],"usage":{"prompt_tokens":5323,"completion_tokens":52,"prompt_tokens_details":{"cache_write_tokens":0,"cached_tokens":5319}}}"#;
    assert!(!st.decode_line(first, &mut out).expect("decoded"));
    assert!(!st.decode_line(second, &mut out).expect("decoded"));
    let n = fantastic_ai::usage::now(&kernel, "u1", NAME);
    let [k_in, k_write, k_read, k_out] = fantastic_ai::USAGE_KEYS;
    assert_eq!(
        (
            n["requests"].clone(),
            n["prompt_tokens"].clone(),
            n[k_in].clone(),
            n[k_write].clone(),
            n[k_read].clone(),
            n[k_out].clone()
        ),
        (
            json!(1),
            json!(10646),
            json!(8),
            json!(5319),
            json!(5319),
            json!(97)
        ),
        "{n}"
    );
}

/// #1201: the cache split of the usage chunk reaches the pass report, and the clear drops it.
#[test]
fn the_usage_chunks_cache_split_reaches_the_report() {
    let report = ReportCell::default();
    let mut st = SseState::new(
        Arc::clone(&report),
        fantastic_ai::usage::Counter::default(),
        "http://u.test/v1".into(),
        (5.0, 60.0),
        None,
    );
    let mut out = VecDeque::new();
    let chunk = r#"data: {"choices":[],"usage":{"prompt_tokens":100,"completion_tokens":5,"prompt_tokens_details":{"cached_tokens":70,"cache_write_tokens":20}}}"#;
    assert!(!st.decode_line(chunk, &mut out).expect("decoded"));
    let r = report.lock().unwrap().clone();
    assert_eq!((r.cache_read, r.cache_write), (Some(70), Some(20)));
}

/// The split is priced at the record's cache prices; a record with no cache prices prices
/// every prompt token at the input price, as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_cache_split_is_priced_at_the_records_cache_prices() {
    let tmp = TempDir::new().unwrap();
    let kernel = mk_kernel(&tmp).await;
    let mk = |id: String, prices: Value| {
        let kernel = Arc::clone(&kernel);
        async move {
            let rec = json!({
                "id": id, "endpoint": format!("http://{id}.test/v1"), "model": "global.amazon.ergo-1.0",
                "kv_slots": 2, "kv_overflow": "evict",
                "memory_store_id": "memory", "context_window": 262144, "prices": prices,
            });
            let r = create(&kernel, rec).await;
            assert_eq!(r["id"], json!(id), "{r}");
            // 1e6 prompt: 2e5 uncached, 3e5 written, 5e5 read; 1e5 output
            fantastic_ai::usage::counter(&kernel, &id).add_openai(&json!({
                "prompt_tokens": 1_000_000, "completion_tokens": 100_000,
                "prompt_tokens_details": {"cache_write_tokens": 300_000, "cached_tokens": 500_000},
            }));
            fantastic_kernel::test_support::send_settled(
                &kernel,
                vec![Item::new(
                    AgentId::from(id.as_str()),
                    json!({"type": "usage"}),
                )],
            )
            .await
            .remove(0)
            .result
        }
    };
    let base = unique_id(&tmp);
    let cached = mk(
        format!("{base}_c"),
        json!({"global.amazon.ergo-1.0": {"input": 1.0, "output": 3.0, "cache_read": 0.03, "cache_write_5m": 1.25}}),
    )
    .await;
    // by hand, per million: 0.2 * 1.0 + 0.3 * 1.25 + 0.5 * 0.03 + 0.1 * 3.0
    let near = |k: &str, want: f64| {
        assert!(
            (cached[k].as_f64().unwrap() - want).abs() < 1e-9,
            "{k}: {cached}"
        )
    };
    near("uncached_usd", 0.2);
    near("cache_write_usd", 0.375);
    near("cache_read_usd", 0.015);
    near("output_usd", 0.3);
    near("cost_usd", 0.89);
    let flat = mk(
        format!("{base}_f"),
        json!({"global.amazon.ergo-1.0": {"input": 1.0, "output": 3.0}}),
    )
    .await;
    // every prompt token at the input price: 1.0 + 0.3
    assert!(
        (flat["cost_usd"].as_f64().unwrap() - 1.3).abs() < 1e-9,
        "{flat}"
    );
    assert_eq!(flat["cache_read_tokens"], json!(500_000), "{flat}");
}

/// #970: the record's `prices` price the usage reply for its model; no entry for the
/// model, or no `prices` at all, is unpriced, never $0.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_usage_reply_is_priced_from_the_records_prices_and_never_zero_unpriced() {
    let tmp = TempDir::new().unwrap();
    let kernel = mk_kernel(&tmp).await;
    let mk = |id: String, prices: Value| {
        let kernel = Arc::clone(&kernel);
        async move {
            let mut rec = json!({
                "id": id, "endpoint": format!("http://{id}.test/v1"), "model": "qwen3.8-27b",
                "kv_slots": 2, "kv_overflow": "evict",
                "memory_store_id": "memory", "context_window": 262144,
            });
            if !prices.is_null() {
                rec["prices"] = prices;
            }
            let r = create(&kernel, rec).await;
            assert_eq!(r["id"], json!(id), "{r}");
            let counts = fantastic_ai::usage::counter(&kernel, &id);
            for _ in 0..2 {
                counts.request();
                counts.add(500_000, 100_000);
            }
            fantastic_kernel::test_support::send_settled(
                &kernel,
                vec![Item::new(
                    AgentId::from(id.as_str()),
                    json!({"type": "usage"}),
                )],
            )
            .await
            .remove(0)
            .result
        }
    };
    let base = unique_id(&tmp);
    // a dated form of the served id takes the undated entry
    let priced = mk(
        format!("{base}_p"),
        json!({"qwen3.8": {"input": 0.5, "output": 2.0}, "qwen3.8-27b": {"input": 0.2, "output": 1.0}}),
    )
    .await;
    // by hand: 1e6 * 0.2 + 2e5 * 1.0, per million
    assert!(
        (priced["cost_usd"].as_f64().unwrap() - 0.4).abs() < 1e-12,
        "{priced}"
    );
    assert!(
        (priced["uncached_usd"].as_f64().unwrap() - 0.2).abs() < 1e-12,
        "{priced}"
    );
    assert!(
        (priced["output_usd"].as_f64().unwrap() - 0.2).abs() < 1e-12,
        "{priced}"
    );
    assert_eq!(priced["cache_read_usd"], json!(0.0), "{priced}");
    // prices for other models only: this one is named unpriced
    let other = mk(
        format!("{base}_o"),
        json!({"llama-9": {"input": 1.0, "output": 1.0}}),
    )
    .await;
    assert!(other.get("cost_usd").is_none(), "{other}");
    assert_eq!(other["unpriced_models"], json!(["qwen3.8-27b"]), "{other}");
    // no prices at all: no cost, never 0
    let none = mk(format!("{base}_n"), Value::Null).await;
    assert_eq!(
        (
            none["requests"].clone(),
            none["prompt_tokens"].clone(),
            none["output_tokens"].clone()
        ),
        (json!(2), json!(1_000_000), json!(200_000)),
        "{none}"
    );
    assert!(
        none.get("cost_usd").is_none() && none["by_model"]["qwen3.8-27b"].get("unpriced").is_none(),
        "{none}"
    );
}

// ─── transport: the LINK, not the model (#198) ──────────────────────────────

#[tokio::test]
async fn a_refused_connection_is_a_transport_error() {
    let p = provider("http://127.0.0.1:1/v1");
    let e = drain(&p, &hi(), None).await.expect_err("refused");
    assert!(e.is_transient(), "{e}");
}

#[tokio::test]
async fn a_stream_without_a_finish_is_a_transport_error() {
    let body = sse(&[delta(None, json!({"content": "hi"}))], false);
    let (_server, endpoint) = server_with(body, 200).await;
    let p = provider(&endpoint);
    let e = drain(&p, &hi(), None).await.expect_err("no finish_reason");
    assert!(e.message.contains("ended without a finish_reason"), "{e}");
    assert!(e.is_transient(), "{e}");
}

#[tokio::test]
async fn an_api_400_is_not_a_transport_error() {
    let (_server, endpoint) = server_with("bad request".to_string(), 400).await;
    let p = provider(&endpoint);
    let e = drain(&p, &hi(), None).await.expect_err("400");
    assert!(!e.is_transient(), "{e}");
}

#[tokio::test]
async fn a_503_is_a_transport_error() {
    let (_server, endpoint) = server_with("unavailable".to_string(), 503).await;
    let p = provider(&endpoint);
    let e = drain(&p, &hi(), None).await.expect_err("503");
    assert!(e.message.contains("HTTP 503"), "{e}");
    assert!(e.is_transient(), "{e}");
}

/// AN HTTP ERROR IS CLASSED BY THE SHARED CLASSIFIER: a refused key (the 401 storm)
/// or an unknown model no retry mends, a 5xx is the link, a 400 is this request's own.
#[tokio::test]
async fn http_errors_are_classed_by_the_shared_classifier() {
    use fantastic_ai::provider::ErrorClass;
    use fantastic_kernel::refusal::{NOT_FOUND, UNAUTHORIZED};
    for (code, want) in [
        (401, ErrorClass::Permanent(UNAUTHORIZED)),
        (403, ErrorClass::Permanent(UNAUTHORIZED)),
        (404, ErrorClass::Permanent(NOT_FOUND)),
        (500, ErrorClass::Transient),
        (503, ErrorClass::Transient),
        (429, ErrorClass::Transient),
        (400, ErrorClass::Pass),
    ] {
        let (_server, endpoint) = server_with("no".to_string(), code).await;
        let p = provider(&endpoint);
        let e = drain(&p, &hi(), None).await.expect_err("an HTTP error");
        assert!(e.message.contains(&format!("HTTP {code}")), "{e}");
        assert_eq!(e.class, want, "HTTP {code}: {e}");
    }
}

/// One token streams, then a data line carrying `{"error": <error>}` (issue #945): the error raised.
fn error_after_tokens(error: &str) -> ProviderError {
    let mut st = SseState::new(
        ReportCell::default(),
        fantastic_ai::usage::Counter::default(),
        "http://e.test/v1".into(),
        (5.0, 60.0),
        None,
    );
    let mut out = VecDeque::new();
    let tok = r#"data: {"choices":[{"delta":{"content":"par"}}]}"#;
    assert!(!st.decode_line(tok, &mut out).expect("decoded"));
    let r = st.decode_line(&format!("data: {{\"error\":{error}}}"), &mut out);
    assert!(
        r.is_err(),
        "an in-stream error line must raise, not be swallowed as a usage-only chunk"
    );
    r.err().unwrap()
}

#[test]
fn an_in_stream_server_error_line_is_transient() {
    for error in [
        r#"{"message":"overloaded","type":"server_error"}"#,
        r#"{"message":"overloaded","code":"server_error"}"#,
        r#"{"message":"overloaded","type":"InternalServerError","param":null,"code":500}"#,
    ] {
        let e = error_after_tokens(error);
        assert!(e.is_transient(), "{e}");
        assert!(e.message.contains("overloaded"), "{e}");
    }
}

#[test]
fn an_in_stream_bad_request_line_stays_a_pass_failure() {
    let e = error_after_tokens(r#"{"message":"bad","type":"invalid_request_error","code":null}"#);
    assert_eq!(e.class, fantastic_ai::provider::ErrorClass::Pass, "{e}");
}

#[test]
fn an_in_stream_refused_key_line_is_permanent() {
    let e = error_after_tokens(
        r#"{"message":"no","type":"invalid_request_error","code":"invalid_api_key"}"#,
    );
    assert_eq!(
        e.permanent_code(),
        Some(fantastic_kernel::refusal::UNAUTHORIZED),
        "{e}"
    );
}

/// The provider's ratatui view draws its default model and the models it lists, one read each.
#[test]
fn provider_ratatui_view_draws_default_and_models() {
    let source =
        fantastic_kernel::bundle::Handler::ratatui(&crate::VllmBundle, &serde_json::Map::new())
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

/// IMAGES (#622) on vLLM's OpenAI-compatible wire: a message whose image parts carry
/// their bytes is sent with `content` as parts, each image an `image_url` with a `data:`
/// URL before the text; a message with no image keeps its string `content`, and one whose
/// image went as alt text (no `images`) stays plain text.
#[tokio::test]
async fn an_image_reaches_the_wire_as_an_image_url_part_before_the_text() {
    let (server, endpoint) = server_with(sse(&[delta(Some("stop"), json!({}))], true), 200).await;
    let p = provider(&endpoint);
    let msgs = vec![
        json!({"role": "system", "content": "S"}),
        json!({"role": "user", "content": "look", "images": [{"type": "image", "ref": 5, "media_type": "image/png", "data": "/wAQ"}]}),
        json!({"role": "assistant", "content": "seen"}),
        json!({"role": "user", "content": "[image 6: a red door]"}),
    ];
    drain(&p, &msgs, None).await.expect("pass");
    assert_eq!(
        bodies(&server).await[0]["messages"],
        json!([
            {"role": "system", "content": "S"},
            {"role": "user", "content": [
                {"type": "image_url", "image_url": {"url": "data:image/png;base64,/wAQ"}},
                {"type": "text", "text": "look"},
            ]},
            {"role": "assistant", "content": "seen"},
            {"role": "user", "content": "[image 6: a red door]"},
        ])
    );
}

/// The binary entry (#622): a `complete` with `image` keeps its bytes for the request's
/// `complete`, answers `{rid, image, bytes}` and calls no server; without the bytes it is
/// refused naming `data`.
#[tokio::test]
async fn an_image_on_the_binary_path_is_kept_for_its_request() {
    use fantastic_kernel::bundle::Handler as _;
    let kernel = Arc::new(Kernel::new());
    let agent = AgentId::from("v1");
    let call = || {
        fantastic_ai::declared::metered::Call::Complete(
            serde_json::from_value(
                json!({"rid": "c~1", "image": {"ref": "5", "media_type": "image/png"}}),
            )
            .unwrap(),
        )
    };
    let body = fantastic_kernel::outcome::Blob::key("data", vec![0xff, 0x00, 0x10]);
    let (r, out) = VllmBundle
        .handle_binary(&agent, call(), Some(body), &kernel)
        .await
        .unwrap();
    assert_eq!(r, Some(json!({"rid": "c~1", "image": "5", "bytes": 3})));
    assert!(out.is_none());
    assert!(!fantastic_ai::image_bytes::take(&kernel, "v1", "c~1").is_empty());
    let (r, _) = VllmBundle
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
    let tmp = TempDir::new().unwrap();
    let kernel = mk_kernel(&tmp).await;
    let id = unique_id(&tmp);
    let mut meta = json!({"id": id, "endpoint": "http://127.0.0.1:1/v1", "kv_overflow": "evict", "model": "vis", "models": ["vis", "txt"]});
    for (k, v) in fantastic_ram_store::test_support::memory_meta(&kernel, &id, json!({})).await {
        meta[k] = v;
    }
    let r = create(&kernel, meta).await;
    assert!(r.get("error").is_none(), "{r}");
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
                .set_body_string("data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n"),
        )
        .mount(&server)
        .await;
    let kernel = Arc::new(Kernel::new());
    let mut p = provider_on(&kernel, &server.uri());
    p.usage = fantastic_ai::usage::counter(&kernel, "cut");
    let msgs = [json!({"role": "user", "content": "hi"})];
    let mut s = p.chat(&msgs, None).await.map_err(|e| e.message).unwrap();
    assert!(s.next().await.is_some(), "its first text came");
    drop(s);
    let n = fantastic_ai::usage::now(&kernel, "cut", NAME);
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
        let p = provider(&format!("{}/v1", server.uri()));
        let e = drain(&p, &hi(), None)
            .await
            .expect_err("chat must refuse an HTTP 429");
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
    let source =
        fantastic_kernel::bundle::Handler::renderer(&crate::VllmBundle, &serde_json::Map::new())
            .expect("a renderer");
    assert!(
        source.contains("export function providerShape("),
        "{source}"
    );
    assert!(source.ends_with("export const mount = mountWith([\"endpoint\"]);\n"));
}
