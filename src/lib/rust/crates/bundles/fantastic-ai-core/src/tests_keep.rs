//! KEEP (#641) over the harness: a reply that will fold carries the `keep` call with its
//! id, the call stores a summary and is no action, and the summary stands in for the body
//! once the block folds.

use super::*;
use crate::constants::{AUTOFOLD_AT, KEEP_SUMMARY_MAX};

const DONE: &str = "{\"name\":\"done\",\"arguments\":{}}";

async fn say(kernel: &Arc<Kernel>, agent: &AgentId, text: &str) {
    let _ = crate::tests::settled(kernel, fantastic_kernel::test_support::send_settled(kernel, vec![Item::new(
            agent.clone(),
            json!({"type": "send", "text": text, "client_id": "probe"}),
        )]))
        .await;
}

async fn widen(kernel: &Arc<Kernel>, agent: &AgentId) {
    let r = fantastic_kernel::test_support::send_settled(kernel, vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "update_agent", "id": agent.as_str(), "context_window": 1_000_000}),
        )])
        .await
        .remove(0)
        .result;
    assert!(r.get("error").is_none(), "{r}");
}

fn large_reply() -> String {
    format!(
        "[reply to 9 · notes read]\nhead line\n{}",
        "x".repeat(AUTOFOLD_AT * 4 + 4)
    )
}

/// The content of the last message of pass `n`.
fn last_message(s: &Arc<MockScript>, n: usize) -> String {
    let msgs = s.request_messages(n);
    msgs.last().unwrap()["content"]
        .as_str()
        .unwrap()
        .to_string()
}

/// The id of the stored reply row.
async fn row_id_of(kernel: &Arc<Kernel>, agent: &AgentId) -> i64 {
    let stored = fantastic_kernel::test_support::as_agent(
        agent.clone(),
        crate::memory::store_call(agent, kernel, json!({"type": "read"})),
    )
    .await
    .expect("read");
    stored["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["content"].as_str() == Some(large_reply().as_str()))
        .expect("the reply row")["id"]
        .as_i64()
        .unwrap()
}

fn keep_call(id: i64, summary: &str) -> String {
    format!("{{\"name\":\"keep\",\"arguments\":{{\"of\":\"{id}\",\"summary\":\"{summary}\"}}}}")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_large_reply_is_summarised_and_kept_before_its_first_send() {
    // #868: the summary task runs first, its answer is the reply's `keep`, and the first chat
    // request already shows the fold with it; a small reply is never summarised
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "kp_mark").await;
    widen(&kernel, &agent).await;
    let s = script(&agent, vec![pass("THE-SUMMARY"), pass(DONE), pass(DONE)], Duration::ZERO);
    say(&kernel, &agent, &large_reply()).await;
    assert!(until_passes(&s, 2).await);
    let first = s.request(1);
    assert!(first.contains("THE-SUMMARY") && !first.contains(&"x".repeat(1000)), "{}", &first[first.len().saturating_sub(600)..]);
    assert!(crate::tests::settle(&kernel).await, "the agents never went quiet");
    say(&kernel, &agent, "[reply to 10 \u{b7} notes read]\nsmall").await;
    assert!(until_passes(&s, 3).await);
    let stored = fantastic_kernel::test_support::as_agent(
        agent.clone(),
        crate::memory::store_call(&agent, &kernel, json!({"type": "read"})),
    )
    .await
    .expect("read");
    let keeps: Vec<&Value> = stored["rows"].as_array().unwrap().iter().filter(|r| r["kind"] == json!("keep")).collect();
    assert_eq!(keeps.len(), 1, "one summary, of the large reply only: {keeps:?}");
    assert_eq!(keeps[0]["summary"], json!("THE-SUMMARY"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pass_of_keep_calls_alone_is_a_pass_with_no_call() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "kp_alone").await;
    widen(&kernel, &agent).await;
    let s = script(
        &agent,
        vec![pass("S"), pass(keep_call(9, "A NOTE")), pass(DONE)],
        Duration::ZERO,
    );
    say(&kernel, &agent, &large_reply()).await;
    assert!(until_passes(&s, 3).await);
    assert!(
        last_message(&s, 2).contains("[no call was dispatched]"),
        "{}",
        last_message(&s, 2)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_keep_beside_a_done_ends_the_chain() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "kp_done").await;
    widen(&kernel, &agent).await;
    let s = script(
        &agent,
        vec![pass("S"), pass(format!("{}\n{DONE}", keep_call(9, "A NOTE")))],
        Duration::ZERO,
    );
    say(&kernel, &agent, &large_reply()).await;
    assert!(until_passes(&s, 2).await);
    assert!(crate::tests::settle(&kernel).await, "the agents never went quiet");
    assert_eq!(s.passes_served(), 2, "the summary task, then the one chat pass");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_summary_folds_the_body_from_the_first_send_and_recall_returns_it_whole() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "kp_fold").await;
    widen(&kernel, &agent).await;
    let s = script(
        &agent,
        vec![pass("WHAT-IS-NEEDED"), pass(DONE), pass(DONE)],
        Duration::ZERO,
    );
    say(&kernel, &agent, &large_reply()).await;
    assert!(until_passes(&s, 2).await);
    assert!(crate::tests::settle(&kernel).await, "the agents never went quiet");
    say(&kernel, &agent, "again").await;
    assert!(until_passes(&s, 3).await);
    let id = row_id_of(&kernel, &agent).await;
    let marker = format!(
        "[reply to 9 · notes read]\n<folded id=\"{id}\" verb=\"read\" from=\"notes\" \
         tokens=\"16004\"/> {}\nWHAT-IS-NEEDED",
        default_unfold(agent.as_str(), id)
    );
    for n in [1, 2] {
        let seen = s.request(n);
        assert!(
            seen.contains(&json_text(&marker)),
            "request {n}: {}",
            &seen[seen.len().saturating_sub(900)..]
        );
        assert!(!seen.contains(&"x".repeat(1000)));
    }
    let r = fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(
            agent.clone(),
            json!({"type": "recall", "id": id}),
        )])
        .await
        .remove(0)
        .result;
    assert_eq!(r["messages"][0]["content"], json!(large_reply()), "{r}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_over_cap_summary_folds_to_the_plain_anchor() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "kp_cap").await;
    widen(&kernel, &agent).await;
    let long = "y".repeat(KEEP_SUMMARY_MAX * 4 + 4);
    let s = script(
        &agent,
        vec![pass(format!("{}\n{DONE}", keep_call(9, &long))), pass(DONE)],
        Duration::ZERO,
    );
    say(&kernel, &agent, &large_reply()).await;
    assert!(until_passes(&s, 1).await);
    assert!(crate::tests::settle(&kernel).await, "the agents never went quiet");
    say(&kernel, &agent, "again").await;
    assert!(until_passes(&s, 2).await);
    let id = row_id_of(&kernel, &agent).await;
    let seen = s.request(1);
    let marker = format!(
        "[reply to 9 · notes read]\n<folded id=\"{id}\" verb=\"read\" from=\"notes\" \
         tokens=\"16004\" head=\"head line\"/> {}",
        default_unfold(agent.as_str(), id)
    );
    assert!(
        seen.contains(&json_text(&marker)),
        "{}",
        &seen[seen.len().saturating_sub(900)..]
    );
    assert!(!seen.contains(&json_text(&format!("{marker}\ny"))));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_keep_for_an_unknown_id_is_refused_with_an_error() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "kp_unknown").await;
    let s = script(
        &agent,
        vec![
            pass(format!("{}\n{DONE}", keep_call(424_242, "note"))),
            pass(DONE),
        ],
        Duration::ZERO,
    );
    say(&kernel, &agent, "go").await;
    assert!(until_passes(&s, 2).await);
    assert!(
        last_message(&s, 1).contains("keep: there is no reply with id 424242"),
        "{}",
        last_message(&s, 1)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_with_no_model_does_no_work_before_its_pass_not_even_a_summary() {
    // no model, no work: the large reply is neither summarised nor sent, the pass fails
    // with NoModel, and the provider gets no request at all
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "kp_nomodel").await;
    widen(&kernel, &agent).await;
    let r = fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "update_agent", "id": agent.as_str(), "model": "", "provider_id": "prov"}),
        )])
        .await
        .remove(0)
        .result;
    assert!(r.get("error").is_none(), "{r}");
    let s = script(&agent, vec![pass("THE-SUMMARY"), pass(DONE)], Duration::ZERO);
    say(&kernel, &agent, &large_reply()).await;
    assert!(crate::tests::settle(&kernel).await, "the agents never went quiet");
    assert_eq!(s.passes_served(), 0, "no request of any kind reached the provider");
    let stored = fantastic_kernel::test_support::as_agent(
        agent.clone(),
        crate::memory::store_call(&agent, &kernel, json!({"type": "read"})),
    )
    .await
    .expect("read");
    let rows = stored["rows"].as_array().unwrap();
    let want = crate::model_format::texts::FAULT_NO_MODEL.replace("{provider}", "prov");
    assert!(rows.iter().any(|r| r["content"].as_str().is_some_and(|c| c.contains(&want))), "{rows:?}");
    assert!(!rows.iter().any(|r| r["kind"] == json!("keep")), "no summary was kept");
}
