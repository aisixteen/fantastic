//! `context_fold`: the operator folds a chosen range of the view into one fold row.
//! The view before the range stays byte-identical, the fold sits where the range
//! began, the rows after stay in place; the fold is the automatic fold's own shape,
//! reachable by `history {fold}` and `grep`; every refusal names its reason.
//!
//! A child of `tests`, so it drives the same harness: a real `ram_store` under the
//! root, the mock provider, and `mk_kernel` backends.

use super::*;
use fantastic_kernel::test_support::as_agent;

const DONE: &str = "finished";

/// One verb sent to the agent; its result.
async fn verb(kernel: &Arc<Kernel>, agent: &AgentId, payload: Value) -> Value {
    crate::tests::settled(
        kernel,
        fantastic_kernel::test_support::send_settled(
            kernel,
            vec![Item::new(agent.clone(), payload)],
        ),
    )
    .await
    .remove(0)
    .result
}

/// Every row of the agent in its store, bookkeeping included.
async fn store(kernel: &Arc<Kernel>, agent: &AgentId) -> Vec<Value> {
    let res = as_agent(
        agent.clone(),
        crate::memory::store_call(agent, kernel, json!({"type": "read"})),
    )
    .await
    .expect("store read");
    res["rows"].as_array().cloned().unwrap_or_default()
}

/// The persisted view's ids, in order.
async fn view_ids(kernel: &Arc<Kernel>, agent: &AgentId) -> Vec<i64> {
    as_agent(agent.clone(), crate::memory::load_view(agent, kernel))
        .await
        .expect("store read")
        .expect("a view is persisted")["ids"]
        .as_array()
        .expect("ids")
        .iter()
        .filter_map(|e| e["id"].as_i64())
        .collect()
}

/// The message list the next pass would send, as the model view assembles it, for a
/// message `next` that arrives now (#795: its row is the newest; not stored here, so the
/// history stays the test's).
async fn messages(kernel: &Arc<Kernel>, agent: &AgentId) -> Vec<Value> {
    let state = crate::state::state_for(kernel, agent);
    let (mut msgs, _) = as_agent(
        agent.clone(),
        crate::assembly::assemble_messages(
            agent,
            &state,
            kernel,
            "c",
            crate::caching::Caching::ProviderCache,
        ),
    )
    .await
    .expect("assemble");
    msgs.push(json!({"role": "user", "content": "next"}));
    msgs
}

/// Alternating user/assistant rows, each with its own text; their ids in order.
async fn send_all(kernel: &Arc<Kernel>, agent: &AgentId, texts: &[&str]) -> Vec<i64> {
    let mut ids = Vec::new();
    for (i, t) in texts.iter().enumerate() {
        let role = if i % 2 == 0 { "user" } else { "assistant" };
        ids.push(put_row(kernel, agent, json!({"role": role, "content": t})).await);
    }
    ids
}

/// The fold row with this id, from the store.
fn fold_of(rows: &[Value], fid: i64) -> Value {
    rows.iter()
        .find(|r| r["id"].as_i64() == Some(fid) && r["kind"] == "fold")
        .cloned()
        .unwrap_or_else(|| panic!("no fold {fid} in {rows:?}"))
}

fn refs(row: &Value) -> Vec<i64> {
    row["refs"]
        .as_array()
        .expect("refs")
        .iter()
        .filter_map(Value::as_i64)
        .collect()
}

const SIX: [&str; 6] = [
    "question one about the parser",
    "answer one, the parser reads tokens",
    "question two about the lexer",
    "answer two, the lexer splits lines",
    "question three about the printer",
    "answer three, the printer writes bytes",
];

#[tokio::test]
async fn the_default_range_is_the_rows_after_the_last_clear() {
    // No `from`/`to`: the range starts after the clear and ends at the last row.
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "cf_default").await;
    send_all(&kernel, &backend, &["old one", "old two"]).await;
    let clear = verb(
        &kernel,
        &backend,
        json!({"type": "context_clear", "why": "next task"}),
    )
    .await;
    let cleared = clear["cleared"].as_i64().expect("the clear row");
    let ids = send_all(&kernel, &backend, &["task one", "task two", "task three"]).await;

    let out = verb(
        &kernel,
        &backend,
        json!({"type": "context_fold", "summary": "the first task\n\nDONE: all three"}),
    )
    .await;
    assert_eq!(out["rows"], 3, "{out}");
    assert_eq!(out["summarized"], true, "{out}");
    let fid = out["folded"].as_i64().expect("the fold's id");

    let rows = store(&kernel, &backend).await;
    let fold = fold_of(&rows, fid);
    assert_eq!(refs(&fold), ids, "the members are the rows after the clear");
    assert_eq!(fold["kind"], "fold");
    assert_eq!(fold["level"], 1);
    assert_eq!(
        fold["content"].as_str().unwrap(),
        format!("[fold {fid} · 3 refs · L1] \"the first task\"\nthe first task\n\nDONE: all three"),
    );
    // the view: the clear, then the fold — nothing after the fold
    assert_eq!(view_ids(&kernel, &backend).await, vec![cleared, fid]);
    let msgs = messages(&kernel, &backend).await;
    assert!(msgs[2]["content"].as_str().unwrap().starts_with("[fold "));
    assert_eq!(
        msgs.len(),
        4,
        "system, clear, fold, the next pass: {msgs:?}"
    );
}

#[tokio::test]
async fn an_explicit_middle_range_leaves_the_rows_around_it_in_place() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "cf_middle").await;
    let ids = send_all(&kernel, &backend, &SIX).await;
    let before = messages(&kernel, &backend).await;

    let out = verb(
        &kernel,
        &backend,
        json!({"type": "context_fold", "from": ids[2], "to": ids[3],
               "summary": "the lexer work\n\nthe lexer splits lines"}),
    )
    .await;
    assert_eq!(out["rows"], 2, "{out}");
    let fid = out["folded"].as_i64().unwrap();

    let after = messages(&kernel, &backend).await;
    // system, and the two rows before the range: byte-identical
    assert_eq!(
        after[..3],
        before[..3],
        "the prefix before the fold is unchanged"
    );
    // the fold, where the range began
    assert!(after[3]["content"]
        .as_str()
        .unwrap()
        .starts_with(&format!("[fold {fid} ·")));
    // the rows after the range, then the next pass, in place
    assert_eq!(
        after[4..],
        before[5..],
        "the rows after the range stay in place"
    );

    assert_eq!(
        view_ids(&kernel, &backend).await,
        vec![ids[0], ids[1], fid, ids[4], ids[5]],
    );
    let rows = store(&kernel, &backend).await;
    assert_eq!(refs(&fold_of(&rows, fid)), vec![ids[2], ids[3]]);
    // nothing deleted: the members are still rows of the store
    for id in &ids {
        assert!(
            rows.iter().any(|r| r["id"].as_i64() == Some(*id)),
            "row {id} kept"
        );
    }
}

#[tokio::test]
async fn a_given_summary_is_used_verbatim_with_no_provider_call() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "cf_verbatim").await;
    let ids = send_all(&kernel, &backend, &SIX[..2]).await;
    let s = script(&backend, vec![], Duration::ZERO);
    let summary = "  Verbatim title \n\n  exact body, kept as given  ";

    let out = verb(
        &kernel,
        &backend,
        json!({"type": "context_fold", "summary": summary}),
    )
    .await;
    assert_eq!(out["summarized"], true, "{out}");
    assert_eq!(s.passes_served(), 0, "the summarizer was not asked");
    let fid = out["folded"].as_i64().unwrap();
    let fold = fold_of(&store(&kernel, &backend).await, fid);
    assert_eq!(
        fold["body"].as_str(),
        Some(summary),
        "the body is the summary"
    );
    assert_eq!(refs(&fold), ids);
    assert_eq!(
        fold["content"].as_str().unwrap(),
        format!("[fold {fid} · 2 refs · L1] \"Verbatim title\"\n{summary}"),
    );
}

#[tokio::test]
async fn an_absent_summary_calls_the_summarizer_once() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "cf_absent").await;
    let ids = send_all(&kernel, &backend, &SIX[..2]).await;
    let s = script(
        &backend,
        vec![pass("Summarised title\n\nASKED: the parser\nDONE: read it")],
        Duration::ZERO,
    );

    let out = verb(&kernel, &backend, json!({"type": "context_fold"})).await;
    assert_eq!(s.passes_served(), 1, "the summarizer ran once: {out}");
    assert_eq!(out["summarized"], true, "{out}");
    assert_eq!(out["rows"], 2);
    let fid = out["folded"].as_i64().unwrap();
    let fold = fold_of(&store(&kernel, &backend).await, fid);
    assert_eq!(refs(&fold), ids);
    assert!(
        fold["content"].as_str().unwrap().starts_with(&format!(
            "[fold {fid} · 2 refs · L1] \"Summarised title\"\nASKED: the parser"
        )),
        "{fold}"
    );
}

#[tokio::test]
async fn a_summarizer_that_gives_nothing_folds_the_titles_and_says_so() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "cf_degraded").await;
    send_all(&kernel, &backend, &SIX[..2]).await;
    script(&backend, vec![pass("   ")], Duration::ZERO);

    let out = verb(&kernel, &backend, json!({"type": "context_fold"})).await;
    assert_eq!(out["summarized"], false, "{out}");
    let fid = out["folded"].as_i64().unwrap();
    let fold = fold_of(&store(&kernel, &backend).await, fid);
    assert!(
        fold["content"]
            .as_str()
            .unwrap()
            .contains("(summary unavailable"),
        "{fold}"
    );
}

#[tokio::test]
async fn history_fold_returns_the_members_of_an_operator_fold() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "cf_history").await;
    let ids = send_all(&kernel, &backend, &SIX[..4]).await;
    let out = verb(
        &kernel,
        &backend,
        json!({"type": "context_fold", "from": ids[1], "to": ids[2], "summary": "middle"}),
    )
    .await;
    let fid = out["folded"].as_i64().unwrap();

    let h = verb(&kernel, &backend, json!({"type": "history", "fold": fid})).await;
    assert_eq!(h["fold"]["id"], fid, "{h}");
    assert_eq!(h["fold"]["members"], 2, "{h}");
    assert_eq!(h["fold"]["summary"], "middle", "{h}");
    let member_ids: Vec<i64> = h["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["id"].as_i64())
        .collect();
    assert_eq!(member_ids, vec![ids[1], ids[2]]);
}

#[tokio::test]
async fn grep_reaches_the_rows_an_operator_fold_hides() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "cf_grep").await;
    let ids = send_all(&kernel, &backend, &SIX).await;
    verb(
        &kernel,
        &backend,
        json!({"type": "context_fold", "from": ids[2], "to": ids[3], "summary": "lexer"}),
    )
    .await;
    let g = verb(
        &kernel,
        &backend,
        json!({"type": "grep", "query": "lexer splits lines"}),
    )
    .await;
    assert_eq!(g["total"], 1, "{g}");
    assert_eq!(g["matches"][0]["id"], ids[3], "{g}");
}

#[tokio::test]
async fn a_range_refuses_an_empty_range_and_an_id_outside_the_view() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "cf_refuse").await;
    let ids = send_all(&kernel, &backend, &SIX[..4]).await;

    let empty = verb(
        &kernel,
        &backend,
        json!({"type": "context_fold", "from": ids[3], "to": ids[1], "summary": "x"}),
    )
    .await;
    assert_eq!(empty["reason"], "bad_arg", "{empty}");
    assert_eq!(empty["arg"], "to", "{empty}");

    let unknown_from = verb(
        &kernel,
        &backend,
        json!({"type": "context_fold", "from": 999_999, "summary": "x"}),
    )
    .await;
    assert_eq!(unknown_from["reason"], "bad_arg", "{unknown_from}");
    assert_eq!(unknown_from["arg"], "from", "{unknown_from}");

    let unknown_to = verb(
        &kernel,
        &backend,
        json!({"type": "context_fold", "to": 999_999, "summary": "x"}),
    )
    .await;
    assert_eq!(unknown_to["arg"], "to", "{unknown_to}");

    // nothing was written by any refusal
    assert!(store(&kernel, &backend)
        .await
        .iter()
        .all(|r| r["kind"] != "fold"));
}

#[tokio::test]
async fn a_range_refuses_to_cross_a_clear_or_to_cut_a_fold() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "cf_cross").await;
    let ids = send_all(&kernel, &backend, &SIX[..5]).await;
    let inner = verb(
        &kernel,
        &backend,
        json!({"type": "context_fold", "from": ids[2], "to": ids[3], "summary": "inner"}),
    )
    .await;
    let fid = inner["folded"].as_i64().expect("the fold's id");

    // the view is [ids0, ids1, fold, ids4]: a member of the fold is no row of it, so a
    // range cannot start or end inside the fold
    for (arg, range) in [
        ("from", json!({"from": ids[3], "to": ids[4]})),
        ("to", json!({"from": ids[0], "to": ids[2]})),
    ] {
        let mut call = json!({"type": "context_fold", "summary": "x"});
        call.as_object_mut()
            .unwrap()
            .extend(range.as_object().unwrap().clone());
        let inside = verb(&kernel, &backend, call).await;
        assert_eq!(inside["reason"], "bad_arg", "{inside}");
        assert_eq!(inside["arg"], arg, "{inside}");
    }

    // a view that shows the fold AND its members (a stale array: the head is the view):
    // a range that holds the fold and only some of them cuts it
    as_agent(
        backend.clone(),
        crate::memory::save_view(
            &backend,
            &kernel,
            &[],
            &[json!({"id": 999_999, "res": "full"})],
            1000,
            "test",
        ),
    )
    .await
    .expect("view saved");
    let cut = verb(
        &kernel,
        &backend,
        json!({"type": "context_fold", "from": ids[3], "to": fid, "summary": "x"}),
    )
    .await;
    assert_eq!(cut["reason"], "bad_arg", "{cut}");
    assert!(
        cut["error"]
            .as_str()
            .unwrap()
            .contains("crosses a fold or clear"),
        "{cut}"
    );
    let folds = |rows: Vec<Value>| rows.iter().filter(|r| r["kind"] == "fold").count();
    assert_eq!(
        folds(store(&kernel, &backend).await),
        1,
        "no refusal wrote a fold"
    );

    let clear = verb(&kernel, &backend, json!({"type": "context_clear"})).await;
    let cleared = clear["cleared"].as_i64().unwrap();
    let after = send_all(&kernel, &backend, &["after one", "after two"]).await;
    // the view is [clear, after one, after two]: this range starts on the clear
    let crosses_clear = verb(
        &kernel,
        &backend,
        json!({"type": "context_fold", "from": cleared, "to": after[1], "summary": "x"}),
    )
    .await;
    assert_eq!(crosses_clear["reason"], "bad_arg", "{crosses_clear}");
    assert!(crosses_clear["error"]
        .as_str()
        .unwrap()
        .contains("crosses a fold or clear"));
}

/// A RANGE TAKES A WHOLE FOLD (#1355): a second rewind to a point before the first one
/// folds the first one's fold with the rows around it. The first fold stays a row of the
/// store and opens as before.
#[tokio::test]
async fn a_range_takes_a_whole_fold_so_a_second_rewind_goes_before_the_first() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "cf_twice").await;
    let ids = send_all(&kernel, &backend, &SIX).await;
    let before = messages(&kernel, &backend).await;

    // the first rewind: back to ids[3]
    let first = verb(
        &kernel,
        &backend,
        json!({"type": "context_fold", "from": ids[4], "summary": "set aside once"}),
    )
    .await;
    let f1 = first["folded"].as_i64().expect("the first fold");
    let later = send_all(&kernel, &backend, &["a new question", "a new answer"]).await;
    assert_eq!(
        view_ids(&kernel, &backend).await,
        vec![ids[0], ids[1], ids[2], ids[3], f1]
    );

    // the second: back to ids[1], before the first one's point
    let second = verb(
        &kernel,
        &backend,
        json!({"type": "context_fold", "from": ids[2], "summary": "set aside twice"}),
    )
    .await;
    let f2 = second["folded"].as_i64().unwrap_or_else(|| panic!("{second}"));
    assert_eq!(second["rows"], 5, "{second}");
    assert_eq!(view_ids(&kernel, &backend).await, vec![ids[0], ids[1], f2]);

    let rows = store(&kernel, &backend).await;
    let fold = fold_of(&rows, f2);
    assert_eq!(
        refs(&fold),
        vec![ids[2], ids[3], f1, later[0], later[1]],
        "the first fold is a member, whole"
    );
    assert_eq!(fold["level"], 2, "one above the fold it holds");
    assert_eq!(refs(&fold_of(&rows, f1)), vec![ids[4], ids[5]]);

    // the request: as it was up to ids[1], then the one fold, then what comes next
    let after = messages(&kernel, &backend).await;
    assert_eq!(after[..3], before[..3], "the rows before the point");
    assert!(after[3]["content"]
        .as_str()
        .unwrap()
        .starts_with(&format!("[fold {f2} ·")));
    assert_eq!(after.len(), 5, "system, two rows, the fold, the next: {after:?}");
    let sent = Value::Array(after).to_string();
    for gone in SIX[2..].iter().chain(&["a new question", "set aside once"]) {
        assert!(!sent.contains(gone), "{gone} is in the request");
    }

    // what was set aside is read by `history`, the first fold one step down
    let open = verb(&kernel, &backend, json!({"type": "history", "fold": f2})).await;
    let members: Vec<i64> = open["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .filter_map(|r| r["id"].as_i64())
        .collect();
    assert_eq!(members, vec![ids[2], ids[3], f1, later[0], later[1]]);
    let inner = verb(&kernel, &backend, json!({"type": "history", "fold": f1})).await;
    assert_eq!(inner["fold"]["members"], 2, "{inner}");
}

/// THE REWIND AND THE CACHED PROMPT (#1355): a chat goes back to a message by one
/// `context_fold` from the row after it, with a given text. The request after it is the
/// request before it, byte for byte, up to that message; then the fold; nothing of the
/// later rows, and the provider was not asked for the fold.
#[tokio::test]
async fn a_rewind_keeps_the_request_up_to_the_chosen_message_byte_for_byte() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "cf_rewind").await;
    let s = script(
        &backend,
        vec![
            pass(format!("ANSWER-ONE\n{DONE}")),
            pass(format!("ANSWER-WRONG-TURN\n{DONE}")),
            pass(format!("ANSWER-THREE\n{DONE}")),
        ],
        Duration::ZERO,
    );
    let say = |text: &'static str| {
        verb(
            &kernel,
            &backend,
            json!({"type": "send", "client_id": "cli", "text": text}),
        )
    };
    say("QUESTION-ONE").await;
    say("QUESTION-WRONG-TURN").await;
    assert_eq!(s.passes_served(), 2, "one request an exchange");
    // what the provider was sent, without the mark of where its cache ends
    let sent = |n: usize| -> Vec<String> {
        s.request_messages(n)
            .into_iter()
            .map(|mut m| {
                m.as_object_mut().map(|o| o.remove(crate::caching::CACHE_MARK));
                m.to_string()
            })
            .collect()
    };
    let before = sent(1);
    assert!(before.last().unwrap().contains("QUESTION-WRONG-TURN"));
    // the chosen message is the first answer: the row before the wrong question
    let keep = before.len() - 1;
    let from = store(&kernel, &backend)
        .await
        .iter()
        .find(|r| {
            r["content"]
                .as_str()
                .is_some_and(|c| c.contains("QUESTION-WRONG-TURN"))
        })
        .and_then(|r| r["id"].as_i64())
        .expect("the wrong question's row");

    let out = verb(
        &kernel,
        &backend,
        json!({"type": "context_fold", "from": from, "summary": "REWOUND-HERE"}),
    )
    .await;
    let fid = out["folded"].as_i64().unwrap_or_else(|| panic!("{out}"));
    assert_eq!(s.passes_served(), 2, "the fold asked the provider nothing");

    say("QUESTION-THREE").await;
    assert_eq!(s.passes_served(), 3);
    let after = sent(2);
    assert_eq!(
        after[..keep].concat(),
        before[..keep].concat(),
        "the request up to the chosen message, byte for byte"
    );
    assert!(before[keep - 1].contains("ANSWER-ONE"), "{before:?}");
    assert!(
        after[keep].contains(&format!("[fold {fid} ·")) && after[keep].contains("REWOUND-HERE"),
        "the fold follows: {after:?}"
    );
    assert_eq!(after.len(), keep + 2, "then the next message: {after:?}");
    assert!(after[keep + 1].contains("QUESTION-THREE"));
    assert!(
        !after.concat().contains("WRONG-TURN"),
        "nothing of the later rows: {after:?}"
    );
    // set aside, not deleted
    assert!(store(&kernel, &backend).await.iter().any(|r| r["content"]
        .as_str()
        .is_some_and(|c| c.contains("ANSWER-WRONG-TURN"))));
}

/// A rewind over a tail that ends with a call no reply came to and a stopped answer
/// (#1355): the page stops the running answer, then folds from the row after the chosen one.
#[tokio::test]
async fn a_rewind_takes_a_tail_that_ends_with_an_unanswered_call_and_a_stopped_answer() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "cf_tail").await;
    let ids = send_all(&kernel, &backend, &SIX[..3]).await;
    let before = messages(&kernel, &backend).await;
    let asked = crate::tests::call_envelope(
        "nobody",
        json!({"type": "send", "text": "work"}),
        Some("self"),
    );
    let call = put_row(
        &kernel,
        &backend,
        json!({"role": "assistant", "content": format!("on it {asked}"), "parent": ids[2]}),
    )
    .await;
    let cut = put_row(
        &kernel,
        &backend,
        json!({"role": "assistant", "content": "half an ans", "parent": call}),
    )
    .await;
    let stopped = put_row(
        &kernel,
        &backend,
        json!({"role": "user", "kind": "stopped", "parent": cut,
               "content": crate::stream_parts::stop_rows("half an ans", "cli").1}),
    )
    .await;

    let out = verb(
        &kernel,
        &backend,
        json!({"type": "context_fold", "from": ids[2], "summary": "set aside"}),
    )
    .await;
    let fid = out["folded"].as_i64().unwrap_or_else(|| panic!("{out}"));
    assert_eq!(out["rows"], 4, "{out}");
    assert_eq!(view_ids(&kernel, &backend).await, vec![ids[0], ids[1], fid]);
    assert_eq!(
        refs(&fold_of(&store(&kernel, &backend).await, fid)),
        vec![ids[2], call, cut, stopped]
    );
    let after = messages(&kernel, &backend).await;
    assert_eq!(after[..3], before[..3], "the rows before the point");
    assert_eq!(after.len(), 5, "system, two rows, the fold, the next: {after:?}");
}

#[tokio::test]
async fn a_default_range_after_a_fold_that_ends_the_view_is_empty() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "cf_empty_default").await;
    send_all(&kernel, &backend, &SIX[..2]).await;
    let whole = verb(
        &kernel,
        &backend,
        json!({"type": "context_fold", "summary": "all of it"}),
    )
    .await;
    assert!(whole["folded"].as_i64().is_some(), "{whole}");

    // the view is now the one fold: nothing lies after it
    let again = verb(
        &kernel,
        &backend,
        json!({"type": "context_fold", "summary": "nothing"}),
    )
    .await;
    assert_eq!(again["reason"], "bad_arg", "{again}");
    assert_eq!(again["arg"], "to", "{again}");
}

#[tokio::test]
async fn a_bad_argument_is_refused_by_name() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "cf_bad_args").await;
    send_all(&kernel, &backend, &SIX[..2]).await;

    for (args, arg) in [
        (json!({"from": "not an id"}), "from"),
        (json!({"to": true}), "to"),
        (json!({"summary": 5}), "summary"),
        (json!({"summary": "   "}), "summary"),
    ] {
        let mut payload = json!({"type": "context_fold"});
        for (k, v) in args.as_object().unwrap() {
            payload[k] = v.clone();
        }
        let out = verb(&kernel, &backend, payload).await;
        assert_eq!(out["reason"], "bad_arg", "{out}");
        assert_eq!(out["arg"], arg, "{out}");
    }
    assert!(store(&kernel, &backend)
        .await
        .iter()
        .all(|r| r["kind"] != "fold"));
}

#[tokio::test]
async fn a_pass_running_for_the_agent_refuses_the_fold() {
    // The FIFO lock is held for the whole pass: a fold now would move the view under it.
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "cf_running").await;
    send_all(&kernel, &backend, &SIX[..2]).await;
    let s = script(&backend, vec![pass(DONE)], Duration::ZERO);
    // the pass is held at its request while the fold is tried
    let release = s.hold_next();
    let k2 = Arc::clone(&kernel);
    let b2 = backend.clone();
    let pass_task = tokio::spawn(async move {
        crate::tests::settled(
            &k2,
            fantastic_kernel::test_support::send_settled(
                &k2,
                vec![Item::new(
                    b2,
                    json!({"type": "send", "client_id": "cli", "text": "go"}),
                )],
            ),
        )
        .await
    });
    assert!(
        crate::tests::until_passes(&s, 1).await,
        "the pass reached the model"
    );

    // sent without a settle: the pass is held, so the agent is not quiet until the release
    let out = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            backend.clone(),
            json!({"type": "context_fold", "summary": "mid-pass"}),
        )],
    )
    .await
    .remove(0)
    .result;
    release.notify_one();
    assert_eq!(out["reason"], "locked", "{out}");
    assert!(
        out["error"].as_str().unwrap().contains("a pass is running"),
        "{out}"
    );

    pass_task.await.unwrap();
    assert!(
        store(&kernel, &backend)
            .await
            .iter()
            .all(|r| r["kind"] != "fold"),
        "the refused fold wrote nothing"
    );
}

#[tokio::test]
async fn a_view_array_naming_a_missing_row_is_no_view() {
    // A stale array (a row the store no longer has) is not the view: the head is.
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "cf_stale").await;
    let ids = send_all(&kernel, &backend, &SIX[..3]).await;
    as_agent(
        backend.clone(),
        crate::memory::save_view(
            &backend,
            &kernel,
            &[],
            &[json!({"id": 999_999, "res": "full"})],
            1000,
            "test",
        ),
    )
    .await
    .expect("view saved");

    let out = verb(
        &kernel,
        &backend,
        json!({"type": "context_fold", "summary": "all three"}),
    )
    .await;
    assert_eq!(out["rows"], 3, "{out}");
    let fid = out["folded"].as_i64().unwrap();
    assert_eq!(refs(&fold_of(&store(&kernel, &backend).await, fid)), ids);
}

/// A message that arrives while the fold's summary is written waits for the fold: its pass
/// reads the folded view, never the one the fold is about to replace (#1319).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_that_arrives_during_the_summary_is_read_over_the_fold() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "cf_arrival").await;
    send_all(&kernel, &backend, &SIX[..2]).await;
    let s = script(
        &backend,
        vec![
            pass("Summarised title\n\nDONE: read it"),
            // the first pass after a boot asks what to recall
            pass(r#"{"expand": [], "why": "fine"}"#),
            pass(DONE),
        ],
        Duration::ZERO,
    );
    let release = s.hold_next();
    let (k, b) = (Arc::clone(&kernel), backend.clone());
    let folding = tokio::spawn(async move { verb(&k, &b, json!({"type": "context_fold"})).await });
    assert!(crate::tests::until_passes(&s, 1).await, "the summary asked");

    let sent = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            backend.clone(),
            json!({"type": "send", "client_id": "cli", "text": "go"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(sent["accepted"], true, "{sent}");
    let state = crate::state::state_for(&kernel, &backend);
    let unread = state.life.lock().unwrap().unread.len();
    assert_eq!(unread, 1, "the message waits unread");
    release.notify_one();
    let out = folding.await.unwrap();
    assert!(out["folded"].is_i64(), "{out}");
    assert!(crate::tests::settle(&kernel).await, "never quiet");
    assert_eq!(s.passes_served(), 3, "the summary, then one pass");
    let read = s.request(2);
    assert!(read.contains("Summarised title"), "{read}");
    assert!(!read.contains(SIX[1]), "{read}");
}

// ── a way back and the questions asked after the chosen message (#1260, #1355) ──

/// The row the chat's own `inquiry` leaves: its reply to itself, the question in it.
fn asked_row(own: &str, re: i64, text: &str) -> Value {
    let tag = crate::route::header::reply_head(
        crate::grammar::Grammar::shipped(),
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

/// A question the chat asked, stored as its row; its `re`.
async fn asks(kernel: &Arc<Kernel>, chat: &AgentId, text: &str) -> i64 {
    let re = kernel.mint_id();
    put_row(kernel, chat, asked_row(chat.as_str(), re, text)).await;
    re
}

/// The chat as a restarted kernel finds it: its state dropped, booted again.
async fn restart(kernel: &Arc<Kernel>, chat: &AgentId) {
    crate::state::drop_state(kernel, chat);
    let r = verb(kernel, chat, json!({"type": "boot"})).await;
    assert!(r.is_null(), "{r}");
}

/// The `re` of every question the chat holds open, oldest first, as `inquiries` lists them.
async fn open(kernel: &Arc<Kernel>, chat: &AgentId) -> Vec<i64> {
    let listed = verb(kernel, chat, json!({"type": "inquiries"})).await;
    listed["inquiries"]
        .as_array()
        .expect("inquiries")
        .iter()
        .filter_map(|q| q["re"].as_i64())
        .collect()
}

/// The `re` of every `inquiry_closed` the chat published since the last read.
fn closed(rx: &mut fantastic_kernel::inbox::InboxReceiver) -> Vec<i64> {
    let mut out = Vec::new();
    while let Some(v) = rx.try_recv() {
        let p = v.into_payload();
        if p["type"] == json!(crate::asked::CLOSED) {
            out.push(p["re"].as_i64().unwrap_or_default());
        }
    }
    out
}

/// A message to the chat from `page` with `re`; its ack.
async fn answer(kernel: &Arc<Kernel>, page: &AgentId, chat: &AgentId, re: i64) -> Value {
    let a = as_agent(
        page.clone(),
        fantastic_kernel::test_support::settled(
            kernel,
            vec![Item::new(
                chat.clone(),
                json!({"type": "send", "text": "blue", "client_id": "tab", "re": re}),
            )],
        ),
    )
    .await
    .remove(0)
    .result;
    assert!(settle(kernel).await, "the agents never went quiet");
    a
}

/// A chat with a question asked before the message the person goes back to, and one after.
/// Returns the ids of its three messages and the two `re`.
async fn asked_twice(tmp: &TempDir, tag: &str) -> (Arc<Kernel>, AgentId, Vec<i64>, i64, i64) {
    let (kernel, chat) = mk_kernel(tmp, tag).await;
    let mut ids = send_all(&kernel, &chat, &["the task", "a first answer"]).await;
    let early = asks(&kernel, &chat, "which folder?").await;
    ids.push(put_row(&kernel, &chat, json!({"role": "user", "content": "go on"})).await);
    put_row(&kernel, &chat, json!({"role": "assistant", "content": "asking"})).await;
    let late = asks(&kernel, &chat, "which colour?").await;
    put_row(&kernel, &chat, json!({"role": "assistant", "content": "waiting for the colour"})).await;
    restart(&kernel, &chat).await;
    assert_eq!(open(&kernel, &chat).await, vec![early, late]);
    (kernel, chat, ids, early, late)
}

/// The way back closes the question asked after the chosen message, as an answer closes one
/// (its `inquiry_closed`), and leaves the one asked before it; so after a restart. A message
/// sent late with its `re` is a message like any other: that question never had an answer,
/// while a second answer to the other one is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_way_back_closes_the_questions_asked_after_the_chosen_message() {
    let tmp = TempDir::new().unwrap();
    let (kernel, chat, ids, early, late) = asked_twice(&tmp, "cf_back_q").await;
    let mut rx = kernel.ensure_inbox(&chat);
    let out = verb(
        &kernel,
        &chat,
        json!({"type": "context_fold", "from": ids[2], "summary": "went back"}),
    )
    .await;
    assert!(out["folded"].is_i64(), "{out}");
    assert_eq!(open(&kernel, &chat).await, vec![early], "asked before: open");
    assert_eq!(closed(&mut rx), vec![late]);
    let page = add_peer(&kernel, &tmp, &chat).await;
    let to_set_aside = answer(&kernel, &page, &chat, late).await;
    assert_eq!(open(&kernel, &chat).await, vec![early]);
    let first = answer(&kernel, &page, &chat, early).await;
    assert_eq!(closed(&mut rx), vec![early]);
    let again = answer(&kernel, &page, &chat, early).await;
    let keys = |v: &Value| v.as_object().map(|m| m.keys().cloned().collect::<Vec<_>>());
    assert_eq!(keys(&to_set_aside), keys(&first), "an ack either way");
    assert_eq!(
        (again["reason"].as_str(), again["arg"].as_str()),
        (Some("not_found"), Some("re")),
        "{again}"
    );
    assert_eq!(closed(&mut rx), Vec::<i64>::new());
    restart(&kernel, &chat).await;
    assert_eq!(open(&kernel, &chat).await, Vec::<i64>::new());
}

/// After a restart the stored rows say it: the question a way back set aside is closed, the
/// one asked before the chosen message is open.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_set_aside_by_a_way_back_stays_closed_after_a_restart() {
    let tmp = TempDir::new().unwrap();
    let (kernel, chat, ids, early, _late) = asked_twice(&tmp, "cf_back_boot").await;
    verb(
        &kernel,
        &chat,
        json!({"type": "context_fold", "from": ids[2], "summary": "went back"}),
    )
    .await;
    restart(&kernel, &chat).await;
    assert_eq!(open(&kernel, &chat).await, vec![early]);
}

/// A second way back over the first: the question asked between the two is closed too, the
/// one asked before the earlier message stays; and a way back to before every question
/// closes them all.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_way_back_over_the_first_closes_what_was_asked_between() {
    let tmp = TempDir::new().unwrap();
    let (kernel, chat, ids, early, late) = asked_twice(&tmp, "cf_back_two").await;
    let mut rx = kernel.ensure_inbox(&chat);
    verb(
        &kernel,
        &chat,
        json!({"type": "context_fold", "from": ids[2], "summary": "went back"}),
    )
    .await;
    assert_eq!(closed(&mut rx), vec![late]);
    // the chat goes on and asks again
    put_row(&kernel, &chat, json!({"role": "user", "content": "another way"})).await;
    let between = asks(&kernel, &chat, "which size?").await;
    restart(&kernel, &chat).await;
    let mut rx = kernel.ensure_inbox(&chat);
    assert_eq!(open(&kernel, &chat).await, vec![early, between]);
    // back to the first answer: the first way back's fold and the new rows are set aside
    let out = verb(
        &kernel,
        &chat,
        json!({"type": "context_fold", "from": ids[1], "summary": "went back further"}),
    )
    .await;
    assert!(out["folded"].is_i64(), "{out}");
    let mut gone = closed(&mut rx);
    gone.sort_unstable();
    assert_eq!(gone, vec![early, between], "both were asked after that message");
    assert_eq!(open(&kernel, &chat).await, Vec::<i64>::new());
    restart(&kernel, &chat).await;
    assert_eq!(open(&kernel, &chat).await, Vec::<i64>::new());
}

/// The question is answered, then the chat goes back over it: closed once, by its answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_way_back_over_an_answered_question_closes_nothing_twice() {
    let tmp = TempDir::new().unwrap();
    let (kernel, chat, ids, early, late) = asked_twice(&tmp, "cf_back_ans").await;
    let script = script(&chat, vec![pass(DONE)], Duration::ZERO);
    let page = add_peer(&kernel, &tmp, &chat).await;
    let mut rx = kernel.ensure_inbox(&chat);
    answer(&kernel, &page, &chat, late).await;
    assert!(script.passes_served() >= 1, "the answer woke the chat");
    assert_eq!(closed(&mut rx), vec![late]);
    let out = verb(
        &kernel,
        &chat,
        json!({"type": "context_fold", "from": ids[2], "summary": "went back"}),
    )
    .await;
    assert!(out["folded"].is_i64(), "{out}");
    assert_eq!(closed(&mut rx), Vec::<i64>::new());
    assert_eq!(open(&kernel, &chat).await, vec![early]);
}

/// Not decided, so as it was: a fold of a middle range over the row of an open question
/// leaves the question open, also after a restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_middle_fold_over_an_open_question_leaves_it_open() {
    let tmp = TempDir::new().unwrap();
    let (kernel, chat) = mk_kernel(&tmp, "cf_mid_q").await;
    let ids = send_all(&kernel, &chat, &["the task", "a first answer", "go on"]).await;
    let q = asks(&kernel, &chat, "which colour?").await;
    let after = send_all(&kernel, &chat, &["still here", "yes"]).await;
    restart(&kernel, &chat).await;
    let rows = store(&kernel, &chat).await;
    let q_row = rows
        .iter()
        .find(|r| r["content"].as_str().is_some_and(|c| c.contains("which colour?")))
        .and_then(|r| r["id"].as_i64())
        .expect("the question's row");
    let out = verb(
        &kernel,
        &chat,
        json!({"type": "context_fold", "from": ids[2], "to": q_row, "summary": "the middle"}),
    )
    .await;
    let fid = out["folded"].as_i64().unwrap_or_else(|| panic!("{out}"));
    assert_eq!(
        view_ids(&kernel, &chat).await,
        vec![ids[0], ids[1], fid, after[0], after[1]]
    );
    assert_eq!(open(&kernel, &chat).await, vec![q]);
    restart(&kernel, &chat).await;
    assert_eq!(open(&kernel, &chat).await, vec![q]);
}
