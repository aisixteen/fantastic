//! KEEP (#641) over the harness: a reply that will fold carries the `keep` call with its
//! id, the call stores a summary and is no action, and the summary stands in for the body
//! once the block folds.

use super::*;
use crate::constants::{AUTOFOLD_AT, KEEP_SUMMARY_MAX};

const DONE: &str = "finished";

/// The chat's own text arrives (a tool reply is delivered by the chat to itself): only
/// what the chat wrote is read for a `[reply to …]` header (#1243).
async fn say(kernel: &Arc<Kernel>, agent: &AgentId, text: &str) {
    let _ = crate::tests::settled(
        kernel,
        fantastic_kernel::test_support::as_agent(
            agent.clone(),
            fantastic_kernel::test_support::send_settled(
                kernel,
                vec![Item::new(
                    agent.clone(),
                    json!({"type": "send", "text": text, "client_id": "probe"}),
                )],
            ),
        ),
    )
    .await;
}

async fn widen(kernel: &Arc<Kernel>, agent: &AgentId) {
    set(kernel, agent, "context_window", json!(1_000_000)).await;
}

async fn set(kernel: &Arc<Kernel>, agent: &AgentId, field: &str, value: Value) {
    let r = fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "update_agent", "id": agent.as_str(), field: value}),
        )],
    )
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
    let s = script(
        &agent,
        vec![pass("THE-SUMMARY"), pass(DONE), pass(DONE)],
        Duration::ZERO,
    );
    say(&kernel, &agent, &large_reply()).await;
    assert!(until_passes(&s, 2).await);
    let first = s.request(1);
    assert!(
        first.contains("THE-SUMMARY") && !first.contains(&"x".repeat(1000)),
        "{}",
        &first[first.len().saturating_sub(600)..]
    );
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    say(&kernel, &agent, "[reply to 10 \u{b7} notes read]\nsmall").await;
    assert!(until_passes(&s, 3).await);
    let stored = fantastic_kernel::test_support::as_agent(
        agent.clone(),
        crate::memory::store_call(&agent, &kernel, json!({"type": "read"})),
    )
    .await
    .expect("read");
    let keeps: Vec<&Value> = stored["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["kind"] == json!("keep"))
        .collect();
    assert_eq!(
        keeps.len(),
        1,
        "one summary, of the large reply only: {keeps:?}"
    );
    assert_eq!(keeps[0]["summary"], json!("THE-SUMMARY"));
}

/// A summary is for the fold: with `caching: none` a large reply is sent whole in the
/// chat's first request, and nothing asks for one before it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_that_folds_nothing_asks_for_no_summary() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "kp_none").await;
    widen(&kernel, &agent).await;
    set(&kernel, &agent, "caching", json!("none")).await;
    let s = script(&agent, vec![pass(DONE), pass(DONE)], Duration::ZERO);
    say(&kernel, &agent, &large_reply()).await;
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    assert_eq!((summary_requests(&s), s.passes_served()), (0, 1));
    assert_eq!(last_message(&s, 0), large_reply());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pass_of_keep_calls_alone_ends_the_work_and_is_not_asked_again() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "kp_alone").await;
    widen(&kernel, &agent).await;
    let s = script(
        &agent,
        vec![pass("S"), pass(keep_call(9, "A NOTE")), pass(DONE)],
        Duration::ZERO,
    );
    say(&kernel, &agent, &large_reply()).await;
    assert!(until_passes(&s, 2).await);
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    // the summary task, then the one chat pass (#1359): its note is a call, nothing asks again
    assert_eq!(s.passes_served(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_keep_beside_text_ends_the_chain() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "kp_done").await;
    widen(&kernel, &agent).await;
    let s = script(
        &agent,
        vec![
            pass("S"),
            pass(format!("{}\n{DONE}", keep_call(9, "A NOTE"))),
        ],
        Duration::ZERO,
    );
    say(&kernel, &agent, &large_reply()).await;
    assert!(until_passes(&s, 2).await);
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    assert_eq!(
        s.passes_served(),
        2,
        "the summary task, then the one chat pass"
    );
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
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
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
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            agent.clone(),
            json!({"type": "recall", "id": id}),
        )],
    )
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
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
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
    let s = script(
        &agent,
        vec![pass("THE-SUMMARY"), pass(DONE)],
        Duration::ZERO,
    );
    say(&kernel, &agent, &large_reply()).await;
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    assert_eq!(
        s.passes_served(),
        0,
        "no request of any kind reached the provider"
    );
    let stored = fantastic_kernel::test_support::as_agent(
        agent.clone(),
        crate::memory::store_call(&agent, &kernel, json!({"type": "read"})),
    )
    .await
    .expect("read");
    let rows = stored["rows"].as_array().unwrap();
    let want = crate::model_format::texts::FAULT_NO_MODEL.replace("{provider}", "prov");
    assert!(
        rows.iter()
            .any(|r| r["content"].as_str().is_some_and(|c| c.contains(&want))),
        "{rows:?}"
    );
    assert!(
        !rows.iter().any(|r| r["kind"] == json!("keep")),
        "no summary was kept"
    );
}

/// A chat's `status` says `no_model` once a pass of it ended for want of a model, and
/// stops saying it when the record names one: before any pass, and with a model, the key
/// is absent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn status_says_no_model_after_a_pass_ended_for_want_of_one_until_one_is_set() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "kp_nomodel_status").await;
    let set = |model: &'static str| {
        let (kernel, agent) = (Arc::clone(&kernel), agent.clone());
        async move {
            let r = fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(
                AgentId::from("kernel_state"),
                json!({"type": "update_agent", "id": agent.as_str(), "model": model, "provider_id": "prov"}),
            )])
            .await
            .remove(0)
            .result;
            assert!(r.get("error").is_none(), "{r}");
        }
    };
    let status = || crate::state::status_snapshot(&kernel, &agent, None);
    set("").await;
    assert!(
        status().get("no_model").is_none(),
        "nothing is known before a pass: {}",
        status()
    );
    let s = script(&agent, vec![pass(DONE)], Duration::ZERO);
    say(&kernel, &agent, "go").await;
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    assert_eq!(s.passes_served(), 0, "the pass ended for want of a model");
    assert_eq!(status()["no_model"], json!(true), "{}", status());
    set("some-model").await;
    assert!(
        status().get("no_model").is_none(),
        "the record names a model now: {}",
        status()
    );
    // the same record as the failed pass had: said again
    set("").await;
    assert_eq!(status()["no_model"], json!(true), "{}", status());
}

/// Each message of a request as JSON, the provider's moving cache flag aside.
fn unflagged(msgs: Vec<Value>) -> Vec<Value> {
    msgs.into_iter()
        .map(|mut m| {
            if let Some(o) = m.as_object_mut() {
                o.remove(crate::caching::CACHE_MARK);
            }
            m
        })
        .collect()
}

/// Wait until the agent's store holds a row whose content contains `needle`.
async fn until_stored(kernel: &Arc<Kernel>, agent: &AgentId, needle: &str) -> bool {
    for _ in 0..200 {
        let stored = fantastic_kernel::test_support::as_agent(
            agent.clone(),
            crate::memory::store_call(agent, kernel, json!({"type": "read"})),
        )
        .await
        .expect("read");
        if stored["rows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["content"].as_str().is_some_and(|c| c.contains(needle)))
        {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    false
}

/// THE CONTEXT IS FROZEN PER PASS (#960): an arrival while the summary request is out is
/// stored at once, is not in the request that pass builds after the summary, and joins the
/// next request after the answer, which extends the previous one byte for byte.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_arrival_during_the_summary_joins_the_next_request_which_extends_the_last() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "kp_mid").await;
    widen(&kernel, &agent).await;
    let s = script(
        &agent,
        vec![pass("THE-SUMMARY"), pass(DONE), pass(DONE)],
        Duration::ZERO,
    );
    let gate = s.hold_next();
    let (k, a) = (Arc::clone(&kernel), agent.clone());
    let first = tokio::spawn(async move { say(&k, &a, &large_reply()).await });
    assert!(until_passes(&s, 1).await, "the summary request went out");
    let (k, a) = (Arc::clone(&kernel), agent.clone());
    let second = tokio::spawn(async move { say(&k, &a, "ARRIVED-MID-SUMMARY").await });
    assert!(
        until_stored(&kernel, &agent, "ARRIVED-MID-SUMMARY").await,
        "the arrival is stored while the summary is held"
    );
    gate.notify_one();
    let _ = first.await;
    let _ = second.await;
    assert!(until_passes(&s, 3).await);
    let r1 = unflagged(s.request_messages(1));
    let r2 = unflagged(s.request_messages(2));
    assert!(
        !s.request(1).contains("ARRIVED-MID-SUMMARY"),
        "the request built after the summary holds no arrival from during it"
    );
    assert!(s.request(2).contains("ARRIVED-MID-SUMMARY"));
    assert_eq!(
        r2[..r1.len()],
        r1[..],
        "the next request extends it byte for byte"
    );
}

// ─── #960: one summary attempt per reply ────────────────────────────────────

/// Every row of the agent's store.
async fn stored(kernel: &Arc<Kernel>, agent: &AgentId) -> Vec<Value> {
    let read = fantastic_kernel::test_support::as_agent(
        agent.clone(),
        crate::memory::store_call(agent, kernel, json!({"type": "read"})),
    )
    .await
    .expect("read");
    read["rows"].as_array().cloned().unwrap_or_default()
}

/// The agent's `keep` rows.
async fn keeps(kernel: &Arc<Kernel>, agent: &AgentId) -> Vec<Value> {
    stored(kernel, agent)
        .await
        .into_iter()
        .filter(|r| r["kind"] == json!("keep"))
        .collect()
}

/// The words a large reply's summary request opens its ask with.
fn ask_head() -> &'static str {
    crate::model_format::texts::KEEP_SUMMARY_ASK
        .split("{budget}")
        .next()
        .unwrap()
}

/// How many summary requests of a large reply the provider served.
fn summary_requests(s: &Arc<MockScript>) -> usize {
    (0..s.passes_served())
        .filter(|n| s.request(*n).contains(ask_head()))
        .count()
}

/// The fold of the large reply as the default type shows it with no summary.
fn plain_marker(agent: &AgentId, id: i64) -> String {
    format!(
        "[reply to 9 · notes read]\n<folded id=\"{id}\" verb=\"read\" from=\"notes\" \
         tokens=\"16004\" head=\"head line\"/> {}",
        default_unfold(agent.as_str(), id)
    )
}

/// Requests `from..` of the chat each extend the one before, byte for byte.
fn each_extends_the_last(s: &Arc<MockScript>, from: usize) {
    for n in from + 1..s.passes_served() {
        let (a, b) = (
            unflagged(s.request_messages(n - 1)),
            unflagged(s.request_messages(n)),
        );
        assert!(
            b.len() >= a.len() && b[..a.len()] == a[..],
            "request {n} does not extend request {}",
            n - 1
        );
    }
}

/// A large reply whose summary answer is `answer`: the reply, then a second message. The
/// summary is asked once, nothing is kept, the fold goes plain and stays so.
async fn a_failed_summary(tag: &str, answer: Vec<ScriptEvent>) {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, tag).await;
    widen(&kernel, &agent).await;
    let s = script(
        &agent,
        vec![answer, pass(DONE), pass(DONE), pass(DONE)],
        Duration::ZERO,
    );
    say(&kernel, &agent, &large_reply()).await;
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    say(&kernel, &agent, "again").await;
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    say(&kernel, &agent, "and again").await;
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    assert_eq!(
        s.passes_served(),
        4,
        "{tag}: one summary request, then three chat requests"
    );
    assert_eq!(summary_requests(&s), 1, "{tag}: the reply is asked once");
    assert!(
        keeps(&kernel, &agent).await.is_empty(),
        "{tag}: a failed summary keeps no row"
    );
    let id = row_id_of(&kernel, &agent).await;
    for n in 1..4 {
        let seen = s.request(n);
        assert!(
            seen.contains(&json_text(&plain_marker(&agent, id))),
            "{tag}: request {n} folds plain: {}",
            &seen[seen.len().saturating_sub(900)..]
        );
        assert!(
            !seen.contains(&"x".repeat(1000)),
            "{tag}: the body stays folded"
        );
    }
    each_extends_the_last(&s, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_empty_summary_keeps_nothing_and_is_not_asked_again() {
    a_failed_summary("kp_empty", pass("")).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_summary_of_blanks_or_dots_or_thinking_only_is_a_failed_attempt() {
    for (tag, answer) in [
        ("kp_blank", " \n\t "),
        ("kp_dots", "..."),
        ("kp_ellipsis", " \u{2026} "),
        (
            "kp_think",
            "<think>The user wants a summary; I will think it through.</think>",
        ),
    ] {
        a_failed_summary(tag, pass(answer)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_summary_request_that_fails_keeps_nothing_and_is_not_asked_again() {
    a_failed_summary(
        "kp_fail",
        vec![ScriptEvent::Fail("the provider broke".into())],
    )
    .await;
    a_failed_summary(
        "kp_link",
        vec![ScriptEvent::TransportFail("the link dropped".into())],
    )
    .await;
}

/// The chat request after an empty summary fails and leaves no answer: the run still
/// remembers it asked, so the next pass sends the fold as it was sent, asking nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_empty_summary_then_a_failed_chat_request_is_not_asked_again() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "kp_empty_fail").await;
    widen(&kernel, &agent).await;
    let s = script(
        &agent,
        vec![
            pass(""),
            vec![ScriptEvent::Fail("the provider broke".into())],
            pass(DONE),
            pass(DONE),
        ],
        Duration::ZERO,
    );
    say(&kernel, &agent, &large_reply()).await;
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    say(&kernel, &agent, "again").await;
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    assert_eq!(summary_requests(&s), 1, "asked once in the run");
    assert!(keeps(&kernel, &agent).await.is_empty());
    let id = row_id_of(&kernel, &agent).await;
    let last = s.passes_served() - 1;
    assert!(
        s.request(last)
            .contains(&json_text(&plain_marker(&agent, id))),
        "the fold goes plain"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_summary_request_has_no_output_cap_and_its_ask_names_the_bound() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "kp_nocap").await;
    widen(&kernel, &agent).await;
    let s = script(
        &agent,
        vec![pass("THE-SUMMARY"), pass(DONE)],
        Duration::ZERO,
    );
    say(&kernel, &agent, &large_reply()).await;
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    assert_eq!(summary_requests(&s), 1);
    assert_eq!(s.cap(0), None, "the summary has room to think");
    let ask = crate::model_format::texts::KEEP_SUMMARY_ASK
        .replace("{budget}", &KEEP_SUMMARY_MAX.to_string());
    assert!(
        s.request(0).contains(&json_text(ask.trim_end())),
        "{}",
        &s.request(0)[..600]
    );
}

/// The large reply is put to its summary as the chat's model reads a reply (#1322).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_summary_request_holds_the_reply_in_the_chats_form() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "kp_form").await;
    widen(&kernel, &agent).await;
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "update_agent", "id": agent.as_str(), "call_form": "xml"}),
        )],
    )
    .await;
    let s = script(
        &agent,
        vec![pass("THE-SUMMARY"), pass(DONE)],
        Duration::ZERO,
    );
    let v = json!({"text": "x".repeat(AUTOFOLD_AT * 4 + 4), "n": 1});
    say(&kernel, &agent, &format!("[reply to 9 · notes read]\n{v}")).await;
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    assert_eq!(summary_requests(&s), 1);
    let read = crate::dialect::by_id("xml")
        .write(crate::dialect::Say::Reply(&v))
        .unwrap();
    let asked = last_message(&s, 0);
    assert!(asked.ends_with(&read), "{}", &asked[..300]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_summary_cut_at_max_tokens_with_text_is_kept() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "kp_cut").await;
    widen(&kernel, &agent).await;
    let s = script(
        &agent,
        vec![
            pass("<think>long thought</think>PART-OF-A-SUMMARY"),
            pass(DONE),
        ],
        Duration::ZERO,
    );
    s.report.lock().unwrap().stop_reason = Some("max_tokens".to_string());
    let summary_gate = s.hold_next();
    let (k, a) = (Arc::clone(&kernel), agent.clone());
    let sent = tokio::spawn(async move { say(&k, &a, &large_reply()).await });
    assert!(until_passes(&s, 1).await, "the summary request went out");
    // the chat request reports a plain end: only the summary stopped at its limit
    let chat_gate = s.hold_next();
    summary_gate.notify_one();
    assert!(until_passes(&s, 2).await, "the chat request went out");
    s.report.lock().unwrap().stop_reason = None;
    chat_gate.notify_one();
    let _ = sent.await;
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    let kept = keeps(&kernel, &agent).await;
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(kept[0]["summary"], json!("PART-OF-A-SUMMARY"));
    assert!(s.request(1).contains("PART-OF-A-SUMMARY"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_large_replies_one_empty_summary_one_good_each_fold_as_first_sent() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "kp_two").await;
    widen(&kernel, &agent).await;
    let body = "x".repeat(AUTOFOLD_AT * 4 + 4);
    let two = format!("[reply to 9 · notes read]\nhead line\n{body}\n\n[reply to 10 · notes read]\nhead two\n{body}");
    let s = script(
        &agent,
        vec![pass(""), pass("GOOD-ONE"), pass(DONE), pass(DONE)],
        Duration::ZERO,
    );
    say(&kernel, &agent, &two).await;
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    say(&kernel, &agent, "again").await;
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    assert_eq!(summary_requests(&s), 2, "each reply asked once");
    assert_eq!(s.passes_served(), 4);
    let kept = keeps(&kernel, &agent).await;
    assert_eq!(kept.len(), 1, "only the good summary is kept: {kept:?}");
    assert_eq!(
        (kept[0]["of"].clone(), kept[0]["summary"].clone()),
        (json!(10), json!("GOOD-ONE"))
    );
    for n in [2, 3] {
        let seen = s.request(n);
        assert!(
            seen.contains("head=\\\"head line\\\""),
            "the first reply folds plain in request {n}"
        );
        assert!(
            seen.contains("GOOD-ONE") && !seen.contains(&"x".repeat(1000)),
            "request {n}"
        );
    }
    each_extends_the_last(&s, 2);
}

/// A `keep` the model writes after a fold was sent is stored, and never changes the fold.
async fn a_late_keep(tag: &str, summary: &str) -> (Arc<MockScript>, Vec<Value>) {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, tag).await;
    widen(&kernel, &agent).await;
    let s = script(
        &agent,
        vec![
            pass(summary),
            pass(format!("{}\n{DONE}", keep_call(9, "LATE-NOTE"))),
            pass(DONE),
            pass(DONE),
        ],
        Duration::ZERO,
    );
    say(&kernel, &agent, &large_reply()).await;
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    say(&kernel, &agent, "again").await;
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    say(&kernel, &agent, "and again").await;
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    assert_eq!(
        s.passes_served(),
        4,
        "{tag}: one summary request, three chat requests"
    );
    let kept = keeps(&kernel, &agent).await;
    assert!(
        kept.iter().any(|r| r["summary"] == json!("LATE-NOTE")),
        "{tag}: the model's keep is stored: {kept:?}"
    );
    for n in 1..4 {
        assert!(
            !s.request(n).contains("LATE-NOTE\""),
            "{tag}: request {n} shows no late keep in the fold"
        );
    }
    each_extends_the_last(&s, 1);
    (s, kept)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_keep_call_after_a_fold_sent_without_a_summary_changes_no_byte() {
    let (s, _) = a_late_keep("kp_late_plain", "").await;
    assert!(
        s.request(3).contains("head=\\\"head line\\\""),
        "the fold stays plain"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_keep_call_after_a_fold_sent_with_its_summary_changes_no_byte() {
    let (s, kept) = a_late_keep("kp_late_kept", "FIRST-SUMMARY").await;
    assert_eq!(kept.len(), 2, "{kept:?}");
    assert!(
        s.request(3).contains("FIRST-SUMMARY"),
        "the fold keeps the summary it was sent with"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_during_the_summary_keeps_nothing_and_the_next_pass_asks_once() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "kp_stop").await;
    widen(&kernel, &agent).await;
    let s = script(
        &agent,
        vec![
            pass("STOPPED-SUMMARY"),
            pass("SECOND-SUMMARY"),
            pass(DONE),
            pass(DONE),
        ],
        Duration::ZERO,
    );
    let gate = s.hold_next();
    let (k, a) = (Arc::clone(&kernel), agent.clone());
    let sent = tokio::spawn(async move { say(&k, &a, &large_reply()).await });
    assert!(until_passes(&s, 1).await, "the summary request went out");
    let stopped = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(agent.clone(), json!({"type": "stop"}))],
    )
    .await
    .remove(0)
    .result;
    assert!(stopped.get("error").is_none(), "{stopped}");
    let _ = sent.await;
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    // its answer is never let through: the stop alone ends the request, which drops the gate
    let end = std::time::Instant::now() + Duration::from_secs(20);
    while Arc::strong_count(&gate) > 1 {
        assert!(
            std::time::Instant::now() < end,
            "the stop left the summary's request running"
        );
        tokio::task::yield_now().await;
    }
    assert_eq!(
        s.passes_served(),
        1,
        "the stop ended the pass: no chat request"
    );
    assert!(
        keeps(&kernel, &agent).await.is_empty(),
        "the answer to a stopped pass is kept nowhere"
    );
    say(&kernel, &agent, "again").await;
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    say(&kernel, &agent, "and again").await;
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    assert_eq!(
        summary_requests(&s),
        2,
        "the next pass asked once more, the one after it not"
    );
    let kept = keeps(&kernel, &agent).await;
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(kept[0]["summary"], json!("SECOND-SUMMARY"));
    assert!(s.request(2).contains("SECOND-SUMMARY"));
    each_extends_the_last(&s, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_while_the_summary_is_out_summarises_the_reply_once_after_it() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "kp_boot").await;
    widen(&kernel, &agent).await;
    let s = script(
        &agent,
        vec![
            pass("LOST-SUMMARY"),
            pass("AFTER-BOOT"),
            pass(DONE),
            pass(DONE),
        ],
        Duration::ZERO,
    );
    let gate = s.hold_next();
    // acked once stored: the pass it wakes is cut by the restart, so nothing waits for it
    let sent = fantastic_kernel::test_support::as_agent(
        agent.clone(),
        fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(
                agent.clone(),
                json!({"type": "send", "text": large_reply(), "client_id": "probe"}),
            )],
        ),
    )
    .await
    .remove(0)
    .result;
    assert_eq!(sent["accepted"], json!(true), "{sent}");
    assert!(until_passes(&s, 1).await, "the summary request went out");
    // a restart: the chat's RAM is gone, its records stay
    crate::state::drop_state(&kernel, &agent);
    gate.notify_one();
    say(&kernel, &agent, "ARRIVED-AFTER-BOOT").await;
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    say(&kernel, &agent, "and again").await;
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    assert_eq!(
        summary_requests(&s),
        2,
        "the held one, then once after the restart"
    );
    let kept = keeps(&kernel, &agent).await;
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(kept[0]["summary"], json!("AFTER-BOOT"));
    assert!(s.request(2).contains("AFTER-BOOT") && s.request(2).contains("ARRIVED-AFTER-BOOT"));
    assert!(
        stored(&kernel, &agent)
            .await
            .iter()
            .any(|r| r["content"].as_str() == Some(large_reply().as_str())),
        "nothing is lost"
    );
    each_extends_the_last(&s, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recall_reply_over_the_fold_size_is_never_summarised() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "kp_recall").await;
    widen(&kernel, &agent).await;
    let s = script(&agent, vec![pass(DONE)], Duration::ZERO);
    let recalled = format!(
        "[reply to 9 · notes recall]\nhead line\n{}",
        "x".repeat(AUTOFOLD_AT * 4 + 4)
    );
    say(&kernel, &agent, &recalled).await;
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    assert_eq!(s.passes_served(), 1, "the chat request only");
    assert_eq!(summary_requests(&s), 0);
    assert!(keeps(&kernel, &agent).await.is_empty());
    assert!(
        s.request(0).contains(&"x".repeat(1000)),
        "the recall reply is sent whole"
    );
}
