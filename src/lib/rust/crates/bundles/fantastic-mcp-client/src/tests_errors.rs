//! What the caller reads when the server's answer is no good: a tool list that never
//! ends, an answer that is no JSON-RPC result, a JSON-RPC error of each kind, a value the
//! wire cannot carry. The server is wiremock, answering as each case says.

use super::*;

const URL: &str = "http://mcp.test/mcp";

/// Serve every `method` request with `answer`, the rest as [`FakeMcp`] does.
async fn answering(
    srv: &MockServer,
    rpc_method: &'static str,
    answer: impl Fn(&Value) -> ResponseTemplate + Send + Sync + 'static,
) {
    Mock::given(method("POST"))
        .and(move |req: &Request| {
            serde_json::from_slice::<Value>(&req.body).is_ok_and(|b| b["method"] == rpc_method)
        })
        .respond_with(move |req: &Request| {
            answer(&serde_json::from_slice(&req.body).expect("a JSON body"))
        })
        .with_priority(1)
        .mount(srv)
        .await;
}

/// A rig whose server answers the call of `get_weather` with `answer`, and that call's
/// outcome with the server's URL cut out of its error.
async fn weather_answered(
    answer: impl Fn(&Value) -> ResponseTemplate + Send + Sync + 'static,
) -> Value {
    let r = booted().await;
    answering(&r._server, "tools/call", answer).await;
    let out = send(
        &r.kernel,
        "mcp",
        json!({"type": "get_weather", "city": "Kyiv"}),
    )
    .await;
    assert_eq!(out.status, Status::Errored, "{}", out.result);
    let mut reply = out.result;
    let error = reply["error"].as_str().expect("an error").to_string();
    let url = format!("mcp {}/mcp: ", r._server.uri());
    reply["error"] = json!(error.strip_prefix(&url).unwrap_or(&error));
    reply
}

fn body_of(ctype: &'static str, text: &'static str) -> impl Fn(&Value) -> ResponseTemplate {
    move |_| ResponseTemplate::new(200).set_body_raw(text, ctype)
}

/// A server that hands out the same cursor again would be asked for ever: the listing
/// ends there with why, and the tools listed before stand.
#[tokio::test]
async fn a_repeated_cursor_ends_the_listing_and_keeps_the_old_tools() {
    let r = booted().await;
    let asked = calls(&r.seen, "tools/list").len();
    let pages = Arc::new(StdMutex::new(0));
    let count = Arc::clone(&pages);
    answering(&r._server, "tools/list", move |body| {
        *count.lock().unwrap() += 1;
        ok(
            body,
            json!({"tools": [{"name": "other"}], "nextCursor": "again"}),
        )
    })
    .await;
    let out = send(&r.kernel, "mcp", json!({"type": "boot"})).await;
    assert_eq!(out.status, Status::Errored);
    assert_eq!(out.result["reason"], "transport_error", "{}", out.result);
    let error = out.result["error"].as_str().unwrap();
    assert!(
        error.ends_with(": tools/list repeated cursor 'again'"),
        "{error}"
    );
    assert_eq!(*pages.lock().unwrap(), 2, "asked no more once it repeats");
    assert_eq!(calls(&r.seen, "tools/list").len(), asked);
    let rf = send(&r.kernel, "mcp", json!({"type": "reflect"}))
        .await
        .result;
    assert_eq!(rf["tools"], 8, "{rf}");
    assert_eq!(rf["last_error"], json!(error));
}

/// The key is read at every call: one its store no longer gives is the call's answer, and
/// the server is not reached.
#[tokio::test]
async fn a_call_whose_key_cannot_be_read_never_reaches_the_server() {
    let r = booted().await;
    let before = r.seen.lock().unwrap().len();
    let mut patch = Map::new();
    patch.insert(
        "credentials".into(),
        json!({"store": "nowhere", "ref": "main"}),
    );
    fantastic_kernel::test_support::update(&r.kernel, &AgentId::from("mcp"), patch);
    let out = send(
        &r.kernel,
        "mcp",
        json!({"type": "get_weather", "city": "Kyiv"}),
    )
    .await;
    assert_eq!(out.status, Status::Errored);
    assert_eq!(out.result["reason"], "unauthorized", "{}", out.result);
    assert_eq!(r.seen.lock().unwrap().len(), before);
}

/// An argument the wire cannot carry in its header is refused by name before the server
/// is asked; the largest that fits goes.
#[test]
fn an_integer_past_the_header_range_is_refused_by_name() {
    use crate::wire::param_headers;
    let found = [("N".to_string(), vec!["page".to_string(), "n".to_string()])];
    let max = (1i64 << 53) - 1;
    for n in [max, -max] {
        assert_eq!(
            param_headers(&found, &json!({"page": {"n": n}})).unwrap(),
            [("Mcp-Param-N".to_string(), n.to_string())]
        );
    }
    for n in [json!(max + 1), json!(-max - 1), json!(u64::MAX)] {
        let refused = param_headers(&found, &json!({"page": {"n": n}}))
            .unwrap_err()
            .0;
        assert_eq!(refused["reason"], "bad_arg", "{refused}");
        assert_eq!(refused["arg"], "page", "{refused}");
        assert_eq!(
            refused["error"],
            json!(format!(
                "page.n={n} is outside the integers an MCP header carries"
            ))
        );
    }
}

/// A tool whose header annotation is no header name is left out with why.
#[test]
fn a_header_name_that_is_no_token_excludes_the_tool() {
    use crate::wire::mirrors;
    for (name, shown) in [
        (json!(""), "''"),
        (json!("two words"), "'two words'"),
        (json!("naïve"), "'naïve'"),
        (json!(7), "7"),
    ] {
        let schema = json!({"properties": {"a": {"type": "string", "x-mcp-header": name}}});
        assert_eq!(
            mirrors(&schema).unwrap_err(),
            format!("x-mcp-header {shown} is not an HTTP header token")
        );
    }
    let schema = json!({"properties": {"a": {"type": "string", "x-mcp-header": "X_1~"}}});
    assert_eq!(
        mirrors(&schema).unwrap(),
        [("X_1~".to_string(), vec!["a".to_string()])]
    );
}

/// An answer that is not a JSON-RPC result is a `transport_error` saying what it is
/// instead: no object, no result, not JSON, not even a type the client reads.
#[tokio::test]
async fn an_answer_that_is_no_result_says_what_it_is() {
    for (ctype, text, want) in [
        ("application/json", "[1]", "not a JSON-RPC message"),
        (
            "application/json",
            r#"{"id":"1"}"#,
            "a response with no result",
        ),
        (
            "application/json",
            r#"{"id":"1","result":[]}"#,
            "a response with no result",
        ),
        (
            "text/html",
            "<p>hello</p>",
            "unexpected content-type 'text/html'",
        ),
    ] {
        let out = weather_answered(body_of(ctype, text)).await;
        assert_eq!(
            (&out["reason"], &out["error"]),
            (&json!("transport_error"), &json!(want)),
            "{text}"
        );
    }
    let out = weather_answered(|_| ResponseTemplate::new(200)).await;
    assert_eq!(out["error"], "unexpected content-type 'none'", "{out}");
    for (ctype, text, want) in [
        ("application/json", "{", "the answer is not JSON: "),
        (
            "text/event-stream",
            "data: {\n\n",
            "an SSE event is not JSON: ",
        ),
    ] {
        let out = weather_answered(body_of(ctype, text)).await;
        assert_eq!(out["reason"], "transport_error", "{out}");
        assert!(out["error"].as_str().unwrap().starts_with(want), "{out}");
    }
}

/// A JSON-RPC error on a 200 is the call's answer: each code the client knows by its own
/// refusal, any other passed on whole.
#[tokio::test]
async fn a_json_rpc_error_is_read_by_its_code() {
    let answered = |error: Value| {
        weather_answered(move |body| {
            ResponseTemplate::new(200)
                .set_body_json(json!({"jsonrpc": "2.0", "id": body["id"], "error": error}))
        })
    };
    for (code, reason) in [(-32602, "bad_arg"), (-32601, "unhandled")] {
        let out = answered(json!({"code": code, "message": "no"})).await;
        assert_eq!(out["reason"], reason, "{out}");
        assert_eq!(
            (&out["error"], &out["mcp_code"]),
            (&json!("no"), &json!(code))
        );
    }
    let need = json!({"sampling": {}});
    let out =
        answered(json!({"code": -32021, "message": "x", "data": {"requiredCapabilities": need}}))
            .await;
    assert_eq!(out["reason"], "transport_error", "{out}");
    assert_eq!(
        out["error"],
        "the server needs client capabilities {'sampling': {}} this client does not offer"
    );
    let out = answered(json!({"code": -32020, "message": "Mcp-Name mismatch"})).await;
    assert_eq!(out["error"], "header mismatch — Mcp-Name mismatch", "{out}");
    assert_eq!(
        out["hint"],
        "the tool's inputSchema may have changed: boot re-lists the tools"
    );
    let own = json!({"code": 12, "message": "busy", "data": {"retry": 3}});
    let out = answered(own.clone()).await;
    assert_eq!(out["reason"], "transport_error", "{out}");
    assert_eq!(
        (&out["error"], &out["mcp_error"]),
        (&json!("error 12: busy"), &own)
    );
    let out = answered(json!("down")).await;
    assert_eq!(out["error"], "a malformed error 'down'", "{out}");
}

/// A server that answers `server/discover` but does not name this client's protocol is
/// refused before its tools are asked for.
#[tokio::test]
async fn a_server_of_another_protocol_is_not_listed() {
    let (srv, seen) = server(Some(KEY), vec!["2025-06-18"]).await;
    let url = format!("{}/mcp", srv.uri());
    let (k, _tmp) = rig_on(&url, None, KEY, true).await;
    let out = send(&k, "mcp", json!({"type": "boot"})).await;
    assert_eq!(out.status, Status::Errored);
    assert_eq!(out.result["reason"], "transport_error", "{}", out.result);
    assert_eq!(
        out.result["error"],
        json!(format!(
            "mcp {url}: the server speaks ['2025-06-18'] — this client speaks {PROTOCOL}"
        ))
    );
    assert!(calls(&seen, "tools/list").is_empty());
}

/// Bytes that are no base64 fail the whole answer: the caller never gets a part of it.
#[test]
fn a_content_item_that_is_no_base64_fails_the_answer() {
    for item in [
        json!({"type": "image", "data": "@@", "mimeType": "image/png"}),
        json!({"type": "resource", "resource": {"uri": "mem://x", "blob": "@@"}}),
    ] {
        let result = json!({"content": [{"type": "text", "text": "before"}, item]});
        let McpError(refused) = answer(URL, "picture", result.as_object().unwrap()).unwrap_err();
        assert_eq!(refused["reason"], "transport_error", "{refused}");
        assert!(
            refused["error"]
                .as_str()
                .unwrap()
                .starts_with("mcp http://mcp.test/mcp: invalid base64 in a content item: "),
            "{refused}"
        );
    }
}
