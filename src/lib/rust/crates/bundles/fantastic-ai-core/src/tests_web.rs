//! The chat's web side (`crate::web`): `web_call {payload}` from its renderer answers as the
//! chat's own verb, or sends the person's questions on to `user` as the chat; any other type
//! is refused. A child of `tests`, so it drives the same harness.

use super::*;

async fn call(kernel: &Arc<Kernel>, target: &str, payload: Value) -> Value {
    fantastic_kernel::test_support::send_settled(kernel, vec![Item::new(AgentId::from(target), payload)])
        .await
        .remove(0)
        .result
}

/// `web_call {payload}` on the chat, as the operator (the page's transport, in a test).
async fn web(kernel: &Arc<Kernel>, chat: &AgentId, payload: Value) -> Value {
    call(kernel, chat.as_str(), json!({"type": "web_call", "payload": payload})).await
}

/// `payload` to `target` as `who`: what the chat's forward sends.
async fn as_agent(kernel: &Arc<Kernel>, who: &AgentId, target: &str, payload: Value) -> Value {
    fantastic_kernel::test_support::as_agent(
        who.clone(),
        fantastic_kernel::test_support::settled(kernel, vec![Item::new(AgentId::from(target), payload)]),
    )
    .await
    .remove(0)
    .result
}

#[tokio::test]
async fn web_call_reflect_history_rows_status_answer_like_their_verbs() {
    let tmp = TempDir::new().unwrap();
    // no message sent: nothing runs, so each read answers the same twice
    let (kernel, chat) = mk_kernel(&tmp, "web_reads").await;
    for p in [
        json!({"type": "reflect"}),
        json!({"type": "history"}),
        json!({"type": "history", "after": 0}),
        json!({"type": "rows", "limit": 200}),
        json!({"type": "status", "client_id": "t1"}),
    ] {
        let direct = call(&kernel, chat.as_str(), p.clone()).await;
        assert_eq!(web(&kernel, &chat, p.clone()).await, direct, "{p}");
    }
}

#[tokio::test]
async fn web_call_send_answers_like_send() {
    let tmp = TempDir::new().unwrap();
    let (kernel, chat) = mk_kernel(&tmp, "web_send").await;
    let r = web(&kernel, &chat, json!({"type": "send", "text": "from the page", "client_id": "web_t"})).await;
    assert_eq!(r["accepted"], json!(true), "{r}");
    assert_eq!(r["client_id"], json!("web_t"), "{r}");
    let direct = call(&kernel, chat.as_str(), json!({"type": "send", "text": "direct", "client_id": "web_t"})).await;
    let keys = |v: &Value| v.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()).unwrap_or_default();
    assert_eq!(keys(&r), keys(&direct), "{r} / {direct}");
    // the send's own arguments are checked as the verb checks them
    let bad = web(&kernel, &chat, json!({"type": "send"})).await;
    let bad_direct = call(&kernel, chat.as_str(), json!({"type": "send"})).await;
    assert_eq!(bad, bad_direct);
    assert!(bad.get("error").is_some(), "{bad}");
}

#[tokio::test]
async fn web_call_stop_answers_like_stop() {
    let tmp = TempDir::new().unwrap();
    let (kernel, chat) = mk_kernel(&tmp, "web_stop").await;
    let direct = call(&kernel, chat.as_str(), json!({"type": "stop"})).await;
    assert_eq!(web(&kernel, &chat, json!({"type": "stop"})).await, direct);
}

#[tokio::test]
async fn web_call_context_clear_answers_like_context_clear() {
    let tmp = TempDir::new().unwrap();
    let (kernel, chat) = mk_kernel(&tmp, "web_clear").await;
    let direct = call(&kernel, chat.as_str(), json!({"type": "context_clear", "why": "direct"})).await;
    let r = web(&kernel, &chat, json!({"type": "context_clear", "why": "cleared from the chat"})).await;
    let keys = |v: &Value| v.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()).unwrap_or_default();
    assert_eq!(keys(&r), keys(&direct), "{r} / {direct}");
}

#[tokio::test]
async fn web_call_inquiries_answers_like_users_inquiries_for_this_chat() {
    let tmp = TempDir::new().unwrap();
    let (kernel, chat) = mk_kernel(&tmp, "web_inq").await;
    let r = web(&kernel, &chat, json!({"type": "inquiries"})).await;
    let direct = as_agent(&kernel, &chat, crate::web::PERSON, json!({"type": "inquiries", "asker": chat.as_str()})).await;
    assert_eq!(r, direct, "sent on as the chat, for its own questions");
    // it lists this chat's questions only: no field picks another asker
    let other = web(&kernel, &chat, json!({"type": "inquiries", "asker": "someone"})).await;
    assert_eq!((other["reason"].as_str(), other["arg"].as_str()), (Some("bad_arg"), Some("asker")), "{other}");
}

#[tokio::test]
async fn web_call_answer_inquiry_answers_like_users_answer_inquiry() {
    let tmp = TempDir::new().unwrap();
    let (kernel, chat) = mk_kernel(&tmp, "web_ans").await;
    let r = web(&kernel, &chat, json!({"type": "answer_inquiry", "re": 7, "answer": "yes"})).await;
    let direct = as_agent(&kernel, &chat, crate::web::PERSON, json!({"type": "answer_inquiry", "re": 7, "answer": "yes"})).await;
    assert_eq!(r, direct, "sent on as the chat");
    let missing = web(&kernel, &chat, json!({"type": "answer_inquiry", "re": 7})).await;
    assert_eq!((missing["reason"].as_str(), missing["arg"].as_str()), (Some("missing_arg"), Some("answer")), "{missing}");
    let extra = web(&kernel, &chat, json!({"type": "answer_inquiry", "re": 7, "answer": "y", "asker": "x"})).await;
    assert_eq!((extra["reason"].as_str(), extra["arg"].as_str()), (Some("bad_arg"), Some("asker")), "{extra}");
}

/// The chat's own model never answers the question it asked the person.
#[tokio::test]
async fn web_call_answer_inquiry_from_the_chat_itself_is_refused() {
    let tmp = TempDir::new().unwrap();
    let (kernel, chat) = mk_kernel(&tmp, "web_self").await;
    let r = as_agent(
        &kernel,
        &chat,
        chat.as_str(),
        json!({"type": "web_call", "payload": {"type": "answer_inquiry", "re": 1, "answer": "yes"}}),
    )
    .await;
    assert_eq!(r["reason"], json!("unauthorized"), "{r}");
}

#[tokio::test]
async fn web_call_unknown_type_is_refused() {
    let tmp = TempDir::new().unwrap();
    let (kernel, chat) = mk_kernel(&tmp, "web_unknown").await;
    for ty in ["fork", "web_call", "embed", "context_forget"] {
        let r = web(&kernel, &chat, json!({"type": ty})).await;
        assert_eq!(r["reason"], json!("unhandled"), "{ty}: {r}");
        for known in crate::web::known() {
            assert!(r["hint"].as_str().unwrap_or_default().contains(known), "{ty}: the hint lists {known}: {r}");
        }
    }
    // a payload with no type is refused by the declaration
    let r = call(&kernel, chat.as_str(), json!({"type": "web_call", "payload": {}})).await;
    assert!(r.get("error").is_some(), "{r}");
}
