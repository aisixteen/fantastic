//! The memory-store era of ai_core: the calibrated compaction trigger, the
//! repeat-read dedupe, the head cache that never diverges from the store, ids
//! minted at append, and the row event. The fold
//! summary budget half lives in `strategies/fold.rs`'s tests.
//!
//! A child of `tests`, so it drives the same harness: a real `ram_store` named
//! `memory` under the root, every backend wired to it both ways.

use super::*;
use crate::provider::ProviderReport;
use fantastic_kernel::test_support::as_agent;

/// `text` ARRIVES at `ai` as a send's would (#795: stored, then the pass woken), with
/// the provider the test wired.
async fn arrive(kernel: &Arc<Kernel>, ai: &AgentId, text: &str) {
    let m = crate::life::Incoming {
        text: text.to_string(),
        client_id: "cli".to_string(),
        origin: "cli".to_string(),
        notice: false,
        attached: None,
    };
    as_agent(ai.clone(), crate::life::arrived(kernel, ai, m, true))
        .await
        .expect("stored");
}

async fn call(kernel: &Arc<Kernel>, target: &str, payload: Value) -> Value {
    fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(AgentId::from(target), payload)],
    )
    .await
    .remove(0)
    .result
}

async fn call_as(kernel: &Arc<Kernel>, sender: &AgentId, target: &str, payload: Value) -> Value {
    as_agent(
        sender.clone(),
        fantastic_kernel::test_support::send_settled(
            kernel,
            vec![Item::new(AgentId::from(target), payload)],
        ),
    )
    .await
    .remove(0)
    .result
}

async fn set_meta(kernel: &Arc<Kernel>, id: &AgentId, fields: Value) {
    let mut p = json!({"type": "update_agent", "id": id.as_str()});
    for (k, v) in fields.as_object().unwrap() {
        p[k] = v.clone();
    }
    let _ = call(kernel, "kernel_state", p).await;
}

fn contents(rows: &[Value]) -> Vec<Value> {
    rows.iter().map(|r| r["content"].clone()).collect()
}

// ── the trigger, calibrated by provider-reported usage ─────────────────

/// A provider that REPORTS a prompt size, like the real endpoints do.
struct Reporting(i64);

#[async_trait]
impl Provider for Reporting {
    async fn chat(
        &self,
        _messages: &[Value],
        _max_tokens: Option<i64>,
    ) -> Result<ProviderStream, ProviderError> {
        let ev = Ok(ProviderEvent::Token(
            "ok {\"name\":\"done\",\"arguments\":{}}".into(),
        ));
        Ok(Box::pin(futures_util::stream::iter(vec![ev])))
    }
    fn model(&self) -> String {
        "reporting".into()
    }
    fn report(&self) -> ProviderReport {
        ProviderReport {
            prompt_tokens: Some(self.0),
            completion_tokens: None,
            stop_reason: None,
            ..Default::default()
        }
    }
}

#[tokio::test]
async fn the_endpoints_count_calibrates_the_estimate() {
    let tmp = TempDir::new().unwrap();
    let (kernel, ai) = mk_kernel(&tmp, "calib").await;
    set_meta(
        &kernel,
        &ai,
        json!({"context_window": 12000, "output_reserve": 0, "context_strategy": "truncate"}),
    )
    .await;
    let state = crate::state::state_for(&kernel, &ai);
    let mut msgs = vec![json!({"role": "system", "content": "s"})];
    msgs.extend((0..20).map(|_| json!({"role": "user", "content": "x".repeat(400)})));
    let provider: Arc<dyn Provider> = Arc::new(Reporting(0));
    // under the trigger by our own estimate (~2000 of a ~12k budget)
    let out = as_agent(
        ai.clone(),
        crate::projection::projected(
            crate::model_format::pass::Pass::for_test(Arc::clone(&provider)),
            &ai,
            &state,
            &kernel,
            "cli",
            "mock",
            crate::constants::DEFAULT_CONTEXT_WINDOW,
            msgs.clone(),
            1,
        ),
    )
    .await
    .expect("projection");
    assert_eq!(out, msgs);
    let proj = state.projection.lock().unwrap().clone().unwrap();
    assert_eq!(proj["fired"], json!(false), "{proj}");
    // the endpoint said the same prompt was TEN times bigger — the budget shrinks
    *state.calib.lock().unwrap() = Some(10.0);
    let out = as_agent(
        ai.clone(),
        crate::projection::projected(
            crate::model_format::pass::Pass::for_test(Arc::clone(&provider)),
            &ai,
            &state,
            &kernel,
            "cli",
            "mock",
            crate::constants::DEFAULT_CONTEXT_WINDOW,
            msgs.clone(),
            1,
        ),
    )
    .await;
    assert!(out.is_ok(), "{out:?}");
    let proj = state.projection.lock().unwrap().clone().unwrap();
    assert_eq!(proj["fired"], json!(true), "{proj}");
    assert_eq!(proj["calibration"], json!(10.0), "{proj}");
}

#[tokio::test]
async fn a_pass_records_what_the_endpoint_reported() {
    let tmp = TempDir::new().unwrap();
    let (kernel, ai) = mk_kernel(&tmp, "reported").await;
    set_meta(
        &kernel,
        &ai,
        json!({"context_window": 32000, "output_reserve": 0}),
    )
    .await;
    let provider: Arc<dyn Provider> = Arc::new(Reporting(777));
    crate::tests::wire(&kernel, &ai, provider, CFG);
    arrive(&kernel, &ai, "hello").await;
    assert!(crate::tests::settle(&kernel).await, "the pass ran");
    let state = crate::state::state_for(&kernel, &ai);
    assert!(state.calib.lock().unwrap().is_some_and(|c| c > 0.0));
    let st = call(&kernel, ai.as_str(), json!({"type": "context_status"})).await;
    assert_eq!(st["reported_prompt_tokens"], json!(777), "{st}");
    assert_eq!(st["trigger"], json!(0.8), "{st}");
}

// ── the same bytes twice: one copy in view ─────────────────────────────

#[tokio::test]
async fn a_row_another_writer_appends_reaches_the_next_head_read() {
    let tmp = TempDir::new().unwrap();
    let (kernel, alice) = mk_kernel(&tmp, "planted").await;
    fantastic_kernel::test_support::as_agent(
        alice.clone(),
        crate::memory::save_history(
            &alice,
            &kernel,
            &[json!({"role": "user", "content": "first"})],
        ),
    )
    .await
    .expect("append");
    let hist = fantastic_kernel::test_support::as_agent(
        alice.clone(),
        crate::memory::load_history(&alice, &kernel, false),
    )
    .await
    .expect("store read");
    assert_eq!(contents(&hist), vec![json!("first")]);
    let rid = kernel.mint_id();
    // another writer under alice's key — a direct `append` sent as alice, beside
    // the backend's own write-through
    let out = call_as(
        &kernel,
        &alice,
        MEMORY,
        json!({"type": "append",
               "rows": [{"id": rid, "role": "user", "content": "planted"}]}),
    )
    .await;
    assert_eq!(out["ids"], json!([rid]), "{out}");
    let hist = fantastic_kernel::test_support::as_agent(
        alice.clone(),
        crate::memory::load_history(&alice, &kernel, false),
    )
    .await
    .expect("store read");
    assert_eq!(contents(&hist), vec![json!("first"), json!("planted")]);
    // and read again: merged once, not twice
    assert_eq!(
        fantastic_kernel::test_support::as_agent(
            alice.clone(),
            crate::memory::load_history(&alice, &kernel, false)
        )
        .await
        .expect("store read")
        .len(),
        2
    );
}

/// A chat deleted while its rows are read (its boot's read, a page's) is not taken into
/// memory by the answer that comes after the delete: nothing would drop it again (#1357).
#[tokio::test]
async fn a_read_that_ends_after_the_delete_keeps_nothing_of_the_chat() {
    let tmp = TempDir::new().unwrap();
    let (kernel, alice) = mk_kernel(&tmp, "gone").await;
    let heads = &crate::memory::mem(&kernel).heads;
    let held = || heads.lock().unwrap().contains_key(alice.as_str());
    let answer = || {
        let rows = json!([{"id": 1, "role": "user", "content": "hello"}]);
        Map::from_iter([("rows".to_string(), rows)])
    };
    crate::memory::forget_head(&alice, &kernel);
    let read = crate::memory::head_read(&alice, &kernel);
    assert_eq!(read.merge(&alice, &kernel, answer()).unwrap().len(), 1);
    assert!(held(), "read while it lives, it is kept");
    crate::memory::forget_head(&alice, &kernel);
    let read = crate::memory::head_read(&alice, &kernel);
    let out = call(
        &kernel,
        "kernel",
        json!({"type": "delete_agent", "id": alice.as_str()}),
    )
    .await;
    assert_eq!(out["deleted"], true, "{out}");
    let rows = read.merge(&alice, &kernel, answer()).unwrap();
    assert_eq!(rows.len(), 1, "its reader has the rows");
    assert!(!held());
    // nor one begun after the delete, by what still runs of the chat
    let read = crate::memory::head_read(&alice, &kernel);
    read.merge(&alice, &kernel, answer()).unwrap();
    assert!(!held());
    // an agent made again under the id takes nothing of a read of the one before
    let read = crate::memory::head_read(&alice, &kernel);
    add_backend(&kernel, alice.as_str(), &format!("ff_{alice}")).await;
    read.merge(&alice, &kernel, answer()).unwrap();
    assert!(!held());
}

/// #1356: the store answers a read with the rows as they were when it began, and takes rows
/// meanwhile. A row stored while a chat's head is read whole is in the head that read leaves,
/// whatever is stored or read after it; a clear stored then starts it anew.
#[tokio::test]
async fn a_row_stored_while_the_head_is_read_is_in_it() {
    let tmp = TempDir::new().unwrap();
    let (kernel, alice) = mk_kernel(&tmp, "meanwhile").await;
    let say = |row: Value| {
        let (kernel, alice) = (Arc::clone(&kernel), alice.clone());
        async move {
            let rows = [row];
            let saved = crate::memory::save_history(&alice, &kernel, &rows);
            as_agent(alice.clone(), saved).await.unwrap();
        }
    };
    let text = |t: &str| json!({"role": "user", "content": t});
    let answer = |read: &crate::memory::HeadRead| {
        let (kernel, alice, ask) = (Arc::clone(&kernel), alice.clone(), read.payload());
        async move {
            let rows = crate::memory::store_call(&alice, &kernel, ask);
            as_agent(alice.clone(), rows).await.unwrap()
        }
    };
    let head = || async {
        let rows = crate::memory::refresh_head(&alice, &kernel);
        contents(&as_agent(alice.clone(), rows).await.unwrap())
    };
    say(text("first")).await;
    crate::memory::forget_head(&alice, &kernel);
    // a page reads the chat whole; a message comes, and the pass it wakes reads it whole too
    let page = crate::memory::head_read(&alice, &kernel);
    let page_rows = answer(&page).await;
    say(text("meanwhile")).await;
    let pass = crate::memory::head_read(&alice, &kernel);
    let pass_rows = answer(&pass).await;
    let seen = page.merge(&alice, &kernel, page_rows).unwrap();
    assert_eq!(seen.len(), 2, "{seen:?}");
    say(text("after")).await;
    pass.merge(&alice, &kernel, pass_rows).unwrap();
    assert_eq!(head().await, ["first", "meanwhile", "after"]);
    drop((page, pass));
    // a clear stored during the read
    crate::memory::forget_head(&alice, &kernel);
    let page = crate::memory::head_read(&alice, &kernel);
    let page_rows = answer(&page).await;
    say(json!({"role": "system", "kind": "clear", "content": "cleared"})).await;
    say(text("anew")).await;
    page.merge(&alice, &kernel, page_rows).unwrap();
    assert_eq!(head().await, ["cleared", "anew"]);
    // a message and a clear after it, both stored before the store takes its answer
    crate::memory::forget_head(&alice, &kernel);
    let page = crate::memory::head_read(&alice, &kernel);
    say(text("before it")).await;
    say(json!({"role": "system", "kind": "clear", "content": "again"})).await;
    let page_rows = answer(&page).await;
    page.merge(&alice, &kernel, page_rows).unwrap();
    assert_eq!(head().await, ["again"]);
}

/// A provider that writes a row to its agent's store MID-PASS — what the
/// projection's fold or view does — before answering.
struct MidPassWriter {
    kernel: Arc<Kernel>,
    agent: AgentId,
}

#[async_trait]
impl Provider for MidPassWriter {
    async fn chat(
        &self,
        _messages: &[Value],
        _max_tokens: Option<i64>,
    ) -> Result<ProviderStream, ProviderError> {
        fantastic_kernel::test_support::as_agent(
            self.agent.clone(),
            crate::memory::save_history(
                &self.agent,
                &self.kernel,
                &[json!({"role": "user", "content": "mid"})],
            ),
        )
        .await
        .map_err(|e| ProviderError::raised(e.0))?;
        let ev = Ok(ProviderEvent::Token(
            "ok {\"name\":\"done\",\"arguments\":{}}".into(),
        ));
        Ok(Box::pin(futures_util::stream::iter(vec![ev])))
    }
    fn model(&self) -> String {
        "mid".into()
    }
}

/// A row from outside saved MID-PASS was in no request of the pass: the context is
/// append-only, so it follows the pass's answer (the sent order), though its id is older.
#[tokio::test]
async fn a_row_saved_mid_pass_follows_the_pass_answer() {
    let tmp = TempDir::new().unwrap();
    let (kernel, ai) = mk_kernel(&tmp, "midturn").await;
    let provider: Arc<dyn Provider> = Arc::new(MidPassWriter {
        kernel: Arc::clone(&kernel),
        agent: ai.clone(),
    });
    crate::tests::wire(&kernel, &ai, provider, CFG);
    arrive(&kernel, &ai, "hello").await;
    assert!(crate::tests::settle(&kernel).await, "the pass ran");
    let hist = fantastic_kernel::test_support::as_agent(
        ai.clone(),
        crate::memory::load_history(&ai, &kernel, false),
    )
    .await
    .expect("store read");
    // hello, then the pass's answer, then the row saved while it worked
    let c = contents(&hist);
    assert_eq!(c[0], json!("hello"), "{c:?}");
    assert_eq!(hist[1]["role"], json!("assistant"), "{c:?}");
    assert_eq!(c[2], json!("mid"), "{c:?}");
}

// ── the row event ──────────────────────────────────────────────────────

/// `watch` announces every row the agent appends to the watcher's inbox,
/// content-free without `body`; `unwatch` stops it; a watcher with no inbox is
/// refused.
#[tokio::test]
async fn watch_announces_each_appended_row_until_unwatch() {
    let tmp = TempDir::new().unwrap();
    let (kernel, ai) = mk_kernel(&tmp, "watch").await;
    let refused = call(
        &kernel,
        ai.as_str(),
        json!({"type": "watch", "watcher": "nobody"}),
    )
    .await;
    assert_eq!(refused["reason"], json!("no_consumer"), "{refused}");

    let mut rx = kernel.ensure_inbox(&AgentId::from("ui_probe"));
    let w = call(
        &kernel,
        ai.as_str(),
        json!({"type": "watch", "watcher": "ui_probe"}),
    )
    .await;
    assert_eq!(
        w,
        json!({"watching": true, "watcher": "ui_probe", "body": false})
    );
    let ids = fantastic_kernel::test_support::as_agent(
        ai.clone(),
        crate::memory::save_history(&ai, &kernel, &[json!({"role": "user", "content": "hello"})]),
    )
    .await
    .expect("append");
    let ev = rx.try_recv().expect("a row event").into_payload();
    assert_eq!(
        ev,
        json!({"type": "row", "source": ai.as_str(),
               "row": {"id": ids[0], "kind": "user", "role": "user", "bytes": 5}}),
        "a content-free digest"
    );

    // an assistant row's cost rides the same event (#970); its content stays out
    let cost = json!({"usd": 0.25, "uncached_usd": 0.25, "running": {"usd": 0.25, "priced_passes": 1, "unpriced_passes": 0}});
    let ids = fantastic_kernel::test_support::as_agent(
        ai.clone(),
        crate::memory::save_history(
            &ai,
            &kernel,
            &[json!({"role": "assistant", "content": "hi", "attributes": {"cost": cost}})],
        ),
    )
    .await
    .expect("append");
    let ev = rx.try_recv().expect("a row event").into_payload();
    assert_eq!(
        ev,
        json!({"type": "row", "source": ai.as_str(),
               "row": {"id": ids[0], "kind": "assistant", "role": "assistant", "bytes": 2, "cost": cost}})
    );

    let u = call(
        &kernel,
        ai.as_str(),
        json!({"type": "unwatch", "watcher": "ui_probe"}),
    )
    .await;
    assert_eq!(u["watching"], json!(false), "{u}");
    fantastic_kernel::test_support::as_agent(
        ai.clone(),
        crate::memory::save_history(&ai, &kernel, &[json!({"role": "user", "content": "again"})]),
    )
    .await
    .expect("append");
    assert!(rx.try_recv().is_none(), "no event after unwatch");
}

// ── fail loud: no store, no conversation ───────────────────────────────

/// An AI agent whose record names no `memory_store_id` refuses at boot and fails
/// its pass — nothing falls back to RAM.
#[tokio::test]
async fn an_agent_without_a_memory_store_fails_loud() {
    let tmp = TempDir::new().unwrap();
    let (kernel, ai) = mk_kernel(&tmp, "nostore").await;
    set_meta(&kernel, &ai, json!({"memory_store_id": null})).await;
    let boot = call(&kernel, ai.as_str(), json!({"type": "boot"})).await;
    assert_eq!(boot["reason"], json!("missing_arg"), "{boot}");
    assert_eq!(boot["arg"], json!("memory_store_id"), "{boot}");
    let out = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(ai.clone(), json!({"type": "history"}))],
    )
    .await
    .remove(0);
    assert!(
        out.result["error"]
            .as_str()
            .is_some_and(|e| e.starts_with("MemoryStoreError: ") && e.contains("memory_store_id")),
        "{:?}",
        out.result
    );
    // the text comes from `res/refusals.txt` (#760), word for word what the code built before
    let want = format!(
        "{ai}: no `memory_store_id` — an AI agent keeps its conversation in a memory store \
         and runs without none. Create one (e.g. a ram_store), set memory_store_id on {ai}, \
         and give {ai} a line on it (in its `can`, the store with `call` of `append`, `read` and `search`)"
    );
    assert!(
        out.result["error"]
            .as_str()
            .is_some_and(|e| e.ends_with(&want)),
        "{:?}",
        out.result
    );
}

/// The memory layer's other texts (#760): read from `res/refusals.txt`, word for word what
/// the code built before.
#[test]
fn the_memory_texts_read_as_the_code_built_them() {
    let hint = crate::REFUSALS.render("memory.store_failed_hint", &[("hint", "make one")]);
    assert_eq!(hint, " (hint: make one)");
    let failed = crate::REFUSALS.render(
        "memory.store_failed",
        &[
            ("self_id", "ai"),
            ("store", "'mem'"),
            ("verb", "append"),
            ("err", "boom"),
            ("hint", &hint),
        ],
    );
    assert_eq!(
        failed,
        "ai: memory store 'mem' append failed: boom (hint: make one)"
    );
    assert_eq!(
        crate::REFUSALS.render("memory.keep_no_reply", &[("of", "7")]),
        "keep: there is no reply with id 7 in your conversation"
    );
}

/// THE SENT ORDER ([`crate::memory::sent_order`]): a row the pass's request held (id up to
/// its `parent`) keeps its place; a row from outside that landed after the request was sent
/// follows the pass's answer; a row the pass wrote itself (a `recall`) stays in the pass.
#[test]
fn sent_order_moves_only_what_the_request_did_not_hold() {
    let u = |id: i64, c: &str| json!({"role": "user", "content": c, "id": id});
    let order = |rows: Vec<Value>| -> Vec<i64> {
        crate::memory::sent_order(rows.into_iter().map(Into::into).collect())
            .iter()
            .filter_map(|r| r["id"].as_i64())
            .collect()
    };
    // a batch's three replies, all in the request: nothing moves
    let read = vec![
        u(1, "r1"),
        u(2, "r2"),
        u(3, "r3"),
        json!({"role": "assistant", "content": "a", "id": 4, "parent": 3}),
    ];
    assert_eq!(order(read), [1, 2, 3, 4]);
    // a message that landed while the pass worked: after the answer
    let mid = vec![
        u(1, "task"),
        u(2, "mid"),
        json!({"role": "assistant", "content": "a", "id": 3, "parent": 1}),
    ];
    assert_eq!(order(mid), [1, 3, 2]);
    // the pass's own recall row stays before its answer; the arrival follows
    let own = vec![
        u(1, "task"),
        u(2, "mid"),
        json!({"role": "user", "content": "[recall 9]", "kind": "recall", "id": 3}),
        json!({"role": "assistant", "content": "a", "id": 4, "parent": 1}),
    ];
    assert_eq!(order(own), [1, 3, 4, 2]);
}

fn incoming(text: &str, origin: &str) -> crate::life::Incoming {
    crate::life::Incoming {
        text: text.to_string(),
        client_id: "cli".to_string(),
        origin: origin.to_string(),
        notice: false,
        attached: None,
    }
}

/// Arrivals that come together land in the head in the order of their ids (#868): the
/// sort by id never moves a row a request already carried.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn arrivals_that_come_together_land_in_the_order_of_their_ids() {
    let tmp = TempDir::new().unwrap();
    let (kernel, ai) = mk_kernel(&tmp, "arr_order").await;
    let mut tasks = Vec::new();
    for n in 0..24 {
        let (k, a) = (Arc::clone(&kernel), ai.clone());
        tasks.push(tokio::spawn(async move {
            as_agent(
                a.clone(),
                crate::life::arrived(&k, &a, incoming(&format!("m{n}"), "cli"), false),
            )
            .await
            .expect("stored")
        }));
    }
    for t in tasks {
        t.await.unwrap();
    }
    let head = as_agent(ai.clone(), crate::memory::load_history(&ai, &kernel, false))
        .await
        .expect("the head");
    let ids: Vec<i64> = head.iter().filter_map(|r| r["id"].as_i64()).collect();
    assert_eq!(ids.len(), 24);
    assert!(
        ids.windows(2).all(|w| w[0] < w[1]),
        "the head is not in id order: {ids:?}"
    );
}

/// A refused append gives the gate and the debt back: the next arrival is stored and the agent
/// owes nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_arrival_releases_the_gate_and_its_debt() {
    let tmp = TempDir::new().unwrap();
    let (kernel, ai) = mk_kernel(&tmp, "arr_refused").await;
    let huge = "x".repeat(2_000_000);
    let refused = as_agent(
        ai.clone(),
        crate::life::arrived(&kernel, &ai, incoming("too big", &huge), false),
    )
    .await;
    assert!(refused.is_err(), "a row over the cap is refused");
    let next = tokio::time::timeout(
        Duration::from_secs(10),
        as_agent(
            ai.clone(),
            crate::life::arrived(&kernel, &ai, incoming("fine", "cli"), false),
        ),
    )
    .await
    .expect("the gate was never released");
    assert!(next.is_ok(), "{next:?}");
    assert_eq!(
        crate::state::state_for(&kernel, &ai)
            .life
            .lock()
            .unwrap()
            .open,
        0,
        "nothing is owed"
    );
}

/// A long history is read in time that grows with its length, not with its square (#1319).
#[test]
fn a_long_history_is_read_without_comparing_every_answer_with_every_other() {
    let n = 40_000;
    let mut rows = Vec::new();
    for k in 0..n {
        let id = 2 * k + 1;
        rows.push(
            json!({"role": "user", "id": id, "attributes": {"source": "me"},
            "content": format!("[reply to {id} · notes read]\nbody")}),
        );
        rows.push(json!({"role": "assistant", "id": id + 1, "parent": id, "content": "ok"}));
    }
    rows.push(json!({"kind": "keep", "id": 2 * n + 1, "of": 1, "summary": "late"}));
    let started = std::time::Instant::now();
    let read = crate::memory::chat_rows(rows.into_iter().map(Into::into).collect(), "me");
    assert!(crate::history_view::unsummarised_large(&read, "me").is_empty());
    let took = started.elapsed();
    assert_eq!(read.len(), 2 * n);
    assert!(
        read.windows(2)
            .all(|w| w[0]["id"].as_i64() < w[1]["id"].as_i64()),
        "the order moved"
    );
    assert!(took < std::time::Duration::from_secs(8), "took {took:?}");
}
