//! A `send` with `force` (#1103): the reply in flight is cut, kept folded, and the message is
//! read at once; the prefix before it never changes. Without `force`, a send queues.

use super::*;

const DONE: &str = r#"{"name":"done","arguments":{}}"#;
const PARTIAL: &str = "The first half of an answer that was still being writ";

/// `cache_mark` is the provider's breakpoint flag: it moves to the newest message.
fn bare(v: &[Value]) -> Vec<Value> {
    v.iter()
        .map(|m| {
            let mut m = m.clone();
            if let Some(o) = m.as_object_mut() {
                o.remove("cache_mark");
            }
            m
        })
        .collect()
}

/// A pass that has written `PARTIAL` and is still going.
fn writing() -> Vec<ScriptEvent> {
    vec![ScriptEvent::Token(PARTIAL.to_string()), ScriptEvent::Hang]
}

async fn until_written(kernel: &Arc<Kernel>, agent: &AgentId) {
    until_holds(kernel, agent, PARTIAL).await;
}

async fn until_holds(kernel: &Arc<Kernel>, agent: &AgentId, text: &str) {
    let st = crate::state::state_for(kernel, agent);
    for _ in 0..500 {
        let seen = st
            .current_meta
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|c| c.text_so_far.contains(text));
        if seen {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the reply never began");
}

async fn send(kernel: &Arc<Kernel>, agent: &AgentId, text: &str, force: bool) -> Value {
    let mut call = json!({"type": "send", "text": text, "client_id": "t"});
    if force {
        call["force"] = json!(true);
    }
    fantastic_kernel::test_support::send_settled(kernel, vec![Item::new(agent.clone(), call)])
        .await
        .remove(0)
        .result
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_forced_send_cuts_the_reply_and_the_next_call_carries_it_folded() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_kernel(&tmp, "force").await;
    let s = script(&a, vec![writing(), pass(DONE), pass(DONE)], Duration::ZERO);
    let _ = send(&kernel, &a, "user-one-x", false).await;
    assert!(until_passes(&s, 1).await, "the first pass never started");
    until_written(&kernel, &a).await;
    let r = send(&kernel, &a, "user-two-x", true).await;
    assert_eq!(r["accepted"], json!(true), "{r}");
    assert!(settle(&kernel).await, "the agent never went quiet");
    assert_eq!(s.passes_served(), 2, "the cut call, then one new call");
    let (first, second) = (bare(&s.request_messages(0)), bare(&s.request_messages(1)));
    // everything before user2 is the first request, byte for byte, and user2 follows it
    assert_eq!(
        second[..first.len()],
        first[..],
        "the prefix before user2 is unchanged"
    );
    let tail = serde_json::to_string(&second[first.len()..]).unwrap();
    let order = |needle: &str| {
        tail.find(needle)
            .unwrap_or_else(|| panic!("`{needle}` not in {tail}"))
    };
    assert!(
        order("user-two-x") < order("[fold "),
        "user2, then the folded reply: {tail}"
    );
    assert!(tail.contains("cut off by a new message"), "{tail}");
    assert!(
        tail.contains(r#"\"type\":\"recall\""#),
        "the fold says how to read it whole: {tail}"
    );
    assert!(
        !tail.contains(PARTIAL),
        "the reply is folded, not shown: {tail}"
    );
    // what was written is kept whole in the store, as a closed assistant row marked cut off
    let rows = fantastic_kernel::test_support::as_agent(
        a.clone(),
        crate::memory::store_call(&a, &kernel, json!({"type": "read"})),
    )
    .await
    .unwrap();
    let kept = rows["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| {
            r["role"] == json!("assistant") && r["content"].as_str().unwrap_or("").contains(PARTIAL)
        })
        .cloned()
        .expect("the cut reply is kept");
    assert!(
        kept["content"]
            .as_str()
            .unwrap()
            .starts_with("[cut off by a new message]"),
        "{kept}"
    );
    // a later call rewrites nothing: its prefix is the second request
    let _ = send(&kernel, &a, "user-three-x", false).await;
    assert!(settle(&kernel).await, "the agent never went quiet");
    assert_eq!(s.passes_served(), 3);
    let third = bare(&s.request_messages(2));
    assert_eq!(
        third[..second.len()],
        second[..],
        "the later call extends the second byte for byte"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_send_without_force_queues_behind_the_reply() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_kernel(&tmp, "noforce").await;
    let s = script(&a, vec![writing(), pass(DONE)], Duration::ZERO);
    let _ = send(&kernel, &a, "user-one-x", false).await;
    assert!(until_passes(&s, 1).await, "the first pass never started");
    until_written(&kernel, &a).await;
    let r = send(&kernel, &a, "user-two-x", false).await;
    assert_eq!(r["accepted"], json!(true), "{r}");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(s.passes_served(), 1, "the reply is not cut");
    assert!(
        crate::state::state_for(&kernel, &a)
            .current_meta
            .lock()
            .unwrap()
            .is_some(),
        "the reply still runs"
    );
}

/// #1318: a reply that had only thought, or only written a call, leaves its cut row and its
/// fold too: the next request says the work was cut off.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_forced_send_keeps_a_reply_that_held_only_a_thought_or_a_call() {
    let call = call_envelope("notes", json!({"type": "read", "path": "a"}), None);
    for (tag, written) in [
        ("force_think", "<think>weighing it".to_string()),
        ("force_call", call),
    ] {
        let tmp = TempDir::new().unwrap();
        let (kernel, a) = mk_kernel(&tmp, tag).await;
        let running = vec![ScriptEvent::Token(written.clone()), ScriptEvent::Hang];
        let s = script(&a, vec![running, pass(DONE)], Duration::ZERO);
        let _ = send(&kernel, &a, "user-one-x", false).await;
        until_holds(&kernel, &a, &written).await;
        let _ = send(&kernel, &a, "user-two-x", true).await;
        assert!(settle(&kernel).await, "the agent never went quiet");
        assert_eq!(s.passes_served(), 2, "{tag}");
        let next = serde_json::to_string(&s.request_messages(1)).unwrap();
        assert!(next.contains("cut off by a new message"), "{tag}: {next}");
        let rows = history_of(&kernel, &a).await.expect("history");
        let cut = rows
            .iter()
            .find(|r| r["role"] == "assistant")
            .expect("the cut reply is kept");
        let text = cut["content"].as_str().unwrap();
        assert!(text.starts_with("[cut off by a new message"), "{tag}: {text}");
        if tag == "force_call" {
            assert!(text.contains("notes"), "the unsent call is named: {text}");
        }
    }
}

/// #1318: a dropped stream's text is gone once the link retry is asked: a cut then keeps what
/// the second attempt wrote, alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cut_after_a_link_retry_keeps_the_second_attempts_text_alone() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_kernel(&tmp, "force_retry").await;
    let retries = json!({"type": "update_agent", "id": a.as_str(), "transport_retries": 1});
    let to = AgentId::from("kernel_state");
    let r = fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(to, retries)])
        .await
        .remove(0);
    assert!(r.result.get("error").is_none(), "{:?}", r.result);
    let dropped = vec![
        ScriptEvent::Token("a dropped piece ".to_string()),
        ScriptEvent::TransportFail("link dropped".into()),
    ];
    let _s = script(&a, vec![dropped, writing(), pass(DONE)], Duration::ZERO);
    let _ = send(&kernel, &a, "user-one-x", false).await;
    until_written(&kernel, &a).await;
    let _ = send(&kernel, &a, "user-two-x", true).await;
    assert!(settle(&kernel).await, "the agent never went quiet");
    let rows = history_of(&kernel, &a).await.expect("history");
    let cut = rows
        .iter()
        .find(|r| r["role"] == "assistant")
        .expect("the cut reply is kept");
    let text = cut["content"].as_str().unwrap();
    assert!(text.contains(PARTIAL), "{text}");
    assert!(!text.contains("a dropped piece"), "{text}");
}
