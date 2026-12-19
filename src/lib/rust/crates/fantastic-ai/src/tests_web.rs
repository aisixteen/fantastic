//! The chat's web side (`crate::web`): its `inquiries` sends the person's questions on to
//! `user` as the chat, for this chat's own questions only. A child of `tests`, so it drives
//! the same harness.

use super::*;

async fn call(kernel: &Arc<Kernel>, target: &str, payload: Value) -> Value {
    fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(AgentId::from(target), payload)],
    )
    .await
    .remove(0)
    .result
}

/// `payload` to `target` as `who`: what the chat's forward sends.
async fn as_agent(kernel: &Arc<Kernel>, who: &AgentId, target: &str, payload: Value) -> Value {
    fantastic_kernel::test_support::as_agent(
        who.clone(),
        fantastic_kernel::test_support::settled(
            kernel,
            vec![Item::new(AgentId::from(target), payload)],
        ),
    )
    .await
    .remove(0)
    .result
}

#[tokio::test]
async fn inquiries_answers_like_users_inquiries_for_this_chat() {
    let tmp = TempDir::new().unwrap();
    let (kernel, chat) = mk_kernel(&tmp, "web_inq").await;
    let r = call(&kernel, chat.as_str(), json!({"type": "inquiries"})).await;
    let direct = as_agent(
        &kernel,
        &chat,
        crate::web::PERSON,
        json!({"type": "inquiries", "asker": chat.as_str()}),
    )
    .await;
    assert_eq!(r, direct, "sent on as the chat, for its own questions");
    // it lists this chat's questions only: no field picks another asker
    let other = call(
        &kernel,
        chat.as_str(),
        json!({"type": "inquiries", "asker": "someone"}),
    )
    .await;
    assert_eq!(
        (other["reason"].as_str(), other["arg"].as_str()),
        (Some("bad_arg"), Some("asker")),
        "{other}"
    );
}
