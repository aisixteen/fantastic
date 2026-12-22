//! Cache use read from stored rows (#781): the `cache` part of `context_status` and the
//! `cache_usage` verb.

use super::*;
use fantastic_kernel::test_support::as_agent;

/// An assistant row as a pass stores it: the thread's running total and attempt 1's window.
fn answer(running: (i64, i64, i64, i64), window: (i64, i64, i64)) -> Value {
    let (prompt, completion, cache_read, cache_write) = running;
    json!({
        "role": "assistant", "content": "ok",
        "attributes": {
            "used": {"running": {"pass": {"accepted": {
                "prompt": prompt, "completion": completion,
                "cache_read": cache_read, "cache_write": cache_write}}}},
            "window": {"prompt": window.0, "cache_read": window.1, "cache_write": window.2},
        },
    })
}

fn trace(event: &str, kept: i64, kept_endpoint: i64) -> Value {
    json!({"kind": "trace", "event": event, "mode": "pass", "type": "default", "content": "",
           "rows": 3, "kept": kept, "kept_endpoint": kept_endpoint})
}

fn dropped() -> Value {
    json!({"kind": "trace", "event": "cache_dropped", "mode": "pass", "type": "default",
           "content": "", "row": 4, "why": "changed"})
}

#[test]
fn the_cache_part_matches_the_stored_attributes() {
    let rows = vec![
        answer((100, 10, 0, 50), (100, 0, 50)),
        trace("render_cold", 0, 0),
        dropped(),
        answer((120, 25, 300, 50), (20, 300, 0)),
        trace("render_warm", 7, 5),
        dropped(),
        dropped(),
        // a task pass's trace is not the pass's
        json!({"kind": "trace", "event": "render_cold", "mode": "task", "type": "default", "kept": 99, "kept_endpoint": 99}),
    ];
    let cache = crate::cache_usage::cache_of("c", &rows);
    assert_eq!(
        cache["last_pass"],
        json!({"prompt_tokens": 320, "cache_read": 300, "cache_write": 0})
    );
    assert_eq!(cache["kept"], json!(7));
    assert_eq!(cache["kept_endpoint"], json!(5));
    assert_eq!(cache["misses"], json!({"passes": 1, "rows": 3}));
    assert_eq!(
        cache["totals"],
        json!({"prompt": 120, "completion": 25, "cache_read": 300, "cache_write": 50})
    );
    // 300 / (120 + 300 + 50)
    assert_eq!(cache["hit_ratio"], json!(0.638));
}

#[test]
fn a_cache_part_the_endpoint_did_not_report_is_null_not_zero() {
    let rows = vec![json!({
        "role": "assistant", "content": "ok",
        "attributes": {"window": {"prompt": 80, "cache_read": 20}},
    })];
    let cache = crate::cache_usage::cache_of("c", &rows);
    assert_eq!(
        cache["last_pass"],
        json!({"prompt_tokens": 100, "cache_read": 20, "cache_write": null})
    );
}

/// #1201: totals of an endpoint that names no cache are null with no hit ratio, not 0 hits.
#[test]
fn totals_no_request_named_a_cache_count_for_are_null() {
    let rows = vec![json!({
        "role": "assistant", "content": "ok",
        "attributes": {"used": {"running": {"pass": {"accepted": {"prompt": 80, "completion": 5}}}}},
    })];
    let cache = crate::cache_usage::cache_of("c", &rows);
    assert_eq!(
        cache["totals"],
        json!({"prompt": 80, "completion": 5, "cache_read": null, "cache_write": null})
    );
    assert_eq!(cache["hit_ratio"], Value::Null);
}

#[test]
fn a_chat_with_nothing_counted_has_no_ratio_and_no_pass() {
    let cache = crate::cache_usage::cache_of("c", &[json!({"role": "user", "content": "hi"})]);
    assert_eq!(cache["hit_ratio"], Value::Null);
    assert_eq!(cache["last_pass"], Value::Null);
    assert_eq!(cache["kept"], Value::Null);
    assert_eq!(cache["misses"], json!({"passes": 0, "rows": 0}));
    assert_eq!(cache["totals"]["cache_read"], Value::Null);
}

async fn store(kernel: &Arc<Kernel>, chat: &AgentId, rows: Vec<Value>) {
    as_agent(
        chat.clone(),
        crate::memory::save_history(chat, kernel, &rows),
    )
    .await
    .expect("stored");
}

async fn ask(
    kernel: &Arc<Kernel>,
    caller: Option<&AgentId>,
    target: &AgentId,
    verb: &str,
) -> Value {
    let send = fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(target.clone(), json!({"type": verb}))],
    );
    let mut out = match caller {
        Some(c) => as_agent(c.clone(), send).await,
        None => send.await,
    };
    out.remove(0).result
}

#[tokio::test]
async fn context_status_carries_the_cache_part_of_the_stored_rows() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_kernel(&tmp, "csc").await;
    store(
        &kernel,
        &a,
        vec![
            answer((10, 2, 30, 10), (10, 30, 10)),
            trace("render_warm", 4, 4),
        ],
    )
    .await;
    let st = ask(&kernel, None, &a, "context_status").await;
    let cache = &st["cache"];
    assert_eq!(
        cache["last_pass"],
        json!({"prompt_tokens": 50, "cache_read": 30, "cache_write": 10})
    );
    assert_eq!(cache["kept"], json!(4));
    assert_eq!(cache["totals"]["cache_read"], json!(30));
    assert_eq!(cache["hit_ratio"], json!(0.6));
}

/// [`mk_kernel`] whose agent is of the chat bundle.
async fn mk_chat(tmp: &TempDir, tag: &str) -> (Arc<Kernel>, AgentId) {
    let kernel = base_kernel(tmp, |k| {
        k.bundles.register(
            crate::chat::test_chat::HANDLER_MODULE,
            crate::chat::test_chat::TestChat,
        );
    })
    .await;
    let id = id_for(tmp, tag);
    let leg = format!("ff_{id}");
    add_file_bridge(&kernel, &leg, &tmp.path().join(".fantastic")).await;
    let chat = add_chat(&kernel, &id, &leg).await;
    (kernel, chat)
}

async fn add_chat(kernel: &Arc<Kernel>, id: &str, leg: &str) -> AgentId {
    add_backend_on(kernel, id, leg, crate::chat::test_chat::HANDLER_MODULE).await
}

#[tokio::test]
async fn cache_usage_counts_only_the_chats_the_caller_reaches() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_chat(&tmp, "cu").await;
    let leg = format!("ff_{}", id_for(&tmp, "cu"));
    let b = add_chat(&kernel, &format!("{a}_b"), &leg).await;
    let hidden = add_chat(&kernel, &format!("{a}_hidden"), &leg).await;
    store(&kernel, &a, vec![answer((10, 1, 90, 0), (10, 90, 0))]).await;
    store(&kernel, &b, vec![answer((50, 5, 50, 50), (50, 50, 50))]).await;
    store(&kernel, &hidden, vec![answer((7, 7, 7, 7), (7, 7, 7))]).await;
    // another bundle that answers a verb of the same name is no chat
    let other = add_backend(&kernel, &format!("{a}_other"), &leg).await;
    store(&kernel, &other, vec![answer((9, 9, 9, 9), (9, 9, 9))]).await;
    // a holds a line on b; it holds none on `hidden`
    let mut can = crate::helpers::agent_meta(&a, &kernel)
        .get("can")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    can.insert(b.as_str().to_string(), json!({"call": ["*"]}));
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "update_agent", "id": a.as_str(), "can": can}),
        )],
    )
    .await;

    let r = ask(&kernel, Some(&a), &a, "cache_usage").await;
    let chats = r["chats"].as_array().expect("chats");
    let ids: Vec<&str> = chats.iter().map(|c| c["id"].as_str().unwrap()).collect();
    assert_eq!(ids.len(), 2, "{r}");
    assert!(
        ids.contains(&a.as_str()) && ids.contains(&b.as_str()),
        "{r}"
    );
    assert!(
        !r.to_string().contains(hidden.as_str()),
        "an unreachable chat is never named: {r}"
    );
    let of = |id: &AgentId| {
        chats
            .iter()
            .find(|c| c["id"] == json!(id.as_str()))
            .unwrap()
            .clone()
    };
    assert_eq!(
        of(&b)["totals"],
        json!({"prompt": 50, "completion": 5, "cache_read": 50, "cache_write": 50})
    );
    assert_eq!(of(&b)["hit_ratio"], json!(0.333));
    assert_eq!(of(&a)["hit_ratio"], json!(0.9));
    // the grand total is the reachable chats' sum
    assert_eq!(
        r["total"]["totals"],
        json!({"prompt": 60, "completion": 6, "cache_read": 140, "cache_write": 50})
    );
    assert_eq!(r["total"]["hit_ratio"], json!(0.56));

    // the operator reaches them all
    let all = ask(&kernel, None, &a, "cache_usage").await;
    assert_eq!(all["chats"].as_array().unwrap().len(), 3, "{all}");
    assert_eq!(all["total"]["totals"]["cache_read"], json!(147));
}

#[tokio::test]
async fn a_failed_store_read_leaves_the_budget_status_and_drops_the_chat_from_cache_usage() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_chat(&tmp, "cuf").await;
    let leg = format!("ff_{}", id_for(&tmp, "cuf"));
    let b = add_chat(&kernel, &format!("{a}_b"), &leg).await;
    store(&kernel, &a, vec![answer((10, 1, 90, 0), (10, 90, 0))]).await;
    store(&kernel, &b, vec![answer((50, 5, 50, 50), (50, 50, 50))]).await;
    // b's store read now fails: it names no memory store
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "update_agent", "id": b.as_str(), "memory_store_id": ""}),
        )],
    )
    .await;

    // the budget status still answers, its `cache` part null
    let st = ask(&kernel, None, &b, "context_status").await;
    assert_eq!(st["context_window"], json!(32768), "{st}");
    assert_eq!(st["cache"], Value::Null, "{st}");

    // a reachable chat with no cache part is neither listed nor counted
    let r = ask(&kernel, None, &a, "cache_usage").await;
    let ids: Vec<&str> = r["chats"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec![a.as_str()], "{r}");
    assert!(!r.to_string().contains(b.as_str()), "{r}");
    assert_eq!(r["total"]["totals"]["cache_read"], json!(90), "{r}");
}
