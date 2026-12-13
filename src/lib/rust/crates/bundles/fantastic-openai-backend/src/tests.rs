use super::*;

fn st() -> SseState {
    SseState { buf: Vec::new(), wrap: ThinkWrap::new(fantastic_ai::grammar::Grammar::shipped()), report: ReportCell::default() }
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
        r#"data: {"choices":[{"delta":{"content":"{\"name\":\"done\",\"arguments\":{}}"}}]}"#,
        "data: [DONE]",
    ] {
        decode_line(l.as_bytes(), &mut s, &mut out);
    }
    let text = tokens(&out);
    assert!(text.contains("let me think"), "{text}");
    assert!(text.ends_with("{\"name\":\"done\",\"arguments\":{}}"), "{text}");
    assert_eq!(text.matches("think>").count(), 2, "one open and one close marker: {text}");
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
    decode_line(br#"data: {"choices":[{"delta":{},"finish_reason":"length"}]}"#, &mut s, &mut out);
    decode_line(br#"data: {"choices":[],"usage":{"prompt_tokens":12,"completion_tokens":3}}"#, &mut s, &mut out);
    let r = s.report.lock().unwrap().clone();
    assert_eq!((r.prompt_tokens, r.completion_tokens), (Some(12), Some(3)));
    assert_eq!(r.stop_reason.as_deref(), Some("max_tokens"));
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
    assert_eq!(stop_of(&m(json!({"stop": "<|x|>"}))), Some(json!(["<|x|>"])));
    assert_eq!(stop_of(&m(json!({"stop": ["a", "b"]}))), Some(json!(["a", "b"])));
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
            max_tokens: 16,
            stop: None,
            effort: None,
            key: Arc::new(NoKey),
            report: ReportCell::default(),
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
    decode_line(format!("data: {{\"error\":{error}}}").as_bytes(), &mut s, &mut out);
    assert_eq!(tokens(&out), "partial");
    let errs: Vec<ProviderError> = out.into_iter().filter_map(Result::err).collect();
    assert_eq!(errs.len(), 1, "an in-stream error line must raise one error, not end the stream as a finished answer");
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
    let e = error_after_tokens(r#"{"message":"no","type":"invalid_request_error","code":"invalid_api_key"}"#);
    assert_eq!(e.permanent_code(), Some(fantastic_kernel::refusal::UNAUTHORIZED), "{e}");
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
        .respond_with(ResponseTemplate::new(200).insert_header("content-type", "text/event-stream").set_body_string(sse))
        .mount(&server)
        .await;
    let efforts = [None, Some("low"), Some("medium"), Some("high"), Some("max")];
    for effort in efforts {
        let mut meta = json!({"endpoint": format!("{}/v1", server.uri()), "model": "m"});
        if let Some(e) = effort {
            meta["effort"] = json!(e);
        }
        let p = build_provider_with(meta.as_object().cloned().unwrap(), Arc::new(NoKey));
        for bound in [None, Some(64)] {
            let mut s = p.chat(&[json!({"role": "user", "content": "hi"})], bound).await.expect("pass");
            while s.next().await.is_some() {}
        }
    }
    let sent: Vec<Value> = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|r| serde_json::from_slice::<Value>(&r.body).unwrap().get("reasoning_effort").cloned().unwrap_or(Value::Null))
        .collect();
    let want: Vec<Value> = [Value::Null, json!("low"), json!("medium"), json!("high"), json!("high")]
        .into_iter()
        .flat_map(|v| [v.clone(), v])
        .collect();
    assert_eq!(sent, want);
}

/// The provider's ratatui view draws its default model and the models it lists, one read each.
#[test]
fn provider_ratatui_view_draws_default_and_models() {
    let source = fantastic_kernel::bundle::Handler::ratatui(&crate::OpenAiBackendBundle, &serde_json::Map::new()).expect("a ratatui view");
    let view = fantastic_ratatui::parse(&source).expect("the view parses");
    assert!(view.subscribe.is_none(), "a provider holds no rows");
    let reads: Vec<&str> = view.blocks.iter().filter_map(|b| b.read.as_ref().map(|r| r.verb.as_str())).collect();
    assert_eq!(reads, ["capabilities", "models"]);
    let mut replies = fantastic_ratatui::Replies::new();
    replies.insert("capabilities".into(), serde_json::json!({"model": "model_a", "capabilities": {}}));
    replies.insert("models".into(), serde_json::json!({"models": ["model_a", "model_b"], "default": "model_a"}));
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
        .respond_with(ResponseTemplate::new(200).insert_header("content-type", "text/event-stream").set_body_string(sse))
        .mount(&server)
        .await;
    let meta = json!({"endpoint": format!("{}/v1", server.uri()), "model": "m"});
    let p = build_provider_with(meta.as_object().cloned().unwrap(), Arc::new(NoKey));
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
        provider::Call::Complete(
            serde_json::from_value(json!({"rid": "c~1", "image": {"ref": "5", "media_type": "image/png"}})).unwrap(),
        )
    };
    let body = fantastic_kernel::outcome::Blob::key("data", vec![0xff, 0x00, 0x10]);
    let (r, out) = OpenAiBackendBundle.handle_binary(&agent, call(), Some(body), &kernel).await.unwrap();
    assert_eq!(r, Some(json!({"rid": "c~1", "image": "5", "bytes": 3})));
    assert!(out.is_none());
    assert!(!fantastic_ai::image_bytes::take(&kernel, "o1", "c~1").is_empty());
    let (r, _) = OpenAiBackendBundle.handle_binary(&agent, call(), None, &kernel).await.unwrap();
    let r = r.unwrap();
    assert_eq!(r["arg"], "data", "{r}");
    assert_eq!(r["reason"], fantastic_kernel::refusal::MISSING_ARG, "{r}");
}
