//! THE REPEAT CHECK at the chat (#1192): a chat whose record checks its model has a
//! looping answer dropped live, judged again at the settle, and re-asked with the notice
//! alone; past the re-asks it stops as any malformed sequence does.

use super::*;

const DONE: &str = r#"{"name":"done","arguments":{}}"#;

/// A pass that says the same line again and again and never ends: only a live cut ends it.
fn looping() -> Vec<ScriptEvent> {
    let mut v: Vec<ScriptEvent> = (0..400)
        .map(|_| ScriptEvent::Token("I'll call.\n\n".to_string()))
        .collect();
    v.push(ScriptEvent::Hang);
    v
}

async fn set_check(kernel: &Arc<Kernel>, agent: &AgentId, check: Value) {
    let r = fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "update_agent", "id": agent.as_str(), "repeat_check": check}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert!(r.get("error").is_none(), "{r}");
}

async fn say(kernel: &Arc<Kernel>, agent: &AgentId, text: &str) {
    let _ = fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(
            agent.clone(),
            json!({"type": "send", "text": text, "client_id": "t"}),
        )],
    )
    .await;
}

/// A loop is dropped live and asked again as a wrong call is: its answer, then the note.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_looping_answer_is_dropped_and_asked_again_like_a_wrong_call() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_kernel(&tmp, "repeat").await;
    set_check(&kernel, &a, json!({"all_models": {}})).await;
    let s = script(&a, vec![looping(), pass(DONE)], Duration::ZERO);
    say(&kernel, &a, "go").await;
    assert!(settle(&kernel).await, "the agent never went quiet");
    assert_eq!(s.passes_served(), 2, "the dropped pass, then the re-ask");
    let second = s.request_messages(1);
    let n = second.len();
    assert_eq!(
        second[n - 2]["role"],
        json!("assistant"),
        "the answer goes back: {second:?}"
    );
    assert!(
        second[n - 2]["content"]
            .as_str()
            .unwrap()
            .contains("I'll call."),
        "{second:?}"
    );
    let note = second[n - 1]["content"].as_str().unwrap();
    assert!(
        note.contains("repeated \"I'll call."),
        "the note says what is wrong: {note}"
    );
    assert!(
        note.contains("a call written in your answer is the call"),
        "{note}"
    );
}

/// `max_loops` looping answers in a row fail the pass with an error; the loops are asked
/// again apart from the wrong-call retries.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn max_loops_in_a_row_fail_the_pass() {
    for max in [2usize, 4] {
        let tmp = TempDir::new().unwrap();
        let (kernel, a) = mk_kernel(&tmp, &format!("repeat_fail{max}")).await;
        set_check(&kernel, &a, json!({"all_models": {"max_loops": max}})).await;
        let passes = (0..max).map(|_| looping()).chain([pass(DONE)]).collect();
        let s = script(&a, passes, Duration::ZERO);
        say(&kernel, &a, "go").await;
        assert!(settle(&kernel).await, "the agent never went quiet");
        assert_eq!(
            s.passes_served(),
            max,
            "max {max}: asked until the last loop, then failed"
        );
        let rows = fantastic_kernel::test_support::as_agent(
            a.clone(),
            crate::memory::store_call(&a, &kernel, json!({"type": "read"})),
        )
        .await
        .unwrap();
        let all = Value::Object(rows).to_string();
        assert!(
            all.contains(&format!(
                "repeat_check: {max} answers in a row repeated themselves"
            )),
            "max {max}: {all}"
        );
    }
}

/// The default is three loops in a row.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn three_loops_by_default() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_kernel(&tmp, "repeat_default").await;
    set_check(&kernel, &a, json!({"all_models": {}})).await;
    let passes = (0..3).map(|_| looping()).chain([pass(DONE)]).collect();
    let s = script(&a, passes, Duration::ZERO);
    say(&kernel, &a, "go").await;
    assert!(settle(&kernel).await, "the agent never went quiet");
    assert_eq!(s.passes_served(), 3);
}

/// The model's own entry overrides `all_models`: `repeats: 0` turns it off for this model.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_model_entry_overrides_all_models() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_kernel(&tmp, "repeat_override").await;
    set_check(
        &kernel,
        &a,
        json!({"all_models": {}, "test-model": {"repeats": 0}}),
    )
    .await;
    let text = "I'll call.\n\n".repeat(400) + DONE;
    let s = script(&a, vec![pass(&text)], Duration::ZERO);
    say(&kernel, &a, "go").await;
    assert!(settle(&kernel).await, "the agent never went quiet");
    assert_eq!(s.passes_served(), 1, "not checked: the answer runs");
}

/// With no `repeat_check` the same answer runs to its end.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_check_nothing_is_cut() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_kernel(&tmp, "repeat_off").await;
    let text = "I'll call.\n\n".repeat(400) + DONE;
    let s = script(&a, vec![pass(&text)], Duration::ZERO);
    say(&kernel, &a, "go").await;
    assert!(settle(&kernel).await, "the agent never went quiet");
    assert_eq!(s.passes_served(), 1);
}

/// Loops are no malformed answers (#1322): after two of them a pass still has its retries,
/// and the harness's reason counts the malformed answers alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn loops_take_no_retry_of_a_malformed_answer() {
    let n = 1 + crate::constants::CALL_RETRIES;
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_kernel(&tmp, "repeat_then_bad").await;
    set_check(&kernel, &a, json!({"all_models": {}})).await;
    let passes = (0..2)
        .map(|_| looping())
        .chain((0..n).map(|_| pass("<tool_call>\n{broken\n</tool_call>")))
        .chain([pass(DONE)])
        .collect();
    let s = script(&a, passes, Duration::ZERO);
    say(&kernel, &a, "go").await;
    assert!(settle(&kernel).await, "the agent never went quiet");
    assert_eq!(s.passes_served(), 2 + n, "every retry was asked");
    let rows = fantastic_kernel::test_support::as_agent(
        a.clone(),
        crate::memory::store_call(&a, &kernel, json!({"type": "read"})),
    )
    .await
    .unwrap();
    let all = Value::Object(rows).to_string();
    let reason = crate::model_format::fill(
        crate::model_format::texts::texts(crate::model_format::Section::StopReason),
        &[("n", &n.to_string())],
    );
    assert!(all.contains(reason.trim()), "{all}");
}

/// A chat with a file agent it reads: the kernel, the chat, and its answer `n`: one same sentence
/// and the same read of `note.md`.
async fn reader(tmp: &TempDir, tag: &str) -> (Arc<Kernel>, AgentId, String) {
    let (kernel, a) = mk_kernel(tmp, tag).await;
    let dir = tmp.path().join(".fantastic");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("note.md"), "not yet\n").unwrap();
    let call = json!({"name": "send", "arguments": {"routing": {"target_id": format!("ff_{a}")},
        "type": "read", "path": "note.md"}});
    (
        kernel,
        a,
        format!("I'll look whether the build is ready.\n{call}"),
    )
}

/// How the note of the check from answer to answer begins.
const AGAIN: &str = "Your last 5 answers all said \"I'll look whether the build is ready.\"";

/// The requests (from 0) of `s` that hold the note after their newest answer.
fn told(s: &MockScript) -> Vec<usize> {
    (0..s.passes_served())
        .filter(|n| {
            let m = s.request_messages(*n);
            let newest = m.iter().rposition(|m| m["role"] == "assistant");
            m[newest.map_or(0, |i| i + 1)..]
                .iter()
                .any(|m| m["content"].as_str().unwrap().contains(AGAIN))
        })
        .collect()
}

/// THE SAME ANSWER AGAIN AND AGAIN (#1363): the same sentence with the same call and the same
/// reply is told with the fifth answer's reply, and every fifth after it. The chat goes on: each
/// call runs, and nothing is asked again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_same_answer_with_the_same_reply_is_told_at_the_fifth() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a, same) = reader(&tmp, "repeat_same").await;
    set_check(&kernel, &a, json!({"all_models": {}})).await;
    let passes = (0..12).map(|_| pass(same.as_str())).chain([pass(DONE)]);
    let s = script(&a, passes.collect(), Duration::ZERO);
    say(&kernel, &a, "go").await;
    assert!(settle(&kernel).await, "the agent never went quiet");
    assert_eq!(s.passes_served(), 13, "all twelve run, then the done");
    assert_eq!(told(&s), [5, 10], "{}", s.request(12));
    let read = s.request_messages(5);
    let text = read.last().unwrap()["content"].as_str().unwrap();
    assert!(
        text.contains(r#""text":"not yet""#),
        "read with the reply: {text}"
    );
}

/// A reply that changed is progress, and a chat with no check (or one turned off for its model)
/// is told nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_changed_reply_or_no_check_tells_nothing() {
    for (tag, check, changes) in [
        ("changed", json!({"all_models": {}}), true),
        (
            "off",
            json!({"all_models": {}, "test-model": {"repeats": 0}}),
            false,
        ),
        ("none", Value::Null, false),
    ] {
        let tmp = TempDir::new().unwrap();
        let (kernel, a, same) = reader(&tmp, &format!("repeat_{tag}")).await;
        if !check.is_null() {
            set_check(&kernel, &a, check).await;
        }
        let s = script(&a, Vec::new(), Duration::ZERO);
        let note = tmp.path().join(".fantastic/note.md");
        let asked = std::sync::atomic::AtomicUsize::new(0);
        *s.responder.lock().unwrap() = Some(Box::new(move |_: &[Value]| {
            let n = asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if changes {
                std::fs::write(&note, format!("step {}\n", n / 3)).unwrap();
            }
            Some(if n < 9 {
                same.clone()
            } else {
                DONE.to_string()
            })
        }));
        say(&kernel, &a, "go").await;
        assert!(settle(&kernel).await, "the agent never went quiet");
        assert_eq!(s.passes_served(), 10, "{tag}");
        assert_eq!(told(&s), Vec::<usize>::new(), "{tag}");
    }
}

/// THE SAME SENTENCE SEVEN TIMES RIGHT AFTER ITSELF (#1363) is a loop: asked again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sentence_seven_times_right_after_itself_is_asked_again() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_kernel(&tmp, "repeat_seven").await;
    set_check(&kernel, &a, json!({"all_models": {}})).await;
    let said = |n: usize| pass("I'll read the notes now. ".repeat(n) + DONE);
    let s = script(&a, vec![said(7), said(3)], Duration::ZERO);
    say(&kernel, &a, "go").await;
    assert!(settle(&kernel).await, "the agent never went quiet");
    assert_eq!(s.passes_served(), 2, "seven are asked again, three are not");
    assert!(
        s.request(1)
            .contains("repeated \\\"I'll read the notes now.\\\" 4 times"),
        "{}",
        s.request(1)
    );
}
