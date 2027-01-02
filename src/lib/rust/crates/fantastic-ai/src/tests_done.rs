//! `done` AND THE QUESTION ABOUT AN ANSWER WITH NO CALL (#1527): `done` says that the task is
//! completed; an answer with text and neither a call nor `done` is asked about once in its
//! pass, and it stands when nothing is added to it.

use super::*;

const SAYS: &str = "I am starting the check now.";
const DONE: &str = r#"{"name":"done","arguments":{}}"#;

fn reflect() -> String {
    call_envelope("kernel", json!({"type": "reflect", "tree": "none"}), None)
}

/// An agent whose script answers the question itself, sent one message and run until it rests:
/// its script, its conversation and what its page was told.
async fn run(
    tag: &str,
    passes: Vec<Vec<ScriptEvent>>,
) -> (Arc<MockScript>, Vec<Value>, Vec<Value>) {
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_kernel(&tmp, tag).await;
    let s = script(&a, passes, Duration::ZERO);
    s.answer_about();
    let mut rx = rebind_backend_inbox(&kernel, &a);
    say(&kernel, &a).await;
    (s, conversation(&kernel, &a).await, drain(&mut rx).await)
}

async fn say(kernel: &Arc<Kernel>, a: &AgentId) {
    let _ = fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(
            a.clone(),
            json!({"type": "send", "client_id": "tab", "text": "go"}),
        )],
    )
    .await;
    assert!(settle(kernel).await, "the agent never went quiet");
}

/// The texts of the stored answers; no row says that anything was asked.
fn answers(rows: &[Value]) -> Vec<&str> {
    assert!(
        !rows
            .iter()
            .any(|r| r["kind"] == json!("attempt") || r["kind"] == json!("error")),
        "{rows:#?}"
    );
    rows.iter()
        .filter(|r| r["role"] == json!("assistant"))
        .filter_map(|r| r["content"].as_str())
        .collect()
}

fn phases(events: &[Value]) -> Vec<&str> {
    events
        .iter()
        .filter(|e| e["type"] == json!("status"))
        .filter_map(|e| e["phase"].as_str())
        .collect()
}

/// Asked once, with its own answer and the note behind it; a second answer with no call is
/// not stored, not shown and not asked about: the first is the pass's answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_with_no_call_is_asked_about_once_and_stands() {
    let (s, rows, events) = run(
        "done_stands",
        vec![pass(SAYS), pass("nothing is left"), pass("never asked")],
    )
    .await;
    assert_eq!(s.passes_served(), 2);
    let asked = s.request_messages(1);
    let [.., answer, note] = asked.as_slice() else {
        panic!("{asked:#?}")
    };
    assert_eq!(*answer, json!({"role": "assistant", "content": SAYS}));
    assert_eq!(note["role"], json!("user"));
    let note = note["content"].as_str().expect("a text");
    assert!(note.starts_with("Your answer called no agent"), "{note}");
    assert!(note.contains(DONE), "{note}");
    // what came before is the first request, word for word: the provider has it cached
    assert_eq!(asked[..asked.len() - 2], s.request_messages(0)[..]);
    assert_eq!(answers(&rows), [SAYS]);
    let ends: Vec<&str> = phases(&events)
        .into_iter()
        .filter(|p| ["done", "failed", "retrying"].contains(p))
        .collect();
    assert_eq!(ends, ["done"], "{events:#?}");
    assert!(
        !events
            .iter()
            .any(|e| e.to_string().contains("nothing is left")),
        "{events:#?}"
    );
}

/// The call the model only announced: it runs, and both answers are stored as one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_call_it_adds_runs_as_part_of_the_answer() {
    let (s, rows, _) = run(
        "done_adds",
        vec![pass(SAYS), pass(reflect()), pass(DONE), pass("never asked")],
    )
    .await;
    assert_eq!(s.passes_served(), 3, "the answer, its call, the end");
    let one = format!("{SAYS}\n\n{}", reflect());
    assert_eq!(answers(&rows), [one.as_str(), DONE]);
    assert!(s.request(2).contains("· kernel reflect"), "its reply came");
}

/// A call shown in an open code block would hide the one added: the two stay two answers,
/// and the added call runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_call_in_a_code_block_is_asked_about_and_its_repeat_runs() {
    let fenced = format!("```json\n{}\n```", reflect());
    let open = format!("```json\n{}", reflect());
    for (tag, first) in [("done_fence", fenced), ("done_fence_open", open)] {
        let (s, rows, _) = run(tag, vec![pass(first.as_str()), pass(reflect()), pass(DONE)]).await;
        assert_eq!(s.passes_served(), 3, "{tag}: {rows:#?}");
        assert!(s.request(2).contains("· kernel reflect"), "{tag}");
    }
}

/// `done` is the end: alone, under a text, or as the answer to the question. No other request
/// follows it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn done_ends_the_work_and_nothing_is_asked() {
    let report = format!("All three files are checked.\n\n{DONE}");
    for (tag, passes, asked, stored) in [
        ("done_alone", vec![DONE], 1, DONE.to_string()),
        ("done_text", vec![report.as_str()], 1, report.clone()),
        (
            "done_told",
            vec![SAYS, DONE],
            2,
            format!("{SAYS}\n\n{DONE}"),
        ),
    ] {
        let mut passes: Vec<_> = passes.into_iter().map(pass).collect();
        passes.push(pass("never asked"));
        let (s, rows, events) = run(tag, passes).await;
        assert_eq!(s.passes_served(), asked, "{tag}");
        assert_eq!(answers(&rows), [stored.as_str()], "{tag}");
        assert_eq!(phases(&events).last(), Some(&"done"), "{tag}");
    }
}

/// `done` beside a call: the call runs, and its reply wakes the agent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_call_beside_done_runs() {
    for (tag, first) in [
        ("done_after", format!("{}\n{DONE}", reflect())),
        ("done_before", format!("{DONE}\n{}", reflect())),
    ] {
        let (s, _, _) = run(tag, vec![pass(first), pass(DONE)]).await;
        assert_eq!(s.passes_served(), 2, "{tag}");
        assert!(s.request(1).contains("· kernel reflect"), "{tag}");
    }
}

/// Something came while the model wrote (a reply to a call the answer before made, a message):
/// the next pass reads it at once, so the answer is not asked about.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_is_not_asked_about_when_a_message_came_meanwhile() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_kernel(&tmp, "done_unread").await;
    let s = script(&a, vec![pass(SAYS), pass(DONE)], Duration::ZERO);
    s.answer_about();
    let first = s.hold_next();
    let (k, to) = (Arc::clone(&kernel), a.clone());
    let sent = tokio::spawn(async move { say(&k, &to).await });
    assert!(until_passes(&s, 1).await, "the message was not read");
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            a.clone(),
            json!({"type": "send", "client_id": "tab", "text": "the inventory"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["accepted"], json!(true), "{r}");
    first.notify_one();
    sent.await.unwrap();
    assert!(settle(&kernel).await, "the agent never went quiet");
    assert_eq!(s.passes_served(), 2);
    let read = s.request(1);
    assert!(read.contains("the inventory"), "{read}");
    assert!(!read.contains("called no agent"), "{read}");
}

/// The question failed: the answer stands, the pass is no failure.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_that_fails_leaves_the_answer() {
    let (s, rows, events) = run(
        "done_fails",
        vec![pass(SAYS), vec![ScriptEvent::Fail("no line".into())]],
    )
    .await;
    assert_eq!(s.passes_served(), 2);
    assert_eq!(answers(&rows), [SAYS]);
    assert!(!phases(&events).contains(&"failed"), "{events:#?}");
}

/// A broken call as the answer to the question is asked again as any broken call is; the
/// right one runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_broken_call_after_the_question_is_asked_again() {
    let (s, _, _) = run(
        "done_broken",
        vec![pass(SAYS), pass(h_bad()), pass(reflect()), pass(DONE)],
    )
    .await;
    assert_eq!(s.passes_served(), 4);
    let asked = s.request(2);
    assert!(asked.contains(SAYS), "{asked}");
    assert!(s.request(3).contains("· kernel reflect"));
}

/// A chat that is never asked again (`empty_retries` 0) is not asked about it either.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_that_is_never_asked_again_is_not_asked_about_it() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_kernel(&tmp, "done_never").await;
    never_ask_again(&kernel, &a).await;
    let s = script(&a, vec![pass(SAYS), pass("never asked")], Duration::ZERO);
    s.answer_about();
    say(&kernel, &a).await;
    assert_eq!(s.passes_served(), 1);
    assert_eq!(answers(&conversation(&kernel, &a).await), [SAYS]);
}

/// What the question cost is counted with its answer: two requests, both their tokens.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_question_is_counted_in_what_the_answer_used() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_kernel(&tmp, "done_used").await;
    let s = script(
        &a,
        vec![pass(SAYS), pass("nothing is left")],
        Duration::ZERO,
    );
    s.answer_about();
    *s.report.lock().unwrap() = crate::provider::ProviderReport {
        prompt_tokens: Some(700),
        completion_tokens: Some(9),
        ..Default::default()
    };
    say(&kernel, &a).await;
    let rows = conversation(&kernel, &a).await;
    let total = &rows.last().expect("the answer")["attributes"]["used"]["pass"]["total"];
    assert_eq!(
        (&total["prompt"], &total["completion"]),
        (&json!(1400), &json!(18)),
        "{rows:#?}"
    );
}

/// An agent whose question about its first answer is out: its answer waits for the gate given.
async fn asking(
    kernel: &Arc<Kernel>,
    a: &AgentId,
    passes: Vec<Vec<ScriptEvent>>,
) -> (
    Arc<MockScript>,
    Arc<tokio::sync::Notify>,
    tokio::task::JoinHandle<()>,
) {
    let s = script(a, passes, Duration::ZERO);
    s.answer_about();
    let first = s.hold_next();
    let (k, to) = (Arc::clone(kernel), a.clone());
    let sent = tokio::spawn(async move { say(&k, &to).await });
    assert!(until_passes(&s, 1).await, "the message was not read");
    let question = s.hold_next();
    first.notify_one();
    assert!(until_passes(&s, 2).await, "nothing was asked");
    (s, question, sent)
}

/// An answer to the question whose thinking was cut at the chat's cap: the first one stands,
/// and nothing is asked again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_whose_thinking_is_cut_leaves_the_answer() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_kernel(&tmp, "done_cut").await;
    let passes = vec![pass(SAYS), pass("hm"), pass("never asked")];
    let (s, question, sent) = asking(&kernel, &a, passes).await;
    s.report.lock().unwrap().stop_reason = Some(crate::think::THINKING_CUT.to_string());
    question.notify_one();
    sent.await.unwrap();
    assert_eq!(s.passes_served(), 2);
    assert_eq!(answers(&conversation(&kernel, &a).await), [SAYS]);
}

/// A looping answer to the question leaves the first one standing too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_answered_in_a_loop_leaves_the_answer() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_kernel(&tmp, "done_loop").await;
    let check = json!({"type": "update_agent", "id": a.as_str(),
                       "repeat_check": {"all_models": {"max_loops": 1}}});
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from("kernel_state"), check)],
    )
    .await
    .remove(0)
    .result;
    assert!(r.get("error").is_none(), "{r}");
    let looped = "I write the call now, one moment please. ".repeat(60);
    let s = script(
        &a,
        vec![pass(SAYS), pass(looped), pass("never asked")],
        Duration::ZERO,
    );
    s.answer_about();
    say(&kernel, &a).await;
    assert_eq!(s.passes_served(), 2);
    assert_eq!(answers(&conversation(&kernel, &a).await), [SAYS]);
}

/// The model says its sentence again with the call: it is stored and shown once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sentence_said_again_with_its_call_is_kept_once() {
    let again = format!("{SAYS}\n\n{}", reflect());
    let (_, rows, _) = run("done_again", vec![pass(SAYS), pass(&*again), pass(DONE)]).await;
    assert_eq!(answers(&rows), [again.as_str(), DONE]);
}

/// What is added to the answer is shown live behind it, once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_is_added_is_shown_behind_the_answer() {
    for (tag, second) in [
        ("done_live", reflect()),
        ("done_live_again", format!("{SAYS}\n\n{}", reflect())),
    ] {
        let (_, _, events) = run(tag, vec![pass(SAYS), pass(&*second), pass(DONE)]).await;
        let shown: String = events
            .iter()
            .filter(|e| e["type"] == json!("token"))
            .filter_map(|e| e["text"].as_str())
            .collect();
        let whole = format!("{SAYS}\n\n{}{DONE}", reflect());
        assert_eq!(shown, whole, "{tag}");
    }
}

/// A message that cuts in while the question is out: the answer is whole, so it stays in the
/// chat as it is, neither marked as cut nor folded, and the message is read.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_forced_message_during_the_question_keeps_the_answer_whole() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_kernel(&tmp, "done_force").await;
    let passes = vec![pass(SAYS), pass("never read"), pass(DONE)];
    let (s, _question, sent) = asking(&kernel, &a, passes).await;
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            a.clone(),
            json!({"type": "send", "client_id": "tab", "text": "now this", "force": true}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["accepted"], json!(true), "{r}");
    sent.await.unwrap();
    assert!(settle(&kernel).await, "the agent never went quiet");
    assert_eq!(answers(&conversation(&kernel, &a).await)[0], SAYS);
    let read = s.request(2);
    assert!(read.contains("now this") && read.contains(SAYS), "{read}");
    assert!(!read.contains("[fold "), "{read}");
}

/// A stop while the question is out: the answer that is shown stays in the chat.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_during_the_question_keeps_the_answer() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_kernel(&tmp, "done_stop").await;
    let passes = vec![pass(SAYS), pass("never read")];
    let (_s, _question, sent) = asking(&kernel, &a, passes).await;
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(a.clone(), json!({"type": "stop"}))],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["stopped"], json!(true), "{r}");
    sent.await.unwrap();
    let rows = conversation(&kernel, &a).await;
    assert_eq!(answers(&rows), [SAYS]);
    assert_eq!(rows.last().expect("a row")["kind"], json!("stopped"));
}
