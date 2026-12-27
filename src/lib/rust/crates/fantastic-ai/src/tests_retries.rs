//! #198 part 2: a pass whose link dropped is retried, visibly. A child module of
//! `tests`, so it reaches the mock harness (`mk_kernel`, `script`, `pass`, ...).

use super::*;

/// A backend with `transport_retries` set to `retries`.
async fn mk_retrying(tmp: &TempDir, tag: &str, retries: i64) -> (Arc<Kernel>, AgentId) {
    let (kernel, agent) = mk_kernel(tmp, tag).await;
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "update_agent", "id": agent.as_str(), "transport_retries": retries}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert!(r.get("error").is_none(), "update_agent refused: {r}");
    (kernel, agent)
}

/// One user message to the agent; its ack, read once the agent is quiet.
async fn send_text(kernel: &Arc<Kernel>, agent: &AgentId, text: &str) -> Value {
    crate::tests::settled(
        kernel,
        fantastic_kernel::test_support::send_settled(
            kernel,
            vec![Item::new(
                agent.clone(),
                json!({"type": "send", "text": text, "client_id": "c_retry"}),
            )],
        ),
    )
    .await
    .remove(0)
    .result
}

#[tokio::test]
async fn a_dropped_link_is_retried_and_the_pass_answers() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_retrying(&tmp, "rt_answers", 2).await;
    let s = script(
        &agent,
        vec![
            vec![ScriptEvent::TransportFail("connect failed".into())],
            pass(r#"ANSWER {"name":"done","arguments":{}}"#),
        ],
        Duration::ZERO,
    );
    let r = send_text(&kernel, &agent, "hello").await;
    assert_eq!(
        json!(crate::tests::last_answer(&kernel, &agent).await),
        json!(r#"ANSWER {"name":"done","arguments":{}}"#),
        "{r}"
    );
    assert_eq!(s.passes_served(), 2);
    assert!(s.request(1).contains("[retry 1/2]"), "{}", s.request(1));
}

#[tokio::test]
async fn retries_run_out_and_the_pass_fails() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_retrying(&tmp, "rt_runout", 1).await;
    let s = script(
        &agent,
        vec![
            vec![ScriptEvent::TransportFail("connect failed".into())],
            vec![ScriptEvent::TransportFail("connect failed again".into())],
            pass(r#"{"name":"done","arguments":{}}"#),
        ],
        Duration::ZERO,
    );
    let r = send_text(&kernel, &agent, "hello").await;
    // the link retry ran out after 2 requests, and the pass failed: nothing re-runs it (#795)
    assert_eq!(r["accepted"], json!(true), "{r}");
    let errors = crate::tests::error_rows(&kernel, &agent).await;
    assert!(
        errors.iter().any(|e| e.contains("connect failed again")),
        "{errors:?}"
    );
    assert!(s.request(1).contains("[retry 1/1]"), "{}", s.request(1));
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    assert_eq!(s.passes_served(), 2, "the bounds stop it");
}

#[tokio::test]
async fn a_model_error_is_never_retried() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_retrying(&tmp, "rt_model", 3).await;
    let s = script(
        &agent,
        vec![
            vec![ScriptEvent::Fail("boom".into())],
            pass(r#"{"name":"done","arguments":{}}"#),
        ],
        Duration::ZERO,
    );
    let r = send_text(&kernel, &agent, "hello").await;
    // no link retry, and no retry pass (#795): one request, the pass failed
    assert_eq!(r["accepted"], json!(true), "{r}");
    let errors = crate::tests::error_rows(&kernel, &agent).await;
    assert!(errors.iter().any(|e| e.contains("boom")), "{errors:?}");
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    assert_eq!(s.passes_served(), 1, "a model error is never retried");
}

#[tokio::test]
async fn retries_are_off_by_default() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "rt_default").await;
    let s = script(
        &agent,
        vec![
            vec![ScriptEvent::TransportFail("connect failed".into())],
            pass(r#"ANSWER {"name":"done","arguments":{}}"#),
        ],
        Duration::ZERO,
    );
    let r = send_text(&kernel, &agent, "hello").await;
    // no link retry by default: one request, the pass failed (#795)
    assert_eq!(r["accepted"], json!(true), "{r}");
    let errors = crate::tests::error_rows(&kernel, &agent).await;
    assert!(
        errors.iter().any(|e| e.contains("connect failed")),
        "{errors:?}"
    );
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    assert_eq!(s.passes_served(), 1, "retries are off by default");
}

/// Every status that ends a call, in order.
fn ending_statuses(rx: &mut fantastic_kernel::inbox::InboxReceiver) -> Vec<Value> {
    let mut out = Vec::new();
    while let Some(v) = rx.try_recv() {
        let p = v.into_payload();
        if p["type"] == json!("status")
            && ["done", "failed"].contains(&p["phase"].as_str().unwrap_or_default())
        {
            out.push(p);
        }
    }
    out
}

/// A REFUSED KEY IS ASKED ONCE: a 401 is never retried on the link (#533); the chain
/// gives up at once with the endpoint's error.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_401_is_one_request_and_the_chain_gives_up() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_retrying(&tmp, "rt_401", 3).await;
    let s = script(
        &agent,
        (0..12).map(|_| vec![ScriptEvent::HttpFail(401)]).collect(),
        Duration::ZERO,
    );
    let mut rx = rebind_backend_inbox(&kernel, &agent);
    let r = send_text(&kernel, &agent, "hello").await;
    assert!(until_passes(&s, 1).await);
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    assert_eq!(s.passes_served(), 1, "a 401 is asked once");
    assert_eq!(r["accepted"], json!(true), "{r}");
    let errors = crate::tests::error_rows(&kernel, &agent).await;
    assert!(
        errors.iter().any(|e| e.contains("HTTP 401")),
        "the pass fails with the endpoint's error: {errors:?}"
    );
    let ends = ending_statuses(&mut rx);
    let last = ends.last().expect("an ending status");
    assert_eq!(last["phase"], json!("failed"), "{ends:#?}");
    assert_eq!(last["detail"]["reason"], json!("gave_up"), "{ends:#?}");
    assert!(
        last["detail"]["error"]
            .as_str()
            .unwrap_or_default()
            .contains("HTTP 401"),
        "the give-up names the error: {last:#?}"
    );
}

/// A 404 (an unknown model) is permanent too: one request, the chain gives up.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_404_is_one_request_and_the_chain_gives_up() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_retrying(&tmp, "rt_404", 3).await;
    let s = script(
        &agent,
        (0..12).map(|_| vec![ScriptEvent::HttpFail(404)]).collect(),
        Duration::ZERO,
    );
    let mut rx = rebind_backend_inbox(&kernel, &agent);
    let _ = send_text(&kernel, &agent, "hello").await;
    assert!(until_passes(&s, 1).await);
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    assert_eq!(s.passes_served(), 1, "a 404 is asked once");
    let ends = ending_statuses(&mut rx);
    assert_eq!(
        ends.last().map(|l| l["detail"]["reason"].clone()),
        Some(json!("gave_up")),
        "{ends:#?}"
    );
}

/// A 503 IS TRANSIENT and its retries are BOUNDED: `1 + transport_retries` requests,
/// then the pass fails (#795: no retry pass of its own) — nothing more is sent, and the
/// call ends `failed` naming the endpoint's error.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_503_is_retried_within_its_bounds() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_retrying(&tmp, "rt_503", 1).await;
    let s = script(
        &agent,
        (0..12).map(|_| vec![ScriptEvent::HttpFail(503)]).collect(),
        Duration::ZERO,
    );
    let mut rx = rebind_backend_inbox(&kernel, &agent);
    let _ = send_text(&kernel, &agent, "hello").await;
    // 1 + transport_retries
    assert!(until_passes(&s, 2).await, "passes: {}", s.passes_served());
    assert!(s.request(1).contains("[retry 1/1]"), "{}", s.request(1));
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    assert_eq!(s.passes_served(), 2, "the bounds stop the loop");
    let ends = ending_statuses(&mut rx);
    let last = ends.last().expect("an ending status");
    assert_eq!(last["phase"], json!("failed"), "{ends:#?}");
    assert!(
        last["detail"]["error"]
            .as_str()
            .unwrap_or_default()
            .contains("HTTP 503"),
        "{ends:#?}"
    );
}

/// A key that cannot be read is permanent, as a refused one.
#[test]
fn a_credential_error_is_permanent() {
    let e: ProviderError =
        crate::credentials::CredentialError("creds/vllm: no agent".into()).into();
    assert_eq!(
        e.permanent_code(),
        Some(fantastic_kernel::refusal::UNAUTHORIZED)
    );
}

/// Issue #945: the whole in-stream classifier, one row per kind it names.
#[test]
fn in_stream_class_names_every_kind() {
    use crate::provider::{in_stream_class, ErrorClass};
    use fantastic_kernel::refusal::{NOT_FOUND, UNAUTHORIZED};
    let table = [
        ("api_error", ErrorClass::Transient),
        ("overloaded_error", ErrorClass::Transient),
        ("rate_limit_error", ErrorClass::Transient),
        ("timeout_error", ErrorClass::Transient),
        ("server_error", ErrorClass::Transient),
        ("rate_limit_exceeded", ErrorClass::Transient),
        ("service_unavailable_error", ErrorClass::Transient),
        ("authentication_error", ErrorClass::Permanent(UNAUTHORIZED)),
        ("permission_error", ErrorClass::Permanent(UNAUTHORIZED)),
        ("invalid_api_key", ErrorClass::Permanent(UNAUTHORIZED)),
        ("not_found_error", ErrorClass::Permanent(NOT_FOUND)),
        ("model_not_found", ErrorClass::Permanent(NOT_FOUND)),
        ("invalid_request_error", ErrorClass::Pass),
        ("invalid_prompt", ErrorClass::Pass),
        ("something_new", ErrorClass::Pass),
        ("", ErrorClass::Pass),
    ];
    for (kind, want) in table {
        assert_eq!(in_stream_class(kind), want, "{kind:?}");
    }
}

/// The `retrying` statuses of a drained event list.
fn retrying_of(evs: &[Value]) -> Vec<&Value> {
    evs.iter()
        .filter(|v| v["type"] == json!("status") && v["phase"] == json!("retrying"))
        .collect()
}

/// Anthropic's in-stream `event: error` payload, `error` object only.
fn anthropic_error(kind: &str, message: &str) -> Value {
    json!({"type": kind, "message": message})
}

/// ISSUE #945: HTTP 200, some tokens, then an in-stream `api_error`. With
/// `transport_retries: 1` the link retry runs once, the second stream is the answer, and
/// the retry shows as one `retrying` status naming the error plus the `[retry 1/1]` notice.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_in_stream_api_error_is_retried_and_the_pass_answers() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_retrying(&tmp, "rt_instream_ok", 1).await;
    let answer = r#"ANSWER {"name":"done","arguments":{}}"#;
    let s = script(
        &agent,
        vec![
            vec![
                ScriptEvent::Token("par".into()),
                ScriptEvent::Token("tial".into()),
                ScriptEvent::InStream(anthropic_error("api_error", "Internal server error")),
            ],
            pass(answer),
        ],
        Duration::ZERO,
    );
    let mut rx = rebind_backend_inbox(&kernel, &agent);
    let r = send_text(&kernel, &agent, "hello").await;
    assert_eq!(r["accepted"], json!(true), "{r}");
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    assert_eq!(s.passes_served(), 2, "one retry");
    assert!(s.request(1).contains("[retry 1/1]"), "{}", s.request(1));
    assert_eq!(
        json!(crate::tests::last_answer(&kernel, &agent).await),
        json!(answer)
    );
    assert!(crate::tests::error_rows(&kernel, &agent).await.is_empty());
    let evs = drain(&mut rx).await;
    let ret = retrying_of(&evs);
    assert_eq!(ret.len(), 1, "{evs:#?}");
    assert_eq!(ret[0]["detail"]["attempt"], json!(1), "{ret:#?}");
    assert_eq!(ret[0]["detail"]["of"], json!(1), "{ret:#?}");
    assert!(
        ret[0]["detail"]["error"]
            .as_str()
            .unwrap_or_default()
            .contains("Internal server error"),
        "{ret:#?}"
    );
}

/// The same stream with `transport_retries: 0`: one request, the pass fails naming the
/// in-stream error, and no `retrying` status is emitted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_in_stream_api_error_with_no_retries_fails_the_pass() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_retrying(&tmp, "rt_instream_off", 0).await;
    let s = script(
        &agent,
        vec![
            vec![
                ScriptEvent::Token("partial".into()),
                ScriptEvent::InStream(anthropic_error("api_error", "Internal server error")),
            ],
            pass(r#"ANSWER {"name":"done","arguments":{}}"#),
        ],
        Duration::ZERO,
    );
    let mut rx = rebind_backend_inbox(&kernel, &agent);
    let _ = send_text(&kernel, &agent, "hello").await;
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    assert_eq!(s.passes_served(), 1, "retries are off");
    let errors = crate::tests::error_rows(&kernel, &agent).await;
    assert!(
        errors.iter().any(|e| e.contains("Internal server error")),
        "{errors:?}"
    );
    let evs = drain(&mut rx).await;
    assert!(retrying_of(&evs).is_empty(), "{evs:#?}");
}

/// An in-stream `invalid_request_error` is this request's own failure: not link-retried
/// even with the budget left.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_in_stream_invalid_request_error_is_not_retried() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_retrying(&tmp, "rt_instream_bad", 2).await;
    let s = script(
        &agent,
        vec![
            vec![
                ScriptEvent::Token("partial".into()),
                ScriptEvent::InStream(anthropic_error(
                    "invalid_request_error",
                    "messages: bad shape",
                )),
            ],
            pass(r#"ANSWER {"name":"done","arguments":{}}"#),
        ],
        Duration::ZERO,
    );
    let mut rx = rebind_backend_inbox(&kernel, &agent);
    let _ = send_text(&kernel, &agent, "hello").await;
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    assert_eq!(s.passes_served(), 1, "a bad request is asked once");
    let errors = crate::tests::error_rows(&kernel, &agent).await;
    assert!(errors.iter().any(|e| e.contains("bad shape")), "{errors:?}");
    let evs = drain(&mut rx).await;
    assert!(retrying_of(&evs).is_empty(), "{evs:#?}");
}

/// E127 case C: an HTTP 400 is not link-retried with the budget left, and a 503 with
/// `transport_retries: 0` is asked once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_400_and_a_503_with_retries_off_are_one_request_each() {
    for (tag, retries, code) in [("rt_400", 2, 400u16), ("rt_503_off", 0, 503)] {
        let tmp = TempDir::new().unwrap();
        let (kernel, agent) = mk_retrying(&tmp, tag, retries).await;
        let s = script(
            &agent,
            (0..4).map(|_| vec![ScriptEvent::HttpFail(code)]).collect(),
            Duration::ZERO,
        );
        let mut rx = rebind_backend_inbox(&kernel, &agent);
        let _ = send_text(&kernel, &agent, "hello").await;
        assert!(
            crate::tests::settle(&kernel).await,
            "the agents never went quiet"
        );
        assert_eq!(s.passes_served(), 1, "HTTP {code}, retries {retries}");
        let evs = drain(&mut rx).await;
        assert!(retrying_of(&evs).is_empty(), "HTTP {code}: {evs:#?}");
    }
}

/// E127 case A's detail: one 503 then an answer. One `retrying` status (attempt 1 of 2,
/// the error naming 503); the `[retry 1/2]` notice row is stored and the first request
/// does not carry it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_503_then_an_answer_shows_the_retry_status_and_stores_the_notice() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_retrying(&tmp, "rt_503_ok", 2).await;
    let answer = r#"ANSWER {"name":"done","arguments":{}}"#;
    let s = script(
        &agent,
        vec![vec![ScriptEvent::HttpFail(503)], pass(answer)],
        Duration::ZERO,
    );
    let mut rx = rebind_backend_inbox(&kernel, &agent);
    let _ = send_text(&kernel, &agent, "hello").await;
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    assert_eq!(s.passes_served(), 2);
    assert!(!s.request(0).contains("[retry 1/2]"), "{}", s.request(0));
    assert!(s.request(1).contains("[retry 1/2]"), "{}", s.request(1));
    assert_eq!(
        json!(crate::tests::last_answer(&kernel, &agent).await),
        json!(answer)
    );
    let evs = drain(&mut rx).await;
    let ret = retrying_of(&evs);
    assert_eq!(ret.len(), 1, "{evs:#?}");
    assert_eq!(ret[0]["detail"]["attempt"], json!(1), "{ret:#?}");
    assert_eq!(ret[0]["detail"]["of"], json!(2), "{ret:#?}");
    assert!(
        ret[0]["detail"]["error"]
            .as_str()
            .unwrap_or_default()
            .contains("503"),
        "{ret:#?}"
    );
    let rows = crate::tests::history_of(&kernel, &agent)
        .await
        .expect("history");
    assert!(
        rows.iter()
            .any(|r| r["kind"] == "notice" && r.to_string().contains("[retry 1/2]")),
        "{rows:#?}"
    );
}

// ─── the wait a server states (#1320) ───────────────────────────────────────────────

const ANSWER: &str = r#"ANSWER {"name":"done","arguments":{}}"#;

/// A 429 that states a wait longer than the backoff is asked again only after that wait:
/// one `retrying` status, the second request the answer.
#[tokio::test(start_paused = true)] // the wait is the subject: the paused clock passes it with no real seconds
async fn a_stated_wait_longer_than_the_backoff_is_waited_out() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_retrying(&tmp, "rt_after_long", 1).await;
    let s = script(
        &agent,
        vec![vec![ScriptEvent::HttpFailAfter(429, "40")], pass(ANSWER)],
        Duration::ZERO,
    );
    let mut rx = rebind_backend_inbox(&kernel, &agent);
    let started = tokio::time::Instant::now();
    let _ = send_text(&kernel, &agent, "hello").await;
    let waited = started.elapsed();
    assert_eq!(s.passes_served(), 2);
    assert!(
        (Duration::from_secs(40)..Duration::from_secs(60)).contains(&waited),
        "waited {waited:?}"
    );
    assert_eq!(
        json!(crate::tests::last_answer(&kernel, &agent).await),
        json!(ANSWER)
    );
    let evs = drain(&mut rx).await;
    assert_eq!(retrying_of(&evs).len(), 1, "{evs:#?}");
}

/// A stated wait shorter than the backoff, or none, changes nothing: the retry follows
/// its backoff (a few milliseconds in tests).
#[tokio::test(start_paused = true)] // the wait is the subject: the paused clock passes it with no real seconds
async fn a_stated_wait_shorter_than_the_backoff_leaves_the_backoff() {
    for first in [
        ScriptEvent::HttpFailAfter(429, "0"),
        ScriptEvent::HttpFail(429),
        ScriptEvent::HttpFailAfter(429, "soon"),
    ] {
        let tmp = TempDir::new().unwrap();
        let (kernel, agent) = mk_retrying(&tmp, "rt_after_short", 1).await;
        let s = script(&agent, vec![vec![first], pass(ANSWER)], Duration::ZERO);
        let started = tokio::time::Instant::now();
        let _ = send_text(&kernel, &agent, "hello").await;
        let waited = started.elapsed();
        assert_eq!(s.passes_served(), 2);
        assert!(waited < Duration::from_secs(2), "waited {waited:?}");
    }
}

/// A stated wait over the limit is not waited out: one request, no `retrying`, and the
/// pass fails with the endpoint's error, at once.
#[tokio::test(start_paused = true)] // the wait is the subject: the paused clock passes it with no real seconds
async fn a_stated_wait_over_the_limit_fails_the_pass_at_once() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_retrying(&tmp, "rt_after_over", 3).await;
    let s = script(
        &agent,
        vec![vec![ScriptEvent::HttpFailAfter(429, "121")], pass(ANSWER)],
        Duration::ZERO,
    );
    let mut rx = rebind_backend_inbox(&kernel, &agent);
    let started = tokio::time::Instant::now();
    let _ = send_text(&kernel, &agent, "hello").await;
    let waited = started.elapsed();
    assert_eq!(s.passes_served(), 1, "nothing is asked again");
    assert!(waited < Duration::from_secs(2), "waited {waited:?}");
    let errors = crate::tests::error_rows(&kernel, &agent).await;
    assert!(errors.iter().any(|e| e.contains("HTTP 429")), "{errors:?}");
    let evs = drain(&mut rx).await;
    assert!(retrying_of(&evs).is_empty(), "{evs:#?}");
    let last = evs.last().expect("an ending status");
    assert_eq!(last["phase"], json!("failed"), "{evs:#?}");
    assert!(
        last["detail"]["error"]
            .as_str()
            .unwrap_or_default()
            .contains("HTTP 429"),
        "{last:#?}"
    );
}

/// With retries off a stated wait is not waited: one request, the pass fails at once.
#[tokio::test(start_paused = true)] // the wait is the subject: the paused clock passes it with no real seconds
async fn a_stated_wait_with_retries_off_is_not_waited() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_retrying(&tmp, "rt_after_off", 0).await;
    let s = script(
        &agent,
        vec![vec![ScriptEvent::HttpFailAfter(429, "40")], pass(ANSWER)],
        Duration::ZERO,
    );
    let started = tokio::time::Instant::now();
    let _ = send_text(&kernel, &agent, "hello").await;
    assert_eq!(s.passes_served(), 1);
    assert!(started.elapsed() < Duration::from_secs(2));
}

/// Each stated wait uses one retry: two 429s with `transport_retries: 1` are two requests,
/// one wait, and the pass fails.
#[tokio::test(start_paused = true)] // the wait is the subject: the paused clock passes it with no real seconds
async fn each_stated_wait_uses_one_retry() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_retrying(&tmp, "rt_after_bound", 1).await;
    let s = script(
        &agent,
        (0..6)
            .map(|_| vec![ScriptEvent::HttpFailAfter(429, "30")])
            .collect(),
        Duration::ZERO,
    );
    let started = tokio::time::Instant::now();
    let _ = send_text(&kernel, &agent, "hello").await;
    let waited = started.elapsed();
    assert_eq!(s.passes_served(), 2, "1 + transport_retries");
    assert!(
        (Duration::from_secs(30)..Duration::from_secs(50)).contains(&waited),
        "one wait: {waited:?}"
    );
}

/// A `stop` during the wait ends the pass at once: nothing waits the rest out, and no
/// request follows when the stated time has passed.
#[tokio::test(start_paused = true)] // the wait is the subject: the paused clock passes it with no real seconds
async fn a_stop_during_a_stated_wait_ends_the_pass_at_once() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_retrying(&tmp, "rt_after_stop", 2).await;
    let s = script(
        &agent,
        vec![vec![ScriptEvent::HttpFailAfter(429, "100")], pass(ANSWER)],
        Duration::ZERO,
    );
    let mut rx = rebind_backend_inbox(&kernel, &agent);
    let started = tokio::time::Instant::now();
    let (k, a) = (Arc::clone(&kernel), agent.clone());
    let sent = tokio::spawn(async move {
        fantastic_kernel::test_support::send_settled(
            &k,
            vec![Item::new(
                a,
                json!({"type": "send", "text": "hello", "client_id": "c_retry"}),
            )],
        )
        .await
    });
    // the wait has begun once `retrying` is said
    loop {
        let p = rx.recv().await.expect("the agent's events").into_payload();
        if p["type"] == json!("status") && p["phase"] == json!("retrying") {
            break;
        }
    }
    let stop = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(agent.clone(), json!({"type": "stop"}))],
    )
    .await
    .remove(0)
    .result;
    assert!(stop.get("error").is_none(), "{stop}");
    let _ = sent.await;
    assert!(crate::tests::settle(&kernel).await);
    let stopped_after = started.elapsed();
    assert!(
        stopped_after < Duration::from_secs(100),
        "the stop waited the stated time out: {stopped_after:?}"
    );
    let state = crate::state::state_for(&kernel, &agent);
    assert!(
        state.current_meta.lock().unwrap().is_none(),
        "the pass is over"
    );
    // the stated time passes: nothing is asked again
    tokio::time::sleep(Duration::from_secs(200)).await;
    assert!(crate::tests::settle(&kernel).await);
    assert_eq!(s.passes_served(), 1, "a stopped pass was retried");
}
