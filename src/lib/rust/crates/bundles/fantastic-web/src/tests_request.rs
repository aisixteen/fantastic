//! The outbound `request` verb (issue #695): an allowed host answers; a host
//! outside the list, a redirect leaving it and an absolute-url trick are refused;
//! the host-bound credential is sent and never echoed; the body cap, the timeout,
//! JSON and bytes replies; the view's pure parts. Every server is in-process on
//! loopback — no test reaches the network.

use super::binary_steps::{create, kernel_with, op};
use super::*;
use axum::extract::Path;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{any, get};
use axum::Router;

const KEY: &str = "sk-REQ-0f3a9c71d2e8";

/// A loopback server: `/echo` (the Authorization it saw), `/leak` (the key in
/// body and header), `/json`, `/text`, `/bin`, `/big`, `/slow`, `/into/:port`
/// and `/out` (redirects), `/moved/:code` (that redirect to `/method`), `/method` (the
/// method and body it saw).
async fn server() -> u16 {
    let app = Router::new()
        .route(
            "/echo",
            get(|h: HeaderMap| async move {
                let a = h
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_string);
                axum::Json(json!({"auth": a, "has_cookie": h.contains_key("cookie")}))
            }),
        )
        .route(
            "/check",
            get(|h: HeaderMap| async move {
                let a = h.get("authorization").and_then(|v| v.to_str().ok());
                axum::Json(json!({"sent_key": a == Some(concat!("Bearer ", "sk-REQ-0f3a9c71d2e8")), "any_auth": a.is_some()}))
            }),
        )
        .route(
            "/leak",
            get(|h: HeaderMap| async move {
                let a = h
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_string();
                ([("x-seen", a.clone())], format!("you sent {a}"))
            }),
        )
        .route(
            "/json",
            get(|| async { axum::Json(json!({"a": [1, 2], "ok": true})) }),
        )
        .route("/text", get(|| async { "plain words" }))
        .route(
            "/bin",
            get(|| async {
                (
                    [("content-type", "application/octet-stream")],
                    vec![0xffu8, 0xfe, 0x00, 0x80],
                )
            }),
        )
        .route("/big", get(|| async { "x".repeat(BODY_CAP_TEST + 4096) }))
        .route(
            "/slow",
            get(|| async {
                tokio::time::sleep(Duration::from_secs(5)).await;
                "late"
            }),
        )
        .route(
            "/into/:port",
            get(|Path(port): Path<u16>| async move {
                (
                    StatusCode::FOUND,
                    [("location", format!("http://127.0.0.1:{port}/echo"))],
                )
                    .into_response()
            }),
        )
        .route(
            "/inside",
            get(|| async { (StatusCode::FOUND, [("location", "/json")]).into_response() }),
        )
        .route(
            "/moved/:code",
            any(|Path(code): Path<u16>| async move {
                (
                    StatusCode::from_u16(code).unwrap(),
                    [("location", "/method")],
                )
                    .into_response()
            }),
        )
        .route(
            "/method",
            any(
                |m: axum::http::Method, h: HeaderMap, b: String| async move {
                    let ct = h
                        .get("content-type")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_string();
                    axum::Json(json!({"method": m.as_str(), "body": b, "content_type": ct}))
                },
            ),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let port = listener.local_addr().expect("addr").port();
    tokio::spawn(async move {
        axum::serve(listener, app).await.expect("serve");
    });
    port
}

const BODY_CAP_TEST: usize = 1_048_576;

/// A kernel with a credential store `creds` (a key bound to `bound_host`) and a
/// `web` agent `w` allowed to call `allow`. The web is not booted: `request`
/// needs no listener.
async fn world(allow: &[String], bound_host: &str) -> Arc<Kernel> {
    world_named("w", allow, bound_host).await
}

/// [`world`] with the web agent under `web` (the recent ring is keyed by agent id).
async fn world_named(web: &str, allow: &[String], bound_host: &str) -> Arc<Kernel> {
    let k = kernel_with(
        "R-g",
        fantastic_credential_store::HANDLER_MODULE,
        fantastic_credential_store::test_support::bundle(),
    )
    .await;
    let made = create(
        &k,
        json!({"handler_module": HANDLER_MODULE, "id": web, "port": ANY_PORT,
               "request_allow": allow, "credential_store_id": "creds",
               "can": {"creds": {"call": ["*"]}}}),
    )
    .await;
    assert_eq!(made["id"], json!(web), "{made}");
    let made = create(
        &k,
        json!({"handler_module": fantastic_credential_store::HANDLER_MODULE, "id": "creds",
               "backend": "keychain", "refs": {"svc/main": {"host": bound_host}}}),
    )
    .await;
    assert_eq!(made["id"], json!("creds"), "{made}");
    let set = op(
        &k,
        "creds",
        json!({"type": "set", "ref": "svc/main", "fields": {"api_key": KEY}}),
    )
    .await;
    assert_eq!(set.result["stored"], json!(true), "{}", set.result);
    k
}

async fn request(k: &Arc<Kernel>, args: Value) -> Value {
    request_as(k, "w", args).await
}

async fn request_as(k: &Arc<Kernel>, web: &str, args: Value) -> Value {
    let mut call = json!({"type": "request"});
    for (key, v) in args.as_object().expect("args").clone() {
        call[key] = v;
    }
    op(k, web, call).await.result
}

fn base(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_allowed_host_answers_json_text_and_bytes() {
    let port = server().await;
    let k = world(&[base(port)], "other.example").await;
    let r = request(
        &k,
        json!({"method": "GET", "url": format!("{}/json", base(port))}),
    )
    .await;
    assert_eq!(r["status"], json!(200), "{r}");
    assert_eq!(r["json"], json!({"a": [1, 2], "ok": true}));
    assert_eq!(r["truncated"], json!(false));
    assert!(r["headers"]["content-type"]
        .as_str()
        .unwrap()
        .contains("json"));
    let r = request(
        &k,
        json!({"method": "get", "url": format!("{}/text", base(port))}),
    )
    .await;
    assert_eq!(r["text"], json!("plain words"), "{r}");
    let r = request(
        &k,
        json!({"method": "GET", "url": format!("{}/bin", base(port))}),
    )
    .await;
    assert_eq!(r["bytes"], json!("//4AgA=="), "{r}");
    assert!(r.get("json").is_none() && r.get("text").is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn query_json_body_and_a_write_method_reach_the_host() {
    let port = server().await;
    let k = world(&[base(port)], "other.example").await;
    let r = request(
        &k,
        json!({"method": "POST", "url": format!("{}/method?x=1", base(port)), "query": {"y": "two", "z": 3},
               "json": {"k": "v"}}),
    )
    .await;
    assert_eq!(r["json"]["method"], json!("POST"), "{r}");
    assert_eq!(r["json"]["body"], json!("{\"k\":\"v\"}"));
    assert!(r["json"]["content_type"]
        .as_str()
        .unwrap()
        .starts_with("application/json"));
    let r = request(
        &k,
        json!({"method": "PUT", "url": format!("{}/method", base(port)), "body": "raw"}),
    )
    .await;
    assert_eq!(r["json"]["body"], json!("raw"), "{r}");
    let both = request(
        &k,
        json!({"method": "POST", "url": format!("{}/method", base(port)), "json": {}, "body": "x"}),
    )
    .await;
    assert_eq!(both["reason"], json!("bad_arg"), "{both}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_host_outside_the_list_is_refused() {
    let (inside, outside) = (server().await, server().await);
    let k = world(&[base(inside)], "other.example").await;
    let r = request(
        &k,
        json!({"method": "GET", "url": format!("{}/text", base(outside))}),
    )
    .await;
    assert_eq!(r["reason"], json!("not_allowed"), "{r}");
    // the scheme is part of the match
    let r = request(
        &k,
        json!({"method": "GET", "url": format!("https://127.0.0.1:{inside}/text")}),
    )
    .await;
    assert_eq!(r["reason"], json!("not_allowed"), "{r}");
    let r = request(&k, json!({"method": "GET", "url": "not a url"})).await;
    assert_eq!(r["reason"], json!("bad_arg"), "{r}");
    let r = request(
        &k,
        json!({"method": "FETCH", "url": format!("{}/text", base(inside))}),
    )
    .await;
    assert_eq!(r["reason"], json!("bad_arg"), "{r}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_empty_or_absent_allowlist_calls_nothing() {
    let port = server().await;
    let k = world(&[], "other.example").await;
    let r = request(
        &k,
        json!({"method": "GET", "url": format!("{}/text", base(port))}),
    )
    .await;
    assert_eq!(r["reason"], json!("disabled"), "{r}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn absolute_url_tricks_are_refused() {
    let (inside, outside) = (server().await, server().await);
    let k = world(&[base(inside)], "other.example").await;
    for url in [
        // user information naming the allowed host in front of another
        format!("http://127.0.0.1:{inside}@127.0.0.1:{outside}/text"),
        format!("http://127.0.0.1:{inside}:x@127.0.0.1:{outside}/text"),
        // the allowed host as a path or a query of another
        format!("http://127.0.0.1:{outside}/{}/text", base(inside)),
        format!("http://127.0.0.1:{outside}/text?u={}", base(inside)),
        // a backslash does not hide the real host
        format!("http://127.0.0.1:{outside}\\@127.0.0.1:{inside}/text"),
        // a protocol-relative or relative reference is no absolute URL
        format!("//127.0.0.1:{outside}/text"),
        "/text".to_string(),
    ] {
        let r = request(&k, json!({"method": "GET", "url": url})).await;
        assert!(
            matches!(r["reason"].as_str(), Some("not_allowed" | "bad_arg")),
            "{url} -> {r}"
        );
        assert!(r.get("status").is_none(), "{url} reached a host: {r}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_redirect_is_followed_inside_the_list_and_refused_out_of_it() {
    let (inside, outside) = (server().await, server().await);
    let k = world(&[base(inside)], "other.example").await;
    let r = request(
        &k,
        json!({"method": "GET", "url": format!("{}/inside", base(inside))}),
    )
    .await;
    assert_eq!(r["json"]["ok"], json!(true), "{r}");
    let r = request(
        &k,
        json!({"method": "GET", "url": format!("{}/into/{outside}", base(inside))}),
    )
    .await;
    assert_eq!(r["reason"], json!("not_allowed"), "{r}");
    // inside → inside again is allowed when both are listed
    let k = world(&[base(inside), base(outside)], "other.example").await;
    let r = request(
        &k,
        json!({"method": "GET", "url": format!("{}/into/{outside}", base(inside))}),
    )
    .await;
    assert_eq!(r["status"], json!(200), "{r}");
}

/// #695: a redirected write is not written twice: 301, 302 and 303 are followed with a `GET`
/// and no body; 307 and 308 say to send the same request again, so its method and body stay.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_redirected_write_becomes_a_get_or_keeps_its_method_and_body() {
    let port = server().await;
    let k = world(&[base(port)], "other.example").await;
    for (code, method, body) in [
        (301, "GET", ""),
        (302, "GET", ""),
        (303, "GET", ""),
        (307, "POST", "one"),
        (308, "POST", "one"),
    ] {
        let r = request(
            &k,
            json!({"method": "POST", "url": format!("{}/moved/{code}", base(port)), "body": "one"}),
        )
        .await;
        assert_eq!(r["json"]["method"], json!(method), "{code}: {r}");
        assert_eq!(r["json"]["body"], json!(body), "{code}: {r}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_host_bound_credential_is_sent_only_to_its_host() {
    let (bound, other) = (server().await, server().await);
    let k = world(&[base(bound), base(other)], &format!("127.0.0.1:{bound}")).await;
    let r = request(
        &k,
        json!({"method": "GET", "url": format!("{}/check", base(bound))}),
    )
    .await;
    assert_eq!(r["json"]["sent_key"], json!(true), "{r}");
    // a listed host the ref is not bound to gets no key
    let r = request(
        &k,
        json!({"method": "GET", "url": format!("{}/echo", base(other))}),
    )
    .await;
    assert_eq!(r["json"]["auth"], Value::Null, "{r}");
    // a redirect to the other host does not carry it along
    let r = request(
        &k,
        json!({"method": "GET", "url": format!("{}/into/{other}", base(bound))}),
    )
    .await;
    assert_eq!(r["json"]["auth"], Value::Null, "{r}");
    // the caller may not pass its own
    for h in ["Authorization", "cookie", "Proxy-Authorization"] {
        let r = request(
            &k,
            json!({"method": "GET", "url": format!("{}/echo", base(bound)), "headers": {h: "x"}}),
        )
        .await;
        assert_eq!(r["reason"], json!("bad_arg"), "{h}: {r}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_credential_is_never_echoed_in_a_reply_or_an_error() {
    let port = server().await;
    let k = world(
        &[base(port), "http://127.0.0.1:1".to_string()],
        &format!("127.0.0.1:{port}"),
    )
    .await;
    let r = request(
        &k,
        json!({"method": "GET", "url": format!("{}/leak", base(port))}),
    )
    .await;
    assert_eq!(r["status"], json!(200), "{r}");
    assert!(!r.to_string().contains(KEY), "reply carries the key: {r}");
    assert_eq!(r["text"], json!("you sent Bearer [secret]"), "{r}");
    assert_eq!(r["headers"]["x-seen"], json!("Bearer [secret]"));
    // an error from a bound host
    let k2 = world(&["http://127.0.0.1:1".to_string()], "127.0.0.1:1").await;
    let r = request(&k2, json!({"method": "GET", "url": "http://127.0.0.1:1/x"})).await;
    assert_eq!(r["reason"], json!("transport_error"), "{r}");
    assert!(!r.to_string().contains(KEY), "{r}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_body_is_capped_and_says_so() {
    let port = server().await;
    let k = world(&[base(port)], "other.example").await;
    let r = request(
        &k,
        json!({"method": "GET", "url": format!("{}/big", base(port))}),
    )
    .await;
    assert_eq!(r["truncated"], json!(true), "{}", r["status"]);
    assert_eq!(r["text"].as_str().unwrap().len(), BODY_CAP_TEST);
    let r = request(
        &k,
        json!({"method": "GET", "url": format!("{}/text", base(port))}),
    )
    .await;
    assert_eq!(r["truncated"], json!(false));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_host_times_out_and_a_bad_timeout_is_refused() {
    let port = server().await;
    let k = world(&[base(port)], "other.example").await;
    let t = std::time::Instant::now();
    let r = request(
        &k,
        json!({"method": "GET", "url": format!("{}/slow", base(port)), "timeout": 0.3}),
    )
    .await;
    assert_eq!(r["reason"], json!("timeout"), "{r}");
    assert!(t.elapsed() < Duration::from_secs(3));
    let r = request(
        &k,
        json!({"method": "GET", "url": format!("{}/text", base(port)), "timeout": 9999}),
    )
    .await;
    assert_eq!(r["reason"], json!("bad_arg"), "{r}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reflect_carries_the_allowlist_the_ref_name_the_recent_rows_and_the_view() {
    let port = server().await;
    let k = world_named("w_refl", &[base(port)], &format!("127.0.0.1:{port}")).await;
    request_as(
        &k,
        "w_refl",
        json!({"method": "GET", "url": format!("{}/text", base(port))}),
    )
    .await;
    request_as(
        &k,
        "w_refl",
        json!({"method": "POST", "url": format!("{}/method", base(port)), "body": "b"}),
    )
    .await;
    let r = op(&k, "w_refl", json!({"type": "reflect"})).await.result;
    assert_eq!(r["request_allow"], json!([base(port)]), "{r}");
    assert_eq!(
        r["request_credentials"][base(port)],
        json!("creds/svc/main")
    );
    let rows = r["recent_requests"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["method"], json!("POST"));
    assert_eq!(rows[0]["host"], json!(format!("127.0.0.1:{port}")));
    assert_eq!(rows[1]["status"], json!(200));
    assert!(!r.to_string().contains(KEY), "{r}");
}

/// The key's ref is looked up by `host`, or `host:port` when the port is not the
/// scheme's own (80 for http, 443 for https). A wildcard names no single host and gets
/// no ref; a malformed entry is left out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_ref_is_named_for_the_host_on_its_schemes_own_port() {
    let allow = [
        "https://api.example.com",
        "http://api.example.com",
        "https://api.example.com:8443",
        "http://api.example.com:443",
        "https://*.example.com",
        "api.example.com",
    ]
    .map(str::to_string);
    let k = world(&allow, "api.example.com").await;
    let r = op(&k, "w", json!({"type": "reflect"})).await.result;
    assert_eq!(
        r["request_credentials"],
        json!({
            "https://api.example.com": "creds/svc/main",
            "http://api.example.com": "creds/svc/main",
            "https://api.example.com:8443": null,
            "http://api.example.com:443": null,
            "https://*.example.com": null,
        }),
        "{r}"
    );
    let k = world(&allow, "api.example.com:8443").await;
    let r = op(&k, "w", json!({"type": "reflect"})).await.result;
    let refs = &r["request_credentials"];
    assert_eq!(
        refs["https://api.example.com:8443"],
        json!("creds/svc/main")
    );
    assert_eq!(refs["https://api.example.com"], Value::Null, "{refs}");
}

/// A store that lists the host's ref and refuses to give it stops the call: the refusal
/// names the ref and carries the store's own reason, and nothing reaches the host.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_store_that_refuses_the_key_stops_the_call_before_the_host() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let k = world(&[base(port)], &format!("127.0.0.1:{port}")).await;
    let narrowed = op(
        &k,
        "kernel",
        json!({"type": "update_agent", "id": "w", "can": {"creds": {"call": ["list"]}}}),
    )
    .await
    .result;
    assert!(narrowed.get("error").is_none(), "{narrowed}");
    let r = request(
        &k,
        json!({"method": "GET", "url": format!("{}/x", base(port))}),
    )
    .await;
    assert_eq!(r["reason"], json!("store_refused"), "{r}");
    let error = r["error"].as_str().unwrap();
    assert!(
        error.starts_with(&format!(
            "request: credential creds/svc/main for 127.0.0.1:{port}: "
        )),
        "{r}"
    );
    assert!(error.ends_with(r["store_error"].as_str().unwrap()), "{r}");
    assert!(r["store_reason"].is_string(), "{r}");
    assert!(!r.to_string().contains(KEY), "{r}");
    let row = &op(&k, "w", json!({"type": "reflect"})).await.result["recent_requests"][0];
    assert_eq!(row["host"], json!(format!("127.0.0.1:{port}")));
    assert_eq!(row["status"], Value::Null, "{row}");
    // the call has settled: a connection it made would be waiting here
    let std = listener.into_std().expect("std");
    assert_eq!(
        std.accept().map(|_| ()).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock,
        "the host was called without its key"
    );
}

/// The caller's own mistakes are refused by the argument's name, before any host is
/// called: a query value that is no scalar, a header name or value no HTTP message can
/// carry.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_query_value_or_header_that_cannot_be_sent_is_refused() {
    let port = server().await;
    let k = world(&[base(port)], "other.example").await;
    let url = format!("{}/method", base(port));
    for (extra, arg, says) in [
        (json!({"query": {"a": [1]}}), "query", "\"a\""),
        (json!({"query": {"ok": 1, "b": null}}), "query", "\"b\""),
        (
            json!({"headers": {"bad name": "x"}}),
            "headers",
            "\"bad name\"",
        ),
        (
            json!({"headers": {"x-a": "one\r\nx-b: two"}}),
            "headers",
            "\"x-a\"",
        ),
    ] {
        let mut args = json!({"method": "GET", "url": url});
        for (key, v) in extra.as_object().unwrap() {
            args[key] = v.clone();
        }
        let r = request(&k, args).await;
        assert_eq!(r["reason"], json!("bad_arg"), "{extra}: {r}");
        assert_eq!(r["arg"], json!(arg), "{extra}: {r}");
        assert!(r["error"].as_str().unwrap().contains(says), "{extra}: {r}");
    }
    let r = op(&k, "w", json!({"type": "reflect"})).await.result;
    assert_eq!(r["recent_requests"], json!([]), "no call was made: {r}");
}

/// A redirect that names no usable address, and a host that redirects without end, are
/// refused with the status the host answered.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unusable_or_endless_redirect_is_refused() {
    let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = Arc::clone(&hits);
    let app = Router::new()
        .route(
            "/nowhere",
            get(|| async { (StatusCode::FOUND, [("location", "http://[")]) }),
        )
        .route(
            "/again",
            get(move || {
                seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                async { (StatusCode::FOUND, [("location", "/again")]) }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let port = listener.local_addr().expect("addr").port();
    tokio::spawn(async move {
        axum::serve(listener, app).await.expect("serve");
    });
    let k = world(&[base(port)], "other.example").await;
    let r = request(
        &k,
        json!({"method": "GET", "url": format!("{}/nowhere", base(port))}),
    )
    .await;
    assert_eq!(r["reason"], json!("bad_arg"), "{r}");
    assert_eq!(r["arg"], json!("url"), "{r}");
    let r = request(
        &k,
        json!({"method": "GET", "url": format!("{}/again", base(port))}),
    )
    .await;
    assert_eq!(r["reason"], json!("transport_error"), "{r}");
    assert_eq!(r["error"], json!("request: too many redirects"), "{r}");
    assert_eq!(
        hits.load(std::sync::atomic::Ordering::SeqCst),
        6,
        "the first call and five redirects"
    );
    let r = op(&k, "w", json!({"type": "reflect"})).await.result;
    for row in r["recent_requests"].as_array().unwrap() {
        assert_eq!(row["status"], json!(302), "{row}");
    }
}

/// A host that breaks off inside the body it announced: a refusal and no half reply. The
/// recent row keeps the status the host did answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_body_broken_off_is_a_transport_error_not_a_short_reply() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let port = listener.local_addr().expect("addr").port();
    tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.expect("accept");
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            head.push(sock.read_u8().await.expect("request head"));
        }
        sock.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 100\r\n\r\nonly this")
            .await
            .expect("answer");
    });
    let k = world(&[base(port)], "other.example").await;
    let r = request(
        &k,
        json!({"method": "GET", "url": format!("{}/x", base(port))}),
    )
    .await;
    assert_eq!(r["reason"], json!("transport_error"), "{r}");
    assert!(!r.to_string().contains("only this"), "{r}");
    let r = op(&k, "w", json!({"type": "reflect"})).await.result;
    assert_eq!(r["recent_requests"][0]["status"], json!(200), "{r}");
}

/// Outside an execution there is nothing to defer: `request` and a `reflect` that must
/// read the store answer the refusal at once, and no host is called.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_that_cannot_defer_is_refused_and_calls_no_host() {
    let port = server().await;
    let k = world(&[base(port)], &format!("127.0.0.1:{port}")).await;
    let web = AgentId::from("w");
    let args: crate::verbs::Request =
        serde_json::from_value(json!({"method": "GET", "url": format!("{}/text", base(port))}))
            .expect("args");
    let r = crate::request::serve(&web, &args, &read_rec(&web, &k), &k).await;
    assert_eq!(r["reason"], json!("bad_arg"), "{r}");
    assert_eq!(crate::request::recent(&k, &web), json!([]));
    let r = reflect_reply(&web, &k).await;
    assert_eq!(r["reason"], json!("bad_arg"), "{r}");
    assert!(r.get("request_credentials").is_none(), "{r}");
}

/// THE WEB SIDE: the host declares its renderer, which reads the host's plain
/// `reflect` (`ctx.agent.reflect`) and calls nothing else.
#[test]
fn the_renderer_is_declared_and_reads_the_plain_reflect() {
    let src =
        fantastic_kernel::bundle::Handler::renderer(&crate::WebBundle, &serde_json::Map::new())
            .expect("a renderer");
    assert!(src.contains("export function mount(ctx)"));
    assert!(src.contains("agent.reflect()"), "{src}");
    assert!(!src.contains("agent.call("), "{src}");
}

/// THE AGENT PUBLISHES EACH REQUEST IT SERVES (`request_served` on its own inbox), the
/// failed ones too: the renderer watching it re-reads `recent_requests` on the event.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_request_served_is_published_on_the_agents_inbox() {
    let port = server().await;
    let k = world_named("w_pub", &[base(port)], &format!("127.0.0.1:{port}")).await;
    let mut rx = k.ensure_inbox(&AgentId::from("w_view"));
    assert!(fantastic_kernel::send::as_operator(
        k.watch(&AgentId::from("w_pub"), AgentId::from("w_view"))
    )
    .await
    .is_none());
    request_as(
        &k,
        "w_pub",
        json!({"method": "GET", "url": format!("{}/text", base(port))}),
    )
    .await;
    request_as(
        &k,
        "w_pub",
        json!({"method": "GET", "url": format!("{}/slow", base(port)), "timeout": 0.3}),
    )
    .await;
    let mut got = Vec::new();
    while let Ok(Some(it)) = tokio::time::timeout(Duration::from_millis(300), rx.recv()).await {
        if it.payload["type"] == json!("request_served") {
            got.push(Value::clone(&it.payload));
        }
    }
    assert_eq!(got.len(), 2, "{got:?}");
    assert_eq!(
        (&got[0]["method"], &got[0]["status"]),
        (&json!("GET"), &json!(200)),
        "{got:?}"
    );
    assert_eq!(got[0]["host"], json!(format!("127.0.0.1:{port}")));
    assert_eq!(
        got[1]["status"],
        Value::Null,
        "a request that failed is published too: {got:?}"
    );
}

/// The renderer's pure parts are exported and held by the JS units (`request_renderer.test.js`);
/// here it only keeps to text nodes.
#[test]
fn the_views_pure_parts() {
    let js = include_str!("request_renderer.js");
    assert!(js.contains("export function isWrite") && js.contains("export function statusClass"));
    assert!(
        !js.contains("innerHTML"),
        "the renderer writes text nodes only"
    );
}
