use super::*;

fn st() -> SseState {
    SseState {
        buf: Vec::new(),
        wrap: ThinkWrap::new(fantastic_ai::grammar::Grammar::shipped()),
        saw_end: false,
        report: ReportCell::default(),
        usage: fantastic_ai::usage::Counter::default(),
        main_pass_max: None,
    }
}

fn tokens(out: &VecDeque<Result<ProviderEvent, ProviderError>>) -> String {
    out.iter()
        .map(|e| match e {
            Ok(ProviderEvent::Token(t)) => t.clone(),
            _ => String::new(),
        })
        .collect()
}

#[test]
fn reasoning_then_content_wraps_the_thought_once() {
    let mut s = st();
    let mut out = VecDeque::new();
    for l in [
        r#"data: {"choices":[{"delta":{"reasoning_content":"let me "}}]}"#,
        r#"data: {"choices":[{"delta":{"reasoning_content":"think"}}]}"#,
        r#"data: {"choices":[{"delta":{"content":"finished"}}]}"#,
        "data: [DONE]",
    ] {
        decode_line(l.as_bytes(), &mut s, &mut out);
    }
    let text = tokens(&out);
    assert!(text.contains("let me think"), "{text}");
    assert!(
        text.ends_with("finished"),
        "{text}"
    );
    assert_eq!(
        text.matches("think>").count(),
        2,
        "one open and one close marker: {text}"
    );
}

#[test]
fn raw_mode_ignores_tool_calls_and_keeps_text() {
    let mut s = st();
    let mut out = VecDeque::new();
    let l = r#"data: {"choices":[{"delta":{"content":"hi","tool_calls":[{"id":"x"}]}}]}"#;
    decode_line(l.as_bytes(), &mut s, &mut out);
    assert_eq!(tokens(&out), "hi");
}

#[test]
fn usage_and_length_stop_are_reported() {
    let mut s = st();
    let mut out = VecDeque::new();
    decode_line(
        br#"data: {"choices":[{"delta":{},"finish_reason":"length"}]}"#,
        &mut s,
        &mut out,
    );
    decode_line(
        br#"data: {"choices":[],"usage":{"prompt_tokens":12,"completion_tokens":3}}"#,
        &mut s,
        &mut out,
    );
    let r = s.report.lock().unwrap().clone();
    assert_eq!((r.prompt_tokens, r.completion_tokens), (Some(12), Some(3)));
    assert_eq!(r.stop_reason.as_deref(), Some("max_tokens"));
}

/// #1201: the cache split of the last chunk's usage reaches the pass report; a usage that names
/// none leaves it `None`.
#[test]
fn usage_cache_split_reaches_the_report() {
    let mut s = st();
    let mut out = VecDeque::new();
    decode_line(
        br#"data: {"choices":[],"usage":{"prompt_tokens":100,"completion_tokens":5,"prompt_tokens_details":{"cached_tokens":70,"cache_write_tokens":20}}}"#,
        &mut s,
        &mut out,
    );
    let r = s.report.lock().unwrap().clone();
    assert_eq!(
        (r.prompt_tokens, r.cache_read, r.cache_write),
        (Some(100), Some(70), Some(20))
    );
    let mut s = st();
    decode_line(
        br#"data: {"choices":[],"usage":{"prompt_tokens":12,"completion_tokens":3}}"#,
        &mut s,
        &mut out,
    );
    let r = s.report.lock().unwrap().clone();
    assert_eq!((r.cache_read, r.cache_write), (None, None));
}

#[test]
fn non_data_lines_are_skipped() {
    let mut s = st();
    let mut out = VecDeque::new();
    for l in [": keep-alive", "event: x", "data:", "data: not json"] {
        decode_line(l.as_bytes(), &mut s, &mut out);
    }
    assert!(out.is_empty());
}

#[test]
fn the_stop_knob_is_a_string_or_a_list_of_strings() {
    let m = |v: Value| v.as_object().unwrap().clone();
    assert_eq!(
        stop_of(&m(json!({"stop": "<|x|>"}))),
        Some(json!(["<|x|>"]))
    );
    assert_eq!(
        stop_of(&m(json!({"stop": ["a", "b"]}))),
        Some(json!(["a", "b"]))
    );
    assert_eq!(stop_of(&m(json!({"stop": []}))), None);
    assert_eq!(stop_of(&m(json!({"stop": [1]}))), None);
    assert_eq!(stop_of(&m(json!({}))), None);
}

#[test]
fn no_temperature_is_sent_unless_the_chat_names_one() {
    let m = |v: Value| v.as_object().unwrap().clone();
    assert_eq!(
        m(json!({})).get("temperature").and_then(Value::as_f64),
        None
    );
    assert_eq!(
        m(json!({"temperature": 1.0}))
            .get("temperature")
            .and_then(Value::as_f64),
        Some(1.0)
    );
    assert!(
        RECORD
            .get(&m(json!({})), "temperature")
            .is_none_or(|v| v.is_null()),
        "no declared default"
    );
}

/// No key: a keyless endpoint.
struct NoKey;
#[async_trait]
impl KeySource for NoKey {
    async fn key(
        &self,
        _e: &str,
    ) -> Result<Option<String>, fantastic_ai::credentials::CredentialError> {
        Ok(None)
    }
}

/// AN HTTP ERROR IS CLASSED BY THE SHARED CLASSIFIER: a refused key or an unknown
/// model no retry mends, a 503 is the link, a 400 is this request's own failure.
#[tokio::test]
async fn http_errors_are_classed_by_the_shared_classifier() {
    use fantastic_ai::provider::ErrorClass;
    use fantastic_kernel::refusal::{NOT_FOUND, UNAUTHORIZED};
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};
    for (code, want) in [
        (401, ErrorClass::Permanent(UNAUTHORIZED)),
        (404, ErrorClass::Permanent(NOT_FOUND)),
        (503, ErrorClass::Transient),
        (400, ErrorClass::Pass),
    ] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(code).set_body_string(r#"{"error": {"message": "no"}}"#),
            )
            .mount(&server)
            .await;
        let p = OpenAiProvider {
            endpoint: format!("{}/v1", server.uri()),
            model: "m".into(),
            temperature: None,
            top_p: None,
            max_tokens: 16,
            window: None,
            sampling: Map::new(),
            stop: None,
            effort: None,
            key: Arc::new(NoKey),
            report: ReportCell::default(),
            usage: fantastic_ai::usage::Counter::default(),
            stream_idle: Duration::from_secs(5),
        };
        let e = match p
            .chat(&[json!({"role": "user", "content": "hi"})], None)
            .await
        {
            Ok(_) => panic!("chat must refuse an HTTP {code}"),
            Err(e) => e,
        };
        assert_eq!(e.class, want, "HTTP {code}: {}", e.message);
        assert_eq!(
            server.received_requests().await.unwrap().len(),
            1,
            "HTTP {code}"
        );
    }
}

/// Two tokens stream, then a data line carrying `{"error": <error>}` (issue #945): the errors raised.
fn error_after_tokens(error: &str) -> ProviderError {
    let mut s = st();
    let mut out = VecDeque::new();
    for l in [
        r#"data: {"choices":[{"delta":{"content":"par"}}]}"#,
        r#"data: {"choices":[{"delta":{"content":"tial"}}]}"#,
    ] {
        decode_line(l.as_bytes(), &mut s, &mut out);
    }
    decode_line(
        format!("data: {{\"error\":{error}}}").as_bytes(),
        &mut s,
        &mut out,
    );
    assert_eq!(tokens(&out), "partial");
    let errs: Vec<ProviderError> = out.into_iter().filter_map(Result::err).collect();
    assert_eq!(
        errs.len(),
        1,
        "an in-stream error line must raise one error, not end the stream as a finished answer"
    );
    errs.into_iter().next().unwrap()
}

#[test]
fn an_in_stream_server_error_line_is_transient() {
    for error in [
        r#"{"message":"overloaded","type":"server_error"}"#,
        r#"{"message":"overloaded","code":"server_error"}"#,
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

/// THE EFFORT (#965) on an OpenAI-compatible server, per call form (a pass, and a side
/// call bounded by its own `max_tokens`): each level lands as `reasoning_effort`, and
/// `max` as its top, `high`; no effort sends none. Read from the pass's knobs.
#[tokio::test]
async fn each_effort_lands_as_reasoning_effort() {
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};
    let server = MockServer::start().await;
    let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse),
        )
        .mount(&server)
        .await;
    let efforts = [None, Some("low"), Some("medium"), Some("high"), Some("max")];
    for effort in efforts {
        let mut meta = json!({"endpoint": format!("{}/v1", server.uri()), "model": "m"});
        if let Some(e) = effort {
            meta["effort"] = json!(e);
        }
        let p = build_provider_with(
            meta.as_object().cloned().unwrap(),
            Arc::new(NoKey),
            fantastic_ai::usage::Counter::default(),
        );
        for bound in [None, Some(64)] {
            let mut s = p
                .chat(&[json!({"role": "user", "content": "hi"})], bound)
                .await
                .expect("pass");
            while s.next().await.is_some() {}
        }
    }
    let sent: Vec<Value> = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|r| {
            serde_json::from_slice::<Value>(&r.body)
                .unwrap()
                .get("reasoning_effort")
                .cloned()
                .unwrap_or(Value::Null)
        })
        .collect();
    let want: Vec<Value> = [
        Value::Null,
        json!("low"),
        json!("medium"),
        json!("high"),
        json!("high"),
    ]
    .into_iter()
    .flat_map(|v| [v.clone(), v])
    .collect();
    assert_eq!(sent, want);
}

/// The provider's ratatui view draws its default model and the models it lists, one read each.
#[test]
fn provider_ratatui_view_draws_default_and_models() {
    let source = fantastic_kernel::bundle::Handler::ratatui(
        &crate::OpenAiBackendBundle,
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

/// IMAGES (#622) on the OpenAI wire: a message whose image parts carry their bytes is
/// sent with `content` as parts, each image an `image_url` with a `data:` URL before the
/// text; a message with no image keeps its string `content`, and a message whose image
/// went as alt text (no `images`) stays plain text.
#[tokio::test]
async fn an_image_reaches_the_wire_as_an_image_url_part_before_the_text() {
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};
    let server = MockServer::start().await;
    let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse),
        )
        .mount(&server)
        .await;
    let meta = json!({"endpoint": format!("{}/v1", server.uri()), "model": "m"});
    let p = build_provider_with(
        meta.as_object().cloned().unwrap(),
        Arc::new(NoKey),
        fantastic_ai::usage::Counter::default(),
    );
    let sent = [
        json!({"role": "user", "content": "look", "images": [{"type": "image", "ref": 5, "media_type": "image/png", "data": "/wAQ"}]}),
        json!({"role": "assistant", "content": "seen"}),
        json!({"role": "user", "content": "[image 6: a red door]"}),
    ];
    let mut s = p.chat(&sent, None).await.expect("pass");
    while s.next().await.is_some() {}
    let req = server.received_requests().await.unwrap();
    let body: Value = serde_json::from_slice(&req[0].body).unwrap();
    assert_eq!(
        body["messages"],
        json!([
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
/// `complete`, answers `{rid, image, bytes}` and calls no model; without the bytes it is
/// refused naming `data`.
#[tokio::test]
async fn an_image_on_the_binary_path_is_kept_for_its_request() {
    use fantastic_kernel::bundle::Handler as _;
    let kernel = Arc::new(fantastic_kernel::Kernel::new());
    let agent = fantastic_kernel::AgentId::from("o1");
    let call = || {
        metered::Call::Complete(
            serde_json::from_value(
                json!({"rid": "c~1", "image": {"ref": "5", "media_type": "image/png"}}),
            )
            .unwrap(),
        )
    };
    let body = fantastic_kernel::outcome::Blob::key("data", vec![0xff, 0x00, 0x10]);
    let (r, out) = OpenAiBackendBundle
        .handle_binary(&agent, call(), Some(body), &kernel)
        .await
        .unwrap();
    assert_eq!(r, Some(json!({"rid": "c~1", "image": "5", "bytes": 3})));
    assert!(out.is_none());
    assert!(!fantastic_ai::image_bytes::take(&kernel, "o1", "c~1").is_empty());
    let (r, _) = OpenAiBackendBundle
        .handle_binary(&agent, call(), None, &kernel)
        .await
        .unwrap();
    let r = r.unwrap();
    assert_eq!(r["arg"], "data", "{r}");
    assert_eq!(r["reason"], fantastic_kernel::refusal::MISSING_ARG, "{r}");
}

async fn ask(kernel: &Arc<Kernel>, to: &str, payload: Value) -> Value {
    fantastic_kernel::test_support::send_settled(
        kernel,
        vec![fantastic_kernel::Item::new(AgentId::from(to), payload)],
    )
    .await
    .remove(0)
    .result
}

/// A provider `oa_cost` with `extra` on its record, served by a stub that answers every
/// pass with 1000 prompt and 200 completion tokens, and a chat paired with it.
struct Paired {
    kernel: Arc<Kernel>,
    chat: AgentId,
    _server: wiremock::MockServer,
    _tmp: tempfile::TempDir,
}

const PAIRED_ID: &str = "oa_cost";

async fn paired(extra: Value) -> Paired {
    use fantastic_kernel::Agent;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};
    let server = MockServer::start().await;
    let body = [
        r#"data: {"choices":[{"delta":{"content":"ok"}}]}"#,
        r#"data: {"choices":[],"usage":{"prompt_tokens":1000,"completion_tokens":200}}"#,
        "data: [DONE]",
    ]
    .map(|l| format!("{l}\n\n"))
    .concat();
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(body),
        )
        .mount(&server)
        .await;
    let tmp = tempfile::TempDir::new().unwrap();
    let mut kernel = Kernel::new();
    kernel.bundles.register(
        fantastic_ai_core::chat_bundle::HANDLER_MODULE,
        fantastic_ai_core::chat_bundle::AiChatBundle,
    );
    kernel.bundles.register(HANDLER_MODULE, OpenAiBackendBundle);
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
    kernel.set_root(root);
    let id = PAIRED_ID;
    let memory = fantastic_ram_store::test_support::memory_meta(
        &kernel,
        id,
        json!({"cli": {"call": ["*"]}}),
    )
    .await;
    let mut create = json!({"type": "create_agent", "parent_id": "kernel", "handler_module": HANDLER_MODULE,
                            "id": id, "endpoint": format!("{}/v1", server.uri())});
    for (k, v) in memory
        .into_iter()
        .chain(extra.as_object().cloned().unwrap_or_default())
    {
        create[k] = v;
    }
    let r = ask(&kernel, "kernel_state", create).await;
    assert!(r.get("error").is_none(), "{r}");
    // the chat's line on the test memory store (a seeded tree's bundle defaults give it)
    let chat = fantastic_ai_core::pair_chat(&kernel, &AgentId::from(id)).await;
    fantastic_kernel::test_support::grant(
        &kernel,
        chat.as_str(),
        fantastic_ram_store::test_support::MEMORY,
        json!({"call": ["*"]}),
    );
    // what a pass used is counted here: one message is one request
    fantastic_ai_core::never_ask_again(&kernel, &chat).await;
    Paired {
        kernel,
        chat,
        _server: server,
        _tmp: tmp,
    }
}

impl Paired {
    /// One pass of the chat: its answer row.
    async fn pass(&self) -> Value {
        let ack = ask(
            &self.kernel,
            self.chat.as_str(),
            json!({"type": "send", "text": "go", "client_id": "t"}),
        )
        .await;
        assert_eq!(ack["accepted"], json!(true), "{ack}");
        assert!(
            fantastic_ai::state::settle(&self.kernel, Duration::from_secs(20)).await,
            "the agents never went quiet"
        );
        let rows = ask(&self.kernel, self.chat.as_str(), json!({"type": "rows"})).await;
        rows["rows"]
            .as_array()
            .and_then(|r| r.iter().rev().find(|r| r["role"] == "assistant"))
            .cloned()
            .expect("an answer row")
    }

    async fn usage(&self, payload: Value) -> Value {
        ask(&self.kernel, PAIRED_ID, payload).await
    }
}

/// #970: a pass is priced at the record's `prices` from the usage the server reports
/// (a dated model takes its undated id's entry): uncached + output = the total, by hand.
/// A record without `prices` makes the pass unpriced, never $0.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pass_is_priced_at_the_records_prices_and_unpriced_without_them() {
    async fn answer_row(extra: Value) -> Value {
        let row = paired(extra).await.pass().await;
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
    let none = answer_row(json!({"model": "test-model"})).await;
    assert_eq!(none["unpriced"], json!(true), "{none}");
    assert!(
        none.get("usd").is_none() && none["running"].get("usd").is_none(),
        "never $0: {none}"
    );
}

/// #970: the `usage` verb counts the passes this kernel ran (the server's reported
/// usage), priced at the record's `prices` (a dated model takes its undated id's entry);
/// `reset` answers the counts, then zeroes them, and the next pass counts from zero. A
/// record without `prices` answers the counts alone, never $0; one that prices other
/// models names this one unpriced.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_usage_verb_counts_the_passes_priced_and_reset_zeroes_them() {
    let p = paired(json!({"model": "test-model-20261201",
                          "prices": {"test-model": {"input": 3.0, "output": 15.0}}}))
    .await;
    assert_eq!(
        p.usage(json!({"type": "usage"})).await["requests"],
        json!(0)
    );
    p.pass().await;
    p.pass().await;
    let u = p.usage(json!({"type": "usage"})).await;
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
    assert_eq!(p.usage(json!({"type": "usage", "reset": true})).await, u);
    assert_eq!(
        p.usage(json!({"type": "usage"})).await["requests"],
        json!(0)
    );
    p.pass().await;
    let after = p.usage(json!({"type": "usage"})).await;
    assert_eq!(
        (after["requests"].clone(), after["prompt_tokens"].clone()),
        (json!(1), json!(1000)),
        "{after}"
    );
    let bad = p.usage(json!({"type": "usage", "reset": "yes"})).await;
    assert_eq!(bad["arg"], json!("reset"), "{bad}");
    // no prices: the counts alone, never $0
    let none = paired(json!({"model": "test-model"})).await;
    none.pass().await;
    let n = none.usage(json!({"type": "usage"})).await;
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
    // prices for other models only: this one is named unpriced
    let other = paired(
        json!({"model": "test-model", "prices": {"llama-9": {"input": 1.0, "output": 1.0}}}),
    )
    .await;
    other.pass().await;
    let o = other.usage(json!({"type": "usage"})).await;
    assert!(o.get("cost_usd").is_none(), "{o}");
    assert_eq!(o["unpriced_models"], json!(["test-model"]), "{o}");
}

/// IMAGE SUPPORT (#622) is set in the provider's config, never detected: with no
/// `capabilities` setting the model has no images; the setting turns it on with its
/// limits as written, and a model it does not name stays off.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn image_support_comes_from_the_capabilities_setting_not_detection() {
    use fantastic_kernel::{Agent, Item};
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
    let mut kernel = Kernel::new();
    kernel.bundles.register(HANDLER_MODULE, OpenAiBackendBundle);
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
    kernel.set_root(root);
    let mut create = json!({"type": "create_agent", "parent_id": "kernel", "handler_module": HANDLER_MODULE,
                            "id": "oa1", "endpoint": "http://127.0.0.1:1/v1", "model": "vis", "models": ["vis", "txt"]});
    for (k, v) in fantastic_ram_store::test_support::memory_meta(&kernel, "oa1", json!({})).await {
        create[k] = v;
    }
    let r = ask(&kernel, "kernel_state", create).await;
    assert!(r.get("error").is_none(), "{r}");
    let r = ask(&kernel, "oa1", json!({"type": "reflect"})).await;
    assert_eq!(
        r["capabilities"],
        json!({"vis": {"images": false}, "txt": {"images": false}}),
        "{r}"
    );
    let c = ask(&kernel, "oa1", json!({"type": "capabilities"})).await;
    assert_eq!(c["capabilities"], r["capabilities"], "{c}");
    assert_eq!(c["model"], json!("vis"), "{c}");

    let store = fantastic_ai::helpers::agent_meta(&AgentId::from("oa1"), &kernel)
        ["memory_store_id"]
        .as_str()
        .expect("store")
        .to_string();
    let kept =
        json!({"vis": {"images": true, "max_images": 4, "max_bytes": 1000, "max_pixels": 2000}});
    let w = fantastic_kernel::test_support::as_agent(AgentId::from("oa1"), async {
        ask(&kernel, &store, json!({"type": "append", "rows": [{"kind": "setting", "name": "capabilities", "value": kept}]})).await
    })
    .await;
    assert!(w.get("error").is_none(), "{w}");
    let r = ask(&kernel, "oa1", json!({"type": "reflect"})).await;
    assert_eq!(r["capabilities"]["vis"], kept["vis"], "{r}");
    assert_eq!(r["capabilities"]["txt"], json!({"images": false}), "{r}");
}

/// The chat's `temperature` and `top_p` reach the wire as set; a chat that names
/// neither sends neither, so the server's own settings apply.
#[tokio::test]
async fn temperature_and_top_p_are_sent_only_when_the_chat_names_them() {
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};
    let server = MockServer::start().await;
    let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse),
        )
        .mount(&server)
        .await;
    for knobs in [json!({}), json!({"temperature": 1.0, "top_p": 0.99})] {
        let mut meta = json!({"endpoint": format!("{}/v1", server.uri()), "model": "m"});
        meta.as_object_mut()
            .unwrap()
            .extend(knobs.as_object().cloned().unwrap());
        let p = build_provider_with(
            meta.as_object().cloned().unwrap(),
            Arc::new(NoKey),
            fantastic_ai::usage::Counter::default(),
        );
        let mut s = p
            .chat(&[json!({"role": "user", "content": "hi"})], None)
            .await
            .expect("pass");
        while s.next().await.is_some() {}
    }
    let req = server.received_requests().await.unwrap();
    let body = |i: usize| serde_json::from_slice::<Value>(&req[i].body).unwrap();
    assert!(
        body(0).get("temperature").is_none() && body(0).get("top_p").is_none(),
        "{}",
        body(0)
    );
    assert_eq!(
        (body(1)["temperature"].clone(), body(1)["top_p"].clone()),
        (json!(1.0), json!(0.99))
    );
}

/// A MAIN pass stopped at the record's `max_tokens` fails, naming the cut; a side call
/// that passed its own bound gets its answer.
#[tokio::test]
async fn a_main_pass_cut_at_max_tokens_fails_naming_it() {
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};
    let server = MockServer::start().await;
    let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"Rivers form\"},\"finish_reason\":\"length\"}]}\n\ndata: [DONE]\n\n";
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse),
        )
        .mount(&server)
        .await;
    let meta = json!({"endpoint": format!("{}/v1", server.uri()), "model": "m", "max_tokens": 16});
    let p = build_provider_with(
        meta.as_object().cloned().unwrap(),
        Arc::new(NoKey),
        fantastic_ai::usage::Counter::default(),
    );
    let mut errs = Vec::new();
    for bound in [None, Some(16)] {
        let mut s = p
            .chat(&[json!({"role": "user", "content": "hi"})], bound)
            .await
            .expect("pass");
        let mut err = None;
        while let Some(ev) = s.next().await {
            if let Err(e) = ev {
                // the cut hands the text over: the error is marked for the reader to fill
                assert!(e.text.is_some(), "{e}");
                err = Some(e.message);
            }
        }
        errs.push(err);
    }
    assert!(
        errs[0]
            .as_deref()
            .is_some_and(|m| m.contains("cut at max_tokens=16")),
        "{errs:?}"
    );
    assert_eq!(errs[1], None, "a side call's own bound is no failure");
}

/// A `max_tokens` the prompt might not leave room for in the record's `context_window` is not
/// sent (#1319): a server that counts both against one window would refuse the request.
#[tokio::test]
async fn a_cap_the_window_has_no_room_for_is_not_sent() {
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string("data: [DONE]\n\n"),
        )
        .mount(&server)
        .await;
    let meta = json!({"endpoint": format!("{}/v1", server.uri()), "model": "m",
        "max_tokens": 64000, "context_window": 65536});
    let p = build_provider_with(
        meta.as_object().cloned().unwrap(),
        Arc::new(NoKey),
        fantastic_ai::usage::Counter::default(),
    );
    let user = |text: String| [json!({"role": "user", "content": text})];
    for (msgs, bound) in [
        (user("x".repeat(6000)), None),
        (user("x".repeat(6000)), Some(64000)),
        (user("hi".into()), None),
    ] {
        let mut s = p.chat(&msgs, bound).await.expect("pass");
        while s.next().await.is_some() {}
    }
    let caps: Vec<Value> = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|r| serde_json::from_slice::<Value>(&r.body).unwrap()["max_tokens"].clone())
        .collect();
    assert_eq!(caps, [Value::Null, json!(64000), json!(64000)]);
}

/// #495: a record that names no `max_tokens` sends the shared bounded default: an answer has a
/// bound, and one long enough not to be cut short.
#[tokio::test]
async fn a_record_with_no_max_tokens_sends_the_shared_default() {
    let (errs, sent) = pass_over("data: [DONE]\n\n", json!({})).await;
    assert!(errs.is_empty(), "{errs:?}");
    assert_eq!(
        sent["max_tokens"],
        json!(fantastic_ai::constants::DEFAULT_PASS_TOKENS),
        "{sent}"
    );
}

/// The errors a pass raises over the stream `sse`, and the body it sent, for a provider with
/// the record fields `extra`.
async fn pass_over(sse: &str, extra: Value) -> (Vec<ProviderError>, Value) {
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse),
        )
        .mount(&server)
        .await;
    let mut meta = json!({"endpoint": format!("{}/v1", server.uri()), "model": "m"});
    for (k, v) in extra.as_object().cloned().unwrap() {
        meta[k] = v;
    }
    let p = build_provider_with(
        meta.as_object().cloned().unwrap(),
        Arc::new(NoKey),
        fantastic_ai::usage::Counter::default(),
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

/// A body that closes with neither a `finish_reason` nor `[DONE]` is a dropped LINK (#1320),
/// never a finished answer; either of the two ends one.
#[tokio::test]
async fn a_stream_closed_before_its_end_is_a_link_failure() {
    let half = "data: {\"choices\":[{\"delta\":{\"content\":\"half\"}}]}\n\n";
    let (errs, _) = pass_over(half, json!({})).await;
    assert_eq!(errs.len(), 1, "{errs:?}");
    assert!(errs[0].is_transient(), "{errs:?}");
    for end in [
        "data: [DONE]\n\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
    ] {
        let (errs, _) = pass_over(&format!("{half}{end}"), json!({})).await;
        assert!(errs.is_empty(), "{end}: {errs:?}");
    }
}

/// A server that answers one request with `piece` of a chunked body, then holds the
/// connection open and sends nothing more. Aborting the task drops the socket, which
/// cuts the body.
async fn held_open(piece: &'static str) -> (String, tokio::task::JoinHandle<()>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut req = vec![0u8; 65536];
        let _ = sock.read(&mut req).await;
        let answer = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\
             transfer-encoding: chunked\r\n\r\n{:x}\r\n{piece}\r\n",
            piece.len()
        );
        sock.write_all(answer.as_bytes()).await.unwrap();
        std::future::pending::<()>().await;
    });
    (format!("http://{addr}/v1"), task)
}

/// A provider on `endpoint` with the record fields `extra`.
fn provider_on(endpoint: &str, extra: Value) -> Arc<dyn Provider> {
    let mut meta = json!({"endpoint": endpoint, "model": "m"});
    for (k, v) in extra.as_object().cloned().unwrap() {
        meta[k] = v;
    }
    build_provider_with(
        meta.as_object().cloned().unwrap(),
        Arc::new(NoKey),
        fantastic_ai::usage::Counter::default(),
    )
}

const HALF: &str = "data: {\"choices\":[{\"delta\":{\"content\":\"half\"}}]}\n\n";

/// A stream that answers and then goes quiet fails once its idle window passes, naming
/// the stall, the seconds and the endpoint (#177); the text that came is streamed first.
#[tokio::test]
async fn a_stream_that_goes_quiet_fails_after_the_idle_window() {
    let (ep, server) = held_open(HALF).await;
    let p = provider_on(&ep, json!({"stream_idle_seconds": 0.2}));
    let mut s = p
        .chat(&[json!({"role": "user", "content": "hi"})], None)
        .await
        .map_err(|e| e.message)
        .unwrap();
    let Some(Ok(ProviderEvent::Token(t))) = s.next().await else {
        panic!("the first text comes before the stall");
    };
    assert_eq!(t, "half");
    let Some(Err(e)) = s.next().await else {
        panic!("a quiet stream fails the pass");
    };
    server.abort();
    assert!(e.is_transient(), "{:?}: {e}", e.class);
    for part in [
        "openai_backend: stream_stalled",
        "sent no bytes for 0.2s",
        ep.as_str(),
    ] {
        assert!(e.message.contains(part), "{part}: {e}");
    }
    assert!(s.next().await.is_none(), "the error is the last event");
}

/// A connection that breaks in mid-answer is the LINK, and the error is the last event:
/// the half answer never reads as a finished one.
#[tokio::test]
async fn a_connection_dropped_mid_answer_is_a_link_failure() {
    let (ep, server) = held_open(HALF).await;
    let p = provider_on(&ep, json!({}));
    let mut s = p
        .chat(&[json!({"role": "user", "content": "hi"})], None)
        .await
        .map_err(|e| e.message)
        .unwrap();
    let Some(Ok(ProviderEvent::Token(t))) = s.next().await else {
        panic!("the first text comes before the break");
    };
    assert_eq!(t, "half");
    server.abort();
    let Some(Err(e)) = s.next().await else {
        panic!("a broken body fails the pass");
    };
    assert!(e.is_transient(), "{:?}: {e}", e.class);
    assert!(e.message.starts_with("openai: stream error: "), "{e}");
    assert!(s.next().await.is_none(), "the error is the last event");
}

/// A record with no endpoint or no model guesses neither: the pass fails naming the
/// missing field.
#[tokio::test]
async fn a_pass_without_an_endpoint_or_a_model_fails_naming_it() {
    for field in ["endpoint", "model"] {
        // nothing listens there: a pass that was sent would fail as the link
        let p = provider_on("http://127.0.0.1:1/v1", json!({ field: null }));
        let e = match p
            .chat(&[json!({"role": "user", "content": "hi"})], None)
            .await
        {
            Ok(_) => panic!("a pass with no `{field}` must fail"),
            Err(e) => e,
        };
        assert_eq!(e.kind, "ValueError", "{field}: {e}");
        assert!(!e.is_transient(), "{field}: {e}");
        assert!(
            e.message.contains("openai_backend") && e.message.contains(&format!("`{field}`")),
            "{field}: {e}"
        );
    }
}

/// Every sampling knob the record sets is in the request (#1320).
#[tokio::test]
async fn every_sampling_knob_the_record_sets_is_sent() {
    let knobs = json!({"temperature": 1.0, "top_p": 0.99, "top_k": 40, "min_p": 0.05,
        "presence_penalty": 0.1, "frequency_penalty": 0.2, "repetition_penalty": 1.1,
        "no_repeat_ngram_size": 3, "seed": 7, "stop": ["END"]});
    let (_, body) = pass_over("data: [DONE]\n\n", knobs.clone()).await;
    for (k, v) in knobs.as_object().unwrap() {
        assert_eq!(&body[k], v, "{k}: {body}");
    }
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
    let meta = json!({"endpoint": server.uri(), "model": "m"});
    let p = build_provider_with(
        meta.as_object().cloned().unwrap_or_default(),
        Arc::new(NoKey),
        fantastic_ai::usage::counter(&kernel, "cut"),
    );
    let msgs = [json!({"role": "user", "content": "hi"})];
    let mut s = p.chat(&msgs, None).await.map_err(|e| e.message).unwrap();
    assert!(s.next().await.is_some(), "its first text came");
    drop(s);
    let n = fantastic_ai::usage::now(&kernel, "cut", BACKEND);
    assert_eq!(n["requests"], json!(1), "{n}");
}

/// A 429 THAT STATES A WAIT carries it on the error (#1320): its `Retry-After` in seconds or as a date;
/// an answer with no such header, or an unreadable one, states none.
#[tokio::test]
async fn a_429_carries_the_wait_its_retry_after_states() {
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};
    let far = Some("Fri, 31 Dec 9999 23:59:59 GMT");
    for (header, want) in [
        (Some("7"), Some(Some(7))),
        (far, None),
        (Some("soon"), Some(None)),
        (None, Some(None)),
    ] {
        let server = MockServer::start().await;
        let mut answer = ResponseTemplate::new(429).set_body_string(r#"{"error": "busy"}"#);
        if let Some(h) = header {
            answer = answer.insert_header("retry-after", h);
        }
        Mock::given(method("POST"))
            .respond_with(answer)
            .mount(&server)
            .await;
        let meta = json!({"endpoint": format!("{}/v1", server.uri()), "model": "m"});
        let p = build_provider_with(
            meta.as_object().cloned().unwrap(),
            Arc::new(NoKey),
            fantastic_ai::usage::Counter::default(),
        );
        let e = match p
            .chat(&[json!({"role": "user", "content": "hi"})], None)
            .await
        {
            Ok(_) => panic!("chat must refuse an HTTP 429"),
            Err(e) => e,
        };
        assert!(e.is_transient(), "{header:?}: {e}");
        match want {
            Some(want) => assert_eq!(e.retry_after, want, "{header:?}: {e}"),
            // the date form: the seconds from now to it
            None => assert!(
                e.retry_after.is_some_and(|s| s > 1_000_000_000),
                "{header:?}: {:?}",
                e.retry_after
            ),
        }
    }
}

/// The provider's view for the page: the one every backend ships, told what this one needs.
#[test]
fn renderer_is_declared() {
    let source = fantastic_kernel::bundle::Handler::renderer(
        &crate::OpenAiBackendBundle,
        &serde_json::Map::new(),
    )
    .expect("a renderer");
    assert!(
        source.contains("export function providerShape("),
        "{source}"
    );
    assert!(source.ends_with("export const mount = mountWith([\"endpoint\",\"model\"]);\n"));
}

/// A record that lists no models: the provider asks its server, and a server that lists none
/// or does not answer is said as such.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_models_verb_lists_the_servers_models() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, ResponseTemplate};
    let p = paired(json!({})).await;
    let list = json!({"data": [{"id": "m-small"}, {"object": "model"}, {"id": "m-big"}]});
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(list))
        .up_to_n_times(1)
        .mount(&p._server)
        .await;
    let r = ask(&p.kernel, PAIRED_ID, json!({"type": "models"})).await;
    assert_eq!(r["models"], json!(["m-small", "m-big"]), "{r}");
    // the one list is used up: the server answers 404
    let r = ask(&p.kernel, PAIRED_ID, json!({"type": "models"})).await;
    assert!(
        r["error"].as_str().is_some_and(|e| e.contains("404")),
        "{r}"
    );
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_string("<html>"))
        .mount(&p._server)
        .await;
    let r = ask(&p.kernel, PAIRED_ID, json!({"type": "models"})).await;
    let why = REFUSALS
        .text("no_list")
        .split("{url}")
        .last()
        .unwrap()
        .to_string();
    assert!(
        r["error"].as_str().is_some_and(|e| e.contains(why.trim())),
        "{r}"
    );
}
