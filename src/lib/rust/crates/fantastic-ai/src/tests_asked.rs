//! THE PERSON'S QUESTIONS (#1260) over the harness: the chat's own `inquiry` is accepted
//! with the question, listed by its `inquiries` and published on its inbox; a message
//! from another sender with that `re` closes it; a boot reads the open ones back from the
//! history; a fold leaves an open one in the view. A child of `tests`, so it drives the
//! same harness.

use super::*;
use crate::asked::{CLOSED, OPENED};
use crate::grammar::Grammar;
use crate::route::header;

/// `payload` to `target` as `who`.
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

async fn call(kernel: &Arc<Kernel>, target: &AgentId, payload: Value) -> Value {
    fantastic_kernel::test_support::send_settled(kernel, vec![Item::new(target.clone(), payload)])
        .await
        .remove(0)
        .result
}

/// The `inquiry_opened` / `inquiry_closed` events on the chat's inbox, drained.
fn asked_events(rx: &mut fantastic_kernel::inbox::InboxReceiver) -> Vec<Value> {
    let mut out = Vec::new();
    while let Some(v) = rx.try_recv() {
        let p = v.into_payload();
        let ty = p.get("type").and_then(Value::as_str).unwrap_or("");
        if ty == OPENED || ty == CLOSED {
            out.push(p);
        }
    }
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_chats_own_inquiry_is_held_listed_and_closed_by_the_answer_with_its_re() {
    let tmp = TempDir::new().unwrap();
    let (kernel, chat) = mk_kernel(&tmp, "asked_own").await;
    let mut rx = rebind_backend_inbox(&kernel, &chat);
    let r = as_agent(
        &kernel,
        &chat,
        chat.as_str(),
        json!({"type": "inquiry", "text": " which colour? ", "kind": "single",
               "options": ["red", "blue"], "reply_client_id": "c1"}),
    )
    .await;
    assert_eq!(r["accepted"], json!(true), "{r}");
    let re = r["re"].as_i64().expect("the question's re");
    assert_eq!(
        (r["text"].as_str(), r["kind"].as_str(), &r["options"]),
        (
            Some("which colour?"),
            Some("single"),
            &json!(["red", "blue"])
        ),
        "the reply carries the question: {r}"
    );
    let list = call(&kernel, &chat, json!({"type": "inquiries"})).await;
    let qs = list["inquiries"].as_array().expect("a list");
    assert_eq!(qs.len(), 1, "{list}");
    assert_eq!(
        (qs[0]["re"].as_i64(), qs[0]["asker"].as_str()),
        (Some(re), Some(chat.as_str()))
    );
    assert!(qs[0]["ts"].as_f64().is_some(), "{list}");
    assert_eq!(
        asked_events(&mut rx),
        vec![
            json!({"type": OPENED, "re": re, "asker": chat.as_str(), "holder": chat.as_str(), "source": chat.as_str(), "open": 1})
        ]
    );
    // nothing else holds it: no pass ran for it
    assert!(crate::route::inquiry_askers(&kernel, chat.as_str()).is_empty());

    // a message with another `re` answers nothing
    // another sender that holds a line on the chat, as the page's leg does
    let page = add_peer(&kernel, &tmp, &chat).await;
    let other = as_agent(
        &kernel,
        &page,
        chat.as_str(),
        json!({"type": "send", "text": "hello", "client_id": "tab", "re": re + 1000}),
    )
    .await;
    assert_eq!(other["accepted"], json!(true), "{other}");
    assert_eq!(crate::asked::held(&kernel, &chat).len(), 1);

    // THE ANSWER: a message from the page with the question's `re`
    let a = as_agent(
        &kernel,
        &page,
        chat.as_str(),
        json!({"type": "send", "text": "blue", "client_id": "tab", "re": re}),
    )
    .await;
    assert_eq!(a["accepted"], json!(true), "{a}");
    let list = call(&kernel, &chat, json!({"type": "inquiries"})).await;
    assert_eq!(list["inquiries"], json!([]), "{list}");
    assert_eq!(
        asked_events(&mut rx),
        vec![
            json!({"type": CLOSED, "re": re, "asker": chat.as_str(), "holder": chat.as_str(), "source": chat.as_str(), "open": 0})
        ]
    );
}

/// Two screens answer one question at the same instant: the chat takes one answer, refuses the
/// other, and a later one too. Only the taken one is in its history.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn of_two_answers_at_once_the_chat_takes_one() {
    let tmp = TempDir::new().unwrap();
    let (kernel, chat) = mk_kernel(&tmp, "asked_twice").await;
    let page = add_peer(&kernel, &tmp, &chat).await;
    for round in 0..20 {
        let ask =
            json!({"type": "inquiry", "text": format!("colour {round}?"), "reply_client_id": "c1"});
        let r = as_agent(&kernel, &chat, chat.as_str(), ask).await;
        let re = r["re"].as_i64().expect("the question's re");
        let answer = |text: String| {
            as_agent(
                &kernel,
                &page,
                chat.as_str(),
                json!({"type": "send", "text": text, "client_id": "tab", "re": re}),
            )
        };
        let (a, b) = tokio::join!(
            answer(format!("blue {round}")),
            answer(format!("red {round}"))
        );
        let (won, lost, kept, gone) = if a["accepted"] == json!(true) {
            (a, b, "blue", "red")
        } else {
            (b, a, "red", "blue")
        };
        assert_eq!(won["accepted"], json!(true), "{won}");
        assert_eq!(
            (lost["reason"].as_str(), lost["arg"].as_str()),
            (Some("not_found"), Some("re")),
            "{lost}"
        );
        let late = answer(format!("green {round}")).await;
        assert_eq!(late["reason"], json!("not_found"), "{late}");
        assert!(crate::asked::held(&kernel, &chat).is_empty());
        let rows = call(&kernel, &chat, json!({"type": "rows"}))
            .await
            .to_string();
        assert!(rows.contains(&format!("{kept} {round}")), "{rows}");
        for no in [gone, "green"] {
            assert!(!rows.contains(&format!("{no} {round}")), "{rows}");
        }
    }
}

/// An answer the chat could not take (its image is refused) leaves the question open for the next.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_answer_leaves_the_question_open() {
    let tmp = TempDir::new().unwrap();
    let (kernel, chat) = mk_kernel(&tmp, "asked_refused").await;
    let page = add_peer(&kernel, &tmp, &chat).await;
    let ask = json!({"type": "inquiry", "text": "which?", "reply_client_id": "c1"});
    let r = as_agent(&kernel, &chat, chat.as_str(), ask).await;
    let re = r["re"].as_i64().expect("the question's re");
    let send = json!({"type": "send", "text": "this", "client_id": "tab", "re": re});
    let mut bad = send.clone();
    bad["images"] = json!(["/nowhere/at/all.png"]);
    let r = as_agent(&kernel, &page, chat.as_str(), bad).await;
    assert!(r["error"].is_string(), "{r}");
    assert_eq!(crate::asked::held(&kernel, &chat).len(), 1);
    let r = as_agent(&kernel, &page, chat.as_str(), send).await;
    assert_eq!(r["accepted"], json!(true), "{r}");
    assert!(crate::asked::held(&kernel, &chat).is_empty());
}

/// The reply row the chat writes to itself for its own `inquiry` under `re`.
fn asked_row(own: &str, re: i64, text: &str) -> Value {
    let tag = header::reply_head(
        Grammar::shipped(),
        &re.to_string(),
        (own, "inquiry"),
        None,
        None,
        None,
    );
    json!({"role": "user", "parent": null,
           "content": format!("{tag}\n{}", json!({"accepted": true, "re": re, "text": text, "kind": "text", "request_id": null})),
           "attributes": {"source": own, "ts": 100.0}})
}

/// A message `from` wrote to the chat, answering `re`.
fn answer_row(from: &str, re: i64, text: &str) -> Value {
    let head = header::from_head(Grammar::shipped(), from, &[], None, Some(re), &[]);
    json!({"role": "user", "parent": null, "content": format!("{head}\n{text}"),
           "attributes": {"source": from}})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn at_boot_the_chat_reads_its_open_questions_back_from_its_history() {
    let tmp = TempDir::new().unwrap();
    let (kernel, chat) = mk_kernel(&tmp, "asked_boot").await;
    let own = chat.as_str();
    let (a, b) = (kernel.mint_id(), kernel.mint_id());
    put_row(&kernel, &chat, asked_row(own, a, "first?")).await;
    put_row(&kernel, &chat, asked_row(own, b, "second?")).await;
    // more rows after them than one page of the boot's read
    for k in 0..300 {
        put_row(
            &kernel,
            &chat,
            json!({"role": "assistant", "parent": null, "content": format!("step {k}")}),
        )
        .await;
    }
    put_row(&kernel, &chat, answer_row("page_leg", a, "yes")).await;
    crate::state::drop_state(&kernel, &chat);
    let mut rx = rebind_backend_inbox(&kernel, &chat);
    let r = call(&kernel, &chat, json!({"type": "boot"})).await;
    assert!(r.is_null(), "{r}");
    let held = crate::asked::held(&kernel, &chat);
    assert_eq!(held.len(), 1, "{held:?}");
    assert_eq!(
        (
            held[0]["re"].as_i64(),
            held[0]["text"].as_str(),
            &held[0]["ts"]
        ),
        (Some(b), Some("second?"), &json!(100.0))
    );
    assert_eq!(
        asked_events(&mut rx),
        vec![
            json!({"type": OPENED, "re": b, "asker": own, "holder": own, "source": own, "open": 1})
        ],
        "a follower that missed the restart has it"
    );
    // the first one keeps its answer over the restart
    let page = add_peer(&kernel, &tmp, &chat).await;
    let again = json!({"type": "send", "text": "no", "client_id": "tab", "re": a});
    let r = as_agent(&kernel, &page, own, again).await;
    assert_eq!(
        (r["reason"].as_str(), r["arg"].as_str()),
        (Some("not_found"), Some("re")),
        "{r}"
    );
}
