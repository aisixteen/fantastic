//! `subagent {fork}`, `mark`, `fork_points` (#425, #1196): a new agent from the first N
//! rows of one.
//! The copy keeps the ids, the card and grants match, the prefix assembles to the
//! same prompt; every refusal names its reason and leaves nothing behind.
//!
//! A child of `tests`, so it drives the same harness: a real `ram_store` under the
//! root, the mock provider, and `mk_kernel` backends.

use super::*;
use crate::helpers::agent_meta;
use fantastic_kernel::test_support::as_agent;

const DONE: &str = "finished";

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

/// A verb sent while a staged pass (`MidPass`) holds the agent: its outcome alone. The
/// agent is never quiet during a staged pass, so a settle could only run out its guard;
/// the outcome arrives the moment the verb answers.
async fn verb_mid_pass(kernel: &Arc<Kernel>, agent: &AgentId, payload: Value) -> Value {
    fantastic_kernel::test_support::send_settled(kernel, vec![Item::new(agent.clone(), payload)])
        .await
        .remove(0)
        .result
}

/// Every row `agent` holds in its store (read AS the agent), bookkeeping included.
async fn store(kernel: &Arc<Kernel>, agent: &AgentId) -> Vec<Value> {
    let res = as_agent(
        agent.clone(),
        crate::memory::store_call(agent, kernel, json!({"type": "read"})),
    )
    .await
    .expect("store read");
    res["rows"].as_array().cloned().unwrap_or_default()
}

fn ids(rows: &[Value]) -> Vec<i64> {
    rows.iter().filter_map(|r| r["id"].as_i64()).collect()
}

/// A finished exchange: a user row and the assistant's answer, linked by `parent`.
async fn exchange(kernel: &Arc<Kernel>, agent: &AgentId, q: &str, a: &str) -> (i64, i64) {
    let u = put_row(kernel, agent, json!({"role": "user", "content": q})).await;
    let r = put_row(
        kernel,
        agent,
        json!({"role": "assistant", "content": a, "parent": u}),
    )
    .await;
    (u, r)
}

/// Three finished exchanges; the ids of every row, in order.
async fn three_exchanges(kernel: &Arc<Kernel>, agent: &AgentId) -> Vec<i64> {
    let mut all = Vec::new();
    for (q, a) in [
        ("question one about the parser", "answer one, tokens"),
        ("question two about the lexer", "answer two, lines"),
        ("question three about the printer", "answer three, bytes"),
    ] {
        let (u, r) = exchange(kernel, agent, q, a).await;
        all.extend([u, r]);
    }
    all
}

async fn fold_over(kernel: &Arc<Kernel>, agent: &AgentId, members: &[i64]) -> i64 {
    let fid = kernel.mint_id();
    put_row(
        kernel,
        agent,
        crate::folds::make_fold(
            members, "the span", "summary", false, fid, members[0], 1, None,
        ),
    )
    .await
}

/// The prompt the agent's next pass would send.
async fn messages(kernel: &Arc<Kernel>, agent: &AgentId) -> Vec<Value> {
    let state = crate::state::state_for(kernel, agent);
    as_agent(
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
    .expect("assemble")
    .0
}

#[tokio::test]
async fn fork_copies_rows_up_to_at_with_their_ids() {
    let tmp = TempDir::new().unwrap();
    let (kernel, parent) = mk_kernel(&tmp, "fk_copy").await;
    let all = three_exchanges(&kernel, &parent).await;
    let at = all[3];
    let out = verb(
        &kernel,
        &parent,
        json!({"type": "subagent", "fork": true, "at": at}),
    )
    .await;
    assert_eq!(out["copied"], 4, "{out}");
    assert_eq!(out["at"], at, "{out}");
    let fork = AgentId::from(out["id"].as_str().expect("the fork's id"));
    let theirs = store(&kernel, &fork).await;
    assert_eq!(
        ids(&theirs),
        all[..4].to_vec(),
        "ids kept, in order, none above"
    );
    assert_eq!(
        theirs,
        store(&kernel, &parent).await[..4].to_vec(),
        "the rows are the parent's, field for field"
    );
}

#[tokio::test]
async fn fork_copies_a_whole_fold_with_its_members() {
    let tmp = TempDir::new().unwrap();
    let (kernel, parent) = mk_kernel(&tmp, "fk_fold").await;
    let all = three_exchanges(&kernel, &parent).await;
    // the first exchange is folded AFTER the second one ran: the fold's id is above `at`
    let fid = fold_over(&kernel, &parent, &all[..2]).await;
    let out = verb(
        &kernel,
        &parent,
        json!({"type": "subagent", "fork": true, "at": all[1]}),
    )
    .await;
    assert_eq!(out["copied"], 3, "{out}");
    let fork = AgentId::from(out["id"].as_str().unwrap());
    let theirs = store(&kernel, &fork).await;
    assert_eq!(
        ids(&theirs),
        vec![all[0], all[1], fid],
        "members, then the fold"
    );
    assert_eq!(theirs[2]["refs"], json!([all[0], all[1]]), "{theirs:?}");
}

#[tokio::test]
async fn fork_refuses_an_at_that_cuts_a_fold() {
    let tmp = TempDir::new().unwrap();
    let (kernel, parent) = mk_kernel(&tmp, "fk_cutfold").await;
    let all = three_exchanges(&kernel, &parent).await;
    fold_over(&kernel, &parent, &all[..4]).await;
    // `at` ends exchange one: two of the fold's four members are before it, two after
    let out = verb(
        &kernel,
        &parent,
        json!({"type": "subagent", "fork": true, "at": all[1], "id": "fk_cutfold_new"}),
    )
    .await;
    assert_eq!(out["reason"], "bad_arg", "{out}");
    assert_eq!(out["at"], all[1], "{out}");
    assert!(!kernel.exists("fk_cutfold_new"), "no agent is created");
}

#[tokio::test]
async fn fork_refuses_an_at_that_cuts_an_exchange() {
    let tmp = TempDir::new().unwrap();
    let (kernel, parent) = mk_kernel(&tmp, "fk_cutturn").await;
    let u = put_row(&kernel, &parent, json!({"role": "user", "content": "go"})).await;
    let call = call_envelope("kernel", json!({"type": "reflect"}), Some("self"));
    let a = put_row(
        &kernel,
        &parent,
        json!({"role": "assistant", "content": call, "parent": u}),
    )
    .await;
    let r = put_row(
        &kernel,
        &parent,
        json!({"role": "user", "content": "[reply]", "parent": a}),
    )
    .await;
    let done = put_row(
        &kernel,
        &parent,
        json!({"role": "assistant", "content": "fine", "parent": r}),
    )
    .await;
    // between the call and its reply: a row delivered to the agent (`u`, `r`) is a point
    // even so (`a_fork_may_start_at_a_delivered_reply_row_mid_pass`), the assistant's own is not
    for at in [a] {
        let out = verb(
            &kernel,
            &parent,
            json!({"type": "subagent", "fork": true, "at": at, "id": "fk_cutturn_new"}),
        )
        .await;
        assert_eq!(out["reason"], "bad_arg", "at {at}: {out}");
        assert!(!kernel.exists("fk_cutturn_new"));
    }
    // the end of the finished exchange is a boundary
    let out = verb(
        &kernel,
        &parent,
        json!({"type": "subagent", "fork": true, "at": done}),
    )
    .await;
    assert_eq!(out["copied"], 4, "{out}");
}

#[tokio::test]
async fn fork_refuses_an_open_chain() {
    // a call whose reply is still owed: the exchange is not finished, wherever `at` is
    let tmp = TempDir::new().unwrap();
    let (kernel, parent) = mk_kernel(&tmp, "fk_open").await;
    let u = put_row(&kernel, &parent, json!({"role": "user", "content": "go"})).await;
    let call = call_envelope("kernel", json!({"type": "reflect"}), Some("self"));
    let a = put_row(
        &kernel,
        &parent,
        json!({"role": "assistant", "content": call, "parent": u}),
    )
    .await;
    let out = verb(
        &kernel,
        &parent,
        json!({"type": "subagent", "fork": true, "at": a}),
    )
    .await;
    assert_eq!(out["reason"], "bad_arg", "{out}");
}

/// A row delivered to the agent (a reply, a message) is a fork point even while the pass
/// it belongs to goes on: the copy ends with it, the rows after it stay behind.
#[tokio::test]
async fn a_fork_may_start_at_a_delivered_reply_row_mid_pass() {
    let tmp = TempDir::new().unwrap();
    let (kernel, parent) = mk_kernel(&tmp, "fk_reply").await;
    let u = put_row(&kernel, &parent, json!({"role": "user", "content": "go"})).await;
    let call = call_envelope("kernel", json!({"type": "reflect"}), Some("self"));
    let a = put_row(
        &kernel,
        &parent,
        json!({"role": "assistant", "content": call.clone(), "parent": u}),
    )
    .await;
    let reply = put_row(
        &kernel,
        &parent,
        json!({"role": "user", "content": "the reply", "parent": a}),
    )
    .await;
    let a2 = put_row(
        &kernel,
        &parent,
        json!({"role": "assistant", "content": call, "parent": reply}),
    )
    .await;
    let before = store(&kernel, &parent).await.len();
    let out = verb(
        &kernel,
        &parent,
        json!({"type": "subagent", "fork": true, "at": reply, "id": "fk_reply_new"}),
    )
    .await;
    assert_eq!(out["at"], json!(reply), "{out}");
    assert_eq!(out["copied"], 3, "{out}");
    // the parent is untouched
    assert_eq!(store(&kernel, &parent).await.len(), before);
    // the assistant row itself is still no point: its call has no reply in the copy
    let out = verb(
        &kernel,
        &parent,
        json!({"type": "subagent", "fork": true, "at": a2}),
    )
    .await;
    assert_eq!(out["reason"], "bad_arg", "{out}");
}

/// Any delivered row is a point: the first of two replies of one batch, and a person's
/// message that arrives while the pass's own call still waits for its reply.
#[tokio::test]
async fn a_fork_may_start_at_any_delivered_row_even_with_a_call_unanswered() {
    let tmp = TempDir::new().unwrap();
    let (kernel, parent) = mk_kernel(&tmp, "fk_two").await;
    let u = put_row(&kernel, &parent, json!({"role": "user", "content": "go"})).await;
    let call = call_envelope("kernel", json!({"type": "reflect"}), Some("self"));
    let a = put_row(
        &kernel,
        &parent,
        json!({"role": "assistant", "content": format!("{call}\n{call}"), "parent": u}),
    )
    .await;
    let r1 = put_row(
        &kernel,
        &parent,
        json!({"role": "user", "content": "first", "parent": a}),
    )
    .await;
    let out = verb(
        &kernel,
        &parent,
        json!({"type": "subagent", "fork": true, "at": r1, "id": "fk_two_r1"}),
    )
    .await;
    assert_eq!(out["at"], json!(r1), "{out}");
    assert_eq!(out["copied"], 3, "{out}");
    // a person's message, its own root, while the second call is still owed
    let m = put_row(
        &kernel,
        &parent,
        json!({"role": "user", "content": "a person types"}),
    )
    .await;
    let out = verb(
        &kernel,
        &parent,
        json!({"type": "subagent", "fork": true, "at": m, "id": "fk_two_m"}),
    )
    .await;
    assert_eq!(out["at"], json!(m), "{out}");
    assert_eq!(out["copied"], 4, "{out}");
    // the assistant's own row with a call owed is still no point
    let out = verb(
        &kernel,
        &parent,
        json!({"type": "subagent", "fork": true, "at": a}),
    )
    .await;
    assert_eq!(out["reason"], "bad_arg", "{out}");
}

#[tokio::test]
async fn fork_refuses_an_at_that_names_no_row() {
    let tmp = TempDir::new().unwrap();
    let (kernel, parent) = mk_kernel(&tmp, "fk_norow").await;
    three_exchanges(&kernel, &parent).await;
    let out = verb(
        &kernel,
        &parent,
        json!({"type": "subagent", "fork": true, "at": 999_999}),
    )
    .await;
    assert_eq!(out["reason"], "not_found", "{out}");
    assert_eq!(out["at"], 999_999, "{out}");
    // a view row is no conversation row either
    let view = put_row(&kernel, &parent, json!({"kind": "view", "ids": []})).await;
    let out = verb(
        &kernel,
        &parent,
        json!({"type": "subagent", "fork": true, "at": view}),
    )
    .await;
    assert_eq!(out["reason"], "not_found", "{out}");
    // an `at` that is not a row id (an integer) is refused by name; one without `fork` too
    for bad in [json!("x"), json!(1.5)] {
        let out = verb(
            &kernel,
            &parent,
            json!({"type": "subagent", "fork": true, "at": bad}),
        )
        .await;
        assert_eq!(out["reason"], "bad_arg", "{out}");
        assert_eq!(out["arg"], "at", "{out}");
    }
    let out = verb(&kernel, &parent, json!({"type": "subagent", "at": 1})).await;
    assert_eq!(out["reason"], "bad_arg", "{out}");
    assert_eq!(out["arg"], "at", "{out}");
    let out = verb(
        &kernel,
        &parent,
        json!({"type": "subagent", "fork": true, "at": -1}),
    )
    .await;
    assert_eq!(out["reason"], "not_found", "{out}");
}

/// A chat forks itself from inside its own pass: no `at` copies up to its newest row that
/// ends no open chain, the message that started the pass included.
#[tokio::test]
async fn a_fork_mid_pass_copies_up_to_the_last_finished_pass() {
    let tmp = TempDir::new().unwrap();
    let (kernel, parent) = mk_kernel(&tmp, "fk_busy").await;
    let all = three_exchanges(&kernel, &parent).await;
    let open = put_row(
        &kernel,
        &parent,
        json!({"role": "user", "content": "one more"}),
    )
    .await;
    let _mid = crate::tests::MidPass::new(&kernel, &parent);
    let out = verb_mid_pass(
        &kernel,
        &parent,
        json!({"type": "subagent", "fork": true, "id": "fk_busy_new"}),
    )
    .await;
    assert_eq!(out["at"], json!(open), "{out}");
    // the copied prefix; rows the child writes itself come after
    let copied: Vec<i64> = ids(&store(&kernel, &AgentId::from("fk_busy_new")).await)
        .into_iter()
        .filter(|&i| i <= open)
        .collect();
    let want: Vec<i64> = all.iter().copied().chain([open]).collect();
    assert_eq!(copied, want);
}

#[tokio::test]
async fn the_parents_later_rows_folds_and_forgets_do_not_reach_the_fork() {
    let tmp = TempDir::new().unwrap();
    let (kernel, parent) = mk_kernel(&tmp, "fk_later").await;
    let all = three_exchanges(&kernel, &parent).await;
    let out = verb(
        &kernel,
        &parent,
        json!({"type": "subagent", "fork": true, "at": all[3]}),
    )
    .await;
    let fork = AgentId::from(out["id"].as_str().unwrap());
    let before = store(&kernel, &fork).await;
    // the parent goes on: a new exchange, a fold of the whole history, a forget
    exchange(&kernel, &parent, "question four", "answer four").await;
    let folded = verb(
        &kernel,
        &parent,
        json!({"type": "context_fold", "summary": "everything so far"}),
    )
    .await;
    assert!(folded["folded"].is_i64(), "{folded}");
    let forgot = verb(&kernel, &parent, json!({"type": "context_forget"})).await;
    assert!(forgot["pruned"].as_i64().unwrap() > 0, "{forgot}");
    assert_eq!(store(&kernel, &fork).await, before, "the fork is as it was");
}

#[tokio::test]
async fn the_forks_rows_do_not_reach_the_parent() {
    let tmp = TempDir::new().unwrap();
    let (kernel, parent) = mk_kernel(&tmp, "fk_back").await;
    let all = three_exchanges(&kernel, &parent).await;
    let out = verb(
        &kernel,
        &parent,
        json!({"type": "subagent", "fork": true, "at": all[3]}),
    )
    .await;
    let fork = AgentId::from(out["id"].as_str().unwrap());
    let before = store(&kernel, &parent).await;
    exchange(
        &kernel,
        &fork,
        "only the fork asks",
        "only the fork answers",
    )
    .await;
    assert_eq!(
        store(&kernel, &parent).await,
        before,
        "the parent is as it was"
    );
    assert_eq!(store(&kernel, &fork).await.len(), 6);
}

#[tokio::test]
async fn the_fork_has_the_parents_card_and_grants() {
    let tmp = TempDir::new().unwrap();
    let (kernel, parent) = mk_kernel(&tmp, "fk_card").await;
    let mut patch = Map::new();
    patch.insert("system_prompt".into(), json!("you are the parser agent"));
    patch.insert("endpoint".into(), json!("http://127.0.0.1:1"));
    patch.insert("output_reserve".into(), json!(512));
    fantastic_kernel::test_support::update(&kernel, &parent, patch);
    let all = three_exchanges(&kernel, &parent).await;
    let out = verb(
        &kernel,
        &parent,
        json!({"type": "subagent", "fork": true, "at": all[1]}),
    )
    .await;
    let fork = AgentId::from(out["id"].as_str().unwrap());
    assert_ne!(fork, parent);
    let (p, f) = (agent_meta(&parent, &kernel), agent_meta(&fork, &kernel));
    for key in [
        "model",
        "endpoint",
        "system_prompt",
        "memory_store_id",
        "context_window",
        "output_reserve",
    ] {
        assert_eq!(f.get(key), p.get(key), "{key}");
        assert!(f.get(key).is_some(), "{key} is on the card");
    }
    let mut want = p["can"].as_object().cloned().unwrap_or_default();
    want.insert("$parent".into(), json!({"call": ["send"]}));
    assert_eq!(
        f["can"],
        Value::Object(want),
        "the parent's lines, and `send` on it"
    );
    let (pa, fa) = (
        kernel
            .resolve_target(parent.as_str())
            .unwrap()
            .handler_module
            .clone(),
        kernel
            .resolve_target(fork.as_str())
            .unwrap()
            .handler_module
            .clone(),
    );
    assert_eq!(pa, fa, "the same handler");
    // a name and an id are taken as given
    let named = verb(
        &kernel,
        &parent,
        json!({"type": "subagent", "fork": true, "at": all[1], "name": "the twin", "id": "fk_card_twin"}),
    )
    .await;
    assert_eq!(named["id"], "fk_card_twin", "{named}");
    assert_eq!(
        agent_meta(&AgentId::from("fk_card_twin"), &kernel)["display_name"],
        "the twin"
    );
}

/// The parent's `cache_primer_until` names a row of its conversation: a fork keeps it
/// when the copy holds that row (ids are kept), and drops it when the row is past `at`.
#[tokio::test]
async fn a_fork_keeps_the_cache_primer_only_up_to_its_fork_point() {
    let tmp = TempDir::new().unwrap();
    let (kernel, parent) = mk_kernel(&tmp, "fk_primer").await;
    let all = three_exchanges(&kernel, &parent).await;
    let mut patch = Map::new();
    patch.insert("cache_primer_until".into(), json!(all[1]));
    fantastic_kernel::test_support::update(&kernel, &parent, patch);
    let held = verb(
        &kernel,
        &parent,
        json!({"type": "subagent", "fork": true, "at": all[3], "id": "fk_primer_held"}),
    )
    .await;
    assert_eq!(held["at"], json!(all[3]), "{held}");
    assert_eq!(
        agent_meta(&AgentId::from("fk_primer_held"), &kernel)["cache_primer_until"],
        json!(all[1])
    );
    let mut patch = Map::new();
    patch.insert("cache_primer_until".into(), json!(all[3]));
    fantastic_kernel::test_support::update(&kernel, &parent, patch);
    let past = verb(
        &kernel,
        &parent,
        json!({"type": "subagent", "fork": true, "at": all[1], "id": "fk_primer_past"}),
    )
    .await;
    assert_eq!(past["at"], json!(all[1]), "{past}");
    let f = agent_meta(&AgentId::from("fk_primer_past"), &kernel);
    assert!(
        f.get("cache_primer_until").is_none(),
        "a row past the fork point: {f:?}"
    );
    assert_eq!(
        agent_meta(&parent, &kernel)["cache_primer_until"],
        json!(all[3])
    );
}

#[tokio::test]
async fn fork_is_all_or_nothing_on_a_store_refusal() {
    let tmp = TempDir::new().unwrap();
    let (kernel, parent) = mk_kernel(&tmp, "fk_refused").await;
    let all = three_exchanges(&kernel, &parent).await;
    // the store lets the parent read and prune, not append: the fork inherits that
    fantastic_kernel::test_support::grant(
        &kernel,
        parent.as_str(),
        MEMORY,
        json!({"call": ["read", "prune"]}),
    );
    let out = verb(
        &kernel,
        &parent,
        json!({"type": "subagent", "fork": true, "at": all[3], "id": "fk_refused_new"}),
    )
    .await;
    assert_eq!(out["reason"], "store_refused", "{out}");
    assert!(!kernel.exists("fk_refused_new"), "the agent is deleted");
    let dump = verb(&kernel, &AgentId::from(MEMORY), json!({"type": "dump"})).await;
    let rows = dump["tables"]["rows"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        rows.iter().all(|r| !r["owner"]
            .as_str()
            .unwrap_or("")
            .ends_with("fk_refused_new")),
        "the store holds none of its rows"
    );
}

#[tokio::test]
async fn the_forks_prompt_equals_the_parents_for_the_same_prefix() {
    let tmp = TempDir::new().unwrap();
    let (kernel, parent) = mk_kernel(&tmp, "fk_prompt").await;
    // the reference: the same record, only the rows up to `at` — the prompt the
    // parent sent for that prefix
    let file = format!("ff_{}", id_for(&tmp, "fk_prompt_ref"));
    add_file_bridge(&kernel, &file, &tmp.path().join(".fantastic").join("ref")).await;
    let reference = add_backend(&kernel, &id_for(&tmp, "fk_prompt_ref"), &file).await;

    // exchange one, a fold of it, exchange two with the view row written before its answer
    // (the fold and the view are both at or before `at`), then a third exchange
    let (u1, a1) = exchange(
        &kernel,
        &parent,
        "question one about the parser",
        "answer one",
    )
    .await;
    let fid = fold_over(&kernel, &parent, &[u1, a1]).await;
    let u2 = put_row(
        &kernel,
        &parent,
        json!({"role": "user", "content": "question two"}),
    )
    .await;
    let view = json!({"kind": "view", "budget": 1000, "why": "t",
        "ids": [{"id": fid, "res": "fold"}, {"id": u2, "res": "full"}]});
    let view_id = put_row(&kernel, &parent, view).await;
    let at = put_row(
        &kernel,
        &parent,
        json!({"role": "assistant", "content": "answer two", "parent": u2}),
    )
    .await;
    exchange(&kernel, &parent, "question three", "answer three").await;

    let out = verb(
        &kernel,
        &parent,
        json!({"type": "subagent", "fork": true, "at": at}),
    )
    .await;
    let fork = AgentId::from(out["id"].as_str().unwrap_or_else(|| panic!("{out}")));
    let copied = store(&kernel, &fork).await;
    assert_eq!(ids(&copied), vec![u1, a1, fid, u2, view_id, at]);
    // plant the reference with exactly the parent's rows up to `at` (same ids), by hand
    let mine: Vec<Value> = store(&kernel, &parent)
        .await
        .into_iter()
        .filter(|r| r["id"].as_i64().unwrap() <= at)
        .collect();
    as_agent(
        reference.clone(),
        crate::memory::save_history(&reference, &kernel, &mine),
    )
    .await
    .expect("plant the reference");
    // what a provider receives: the rows without the store's `agent` stamp
    let plain = |mut m: Vec<Value>| {
        m.iter_mut().for_each(|x| {
            x.as_object_mut().map(|o| o.remove("agent"));
        });
        m
    };
    // one short record prompt for both: the default block names each agent's own id
    for a in [&fork, &reference] {
        let _ = fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(
                AgentId::from("kernel_state"),
                json!({"type": "update_agent", "id": a.as_str(), "system_prompt": "sys"}),
            )],
        )
        .await;
    }
    let theirs = plain(messages(&kernel, &fork).await);
    let wanted = plain(messages(&kernel, &reference).await);
    assert!(theirs.len() > 3, "a real prompt: {theirs:?}");
    assert_eq!(
        serde_json::to_string(&theirs).unwrap(),
        serde_json::to_string(&wanted).unwrap(),
        "byte for byte"
    );
    assert!(
        serde_json::to_string(&theirs).unwrap().contains("[fold "),
        "the fold is in the prompt"
    );
}

#[tokio::test]
async fn mark_lands_on_an_exchange_boundary_outside_a_fold() {
    let tmp = TempDir::new().unwrap();
    let (kernel, parent) = mk_kernel(&tmp, "mk_edge").await;
    let all = three_exchanges(&kernel, &parent).await;
    // mid-pass: refused
    {
        let _mid = crate::tests::MidPass::new(&kernel, &parent);
        let out = verb_mid_pass(&kernel, &parent, json!({"type": "mark", "label": "busy"})).await;
        assert_eq!(out["reason"], "locked", "{out}");
    }
    // a label is required
    for (bad, reason) in [
        (json!(null), "bad_arg"),
        (json!(""), "bad_arg"),
        (json!("  "), "bad_arg"),
        (json!(3), "bad_arg"),
    ] {
        let out = verb(&kernel, &parent, json!({"type": "mark", "label": bad})).await;
        assert_eq!(out["reason"], reason, "{out}");
        assert_eq!(out["arg"], "label", "{out}");
    }
    // inside an open chain: refused
    let u = put_row(&kernel, &parent, json!({"role": "user", "content": "go"})).await;
    let call = call_envelope("kernel", json!({"type": "reflect"}), Some("self"));
    put_row(
        &kernel,
        &parent,
        json!({"role": "assistant", "content": call, "parent": u}),
    )
    .await;
    let out = verb(&kernel, &parent, json!({"type": "mark", "label": "open"})).await;
    assert_eq!(out["reason"], "bad_arg", "{out}");

    // a head that ends in a fold is a valid place, and `fork` accepts its `at`
    let (kernel, parent) = mk_kernel(&tmp, "mk_edge_fold").await;
    let all2 = three_exchanges(&kernel, &parent).await;
    let fid = fold_over(&kernel, &parent, &all2).await;
    let out = verb(
        &kernel,
        &parent,
        json!({"type": "mark", "label": "after the fold", "note": "n", "version": "abc123"}),
    )
    .await;
    assert_eq!(out["at"], fid, "{out}");
    assert_eq!(out["label"], "after the fold", "{out}");
    assert!(out["marked"].as_i64().unwrap() > fid, "{out}");
    let forked = verb(
        &kernel,
        &parent,
        json!({"type": "subagent", "fork": true, "at": out["at"]}),
    )
    .await;
    assert_eq!(forked["copied"], 7, "{forked}");
    let _ = all;
}

#[tokio::test]
async fn mark_keeps_only_the_last_n_marks() {
    let tmp = TempDir::new().unwrap();
    let (kernel, parent) = mk_kernel(&tmp, "mk_last").await;
    three_exchanges(&kernel, &parent).await;
    let n = crate::constants::MAX_MARKS;
    for i in 0..n + 2 {
        let out = verb(
            &kernel,
            &parent,
            json!({"type": "mark", "label": format!("m{i}")}),
        )
        .await;
        assert!(out["marked"].is_i64(), "{out}");
    }
    let marks: Vec<Value> = store(&kernel, &parent)
        .await
        .into_iter()
        .filter(|r| r["kind"] == "mark")
        .collect();
    assert_eq!(marks.len(), n);
    assert_eq!(marks[0]["label"], "m2", "the two oldest are gone");
    assert_eq!(marks[n - 1]["label"], format!("m{}", n + 1));
}

#[tokio::test]
async fn mark_rows_never_reach_the_prompt() {
    let tmp = TempDir::new().unwrap();
    let (kernel, parent) = mk_kernel(&tmp, "mk_hidden").await;
    three_exchanges(&kernel, &parent).await;
    let before = serde_json::to_string(&messages(&kernel, &parent).await).unwrap();
    let out = verb(
        &kernel,
        &parent,
        json!({"type": "mark", "label": "SECRETLABEL", "note": "SECRETNOTE"}),
    )
    .await;
    assert!(out["marked"].is_i64(), "{out}");
    let after = serde_json::to_string(&messages(&kernel, &parent).await).unwrap();
    assert!(!after.contains("SECRETLABEL") && !after.contains("SECRETNOTE"));
    assert_eq!(before, after, "the prompt is the same with the mark");
}

#[tokio::test]
async fn fork_points_lists_this_agents_marks_with_rows_after_model_and_warm() {
    let tmp = TempDir::new().unwrap();
    let (kernel, parent) = mk_kernel(&tmp, "fp_list").await;
    let (_, a1) = exchange(&kernel, &parent, "one", "ok one").await;
    let first = verb(
        &kernel,
        &parent,
        json!({"type": "mark", "label": "context read", "note": "before edits", "version": "c0ffee"}),
    )
    .await;
    assert_eq!(first["at"], a1, "{first}");
    exchange(&kernel, &parent, "two", "ok two").await;
    let (_, a3) = exchange(&kernel, &parent, "three", "ok three").await;
    verb(
        &kernel,
        &parent,
        json!({"type": "mark", "label": "issue 7 merged", "version": "deadbe"}),
    )
    .await;

    let out = verb(&kernel, &parent, json!({"type": "fork_points"})).await;
    let points = out["points"].as_array().expect("points");
    assert_eq!(points.len(), 2, "{out}");
    assert_eq!(
        points[0],
        json!({"agent": parent.as_str(), "at": a1, "label": "context read",
            "note": "before edits", "version": "c0ffee", "rows_after": 4,
            "model": "test-model", "warm": false}),
    );
    assert_eq!(points[1]["at"], a3);
    assert_eq!(points[1]["rows_after"], 0);
    assert_eq!(points[1]["note"], Value::Null);

    // WARM while the last send ended inside the cache lifetime, cold after
    let state = crate::state::state_for(&kernel, &parent);
    let now = crate::helpers::now_secs();
    *state.last_send_secs.lock().unwrap() = Some(now - 10.0);
    let out = verb(&kernel, &parent, json!({"type": "fork_points"})).await;
    assert_eq!(out["points"][0]["warm"], true, "{out}");
    *state.last_send_secs.lock().unwrap() = Some(now - crate::constants::CACHE_LIFETIME_SECS - 1.0);
    let out = verb(&kernel, &parent, json!({"type": "fork_points"})).await;
    assert_eq!(out["points"][0]["warm"], false, "{out}");

    // the filter: a substring of the label, the exact version
    let by_label = verb(
        &kernel,
        &parent,
        json!({"type": "fork_points", "filter": {"label": "merged"}}),
    )
    .await;
    assert_eq!(by_label["points"].as_array().unwrap().len(), 1);
    assert_eq!(by_label["points"][0]["label"], "issue 7 merged");
    let by_version = verb(
        &kernel,
        &parent,
        json!({"type": "fork_points", "filter": {"version": "c0ffee"}}),
    )
    .await;
    assert_eq!(by_version["points"][0]["label"], "context read");
    let none = verb(
        &kernel,
        &parent,
        json!({"type": "fork_points", "filter": {"version": "c0ff"}}),
    )
    .await;
    assert_eq!(none["points"], json!([]), "a version is matched whole");
}

#[tokio::test]
async fn a_finished_send_makes_the_agent_warm() {
    let tmp = TempDir::new().unwrap();
    let (kernel, parent) = mk_kernel(&tmp, "fp_warm").await;
    exchange(&kernel, &parent, "one", "ok one").await;
    verb(&kernel, &parent, json!({"type": "mark", "label": "m"})).await;
    let cold = verb(&kernel, &parent, json!({"type": "fork_points"})).await;
    assert_eq!(cold["points"][0]["warm"], false, "{cold}");
    // two requests: the rows put in by hand have no view yet, so the chat first asks which
    // of them it wants, then answers the message
    let s = script(&parent, vec![pass(DONE), pass(DONE)], Duration::ZERO);
    verb(
        &kernel,
        &parent,
        json!({"type": "send", "client_id": "cli", "text": "go"}),
    )
    .await;
    assert!(until_passes(&s, 2).await);
    assert!(
        crate::tests::settle(&kernel).await,
        "the agent never went quiet"
    );
    let warm = verb(&kernel, &parent, json!({"type": "fork_points"})).await;
    assert_eq!(warm["points"][0]["warm"], true, "{warm}");
}

#[tokio::test]
async fn two_forks_of_one_mark_start_from_the_same_rows() {
    let tmp = TempDir::new().unwrap();
    let (kernel, parent) = mk_kernel(&tmp, "fp_twins").await;
    three_exchanges(&kernel, &parent).await;
    let mark = verb(&kernel, &parent, json!({"type": "mark", "label": "base"})).await;
    exchange(&kernel, &parent, "later", "ok later").await;
    let point = verb(&kernel, &parent, json!({"type": "fork_points"})).await["points"][0].clone();
    assert_eq!(point["at"], mark["at"]);
    let a = verb(
        &kernel,
        &parent,
        json!({"type": "subagent", "fork": true, "at": point["at"]}),
    )
    .await;
    let b = verb(
        &kernel,
        &parent,
        json!({"type": "subagent", "fork": true, "at": point["at"]}),
    )
    .await;
    let (a, b) = (
        AgentId::from(a["id"].as_str().unwrap()),
        AgentId::from(b["id"].as_str().unwrap()),
    );
    assert_ne!(a, b);
    let rows = store(&kernel, &a).await;
    assert_eq!(rows.len(), 6);
    assert_eq!(rows, store(&kernel, &b).await, "ids and content alike");
}

/// Another agent asks a chat for a subagent: the child is made under THAT chat, checked
/// as the asker, with that chat's rows.
#[tokio::test]
async fn a_peer_asks_another_chat_for_a_subagent() {
    let tmp = TempDir::new().unwrap();
    let (kernel, parent) = mk_kernel(&tmp, "fk_from").await;
    let peer = add_peer(&kernel, &tmp, &parent).await;
    // THE ASKER'S LINES: the child goes under `parent` and is made as the peer, so the
    // peer holds a create line whose tree holds `parent`, and the card's lines are ones
    // it holds itself.
    let (ff_parent, ff_peer) = (format!("ff_{parent}"), format!("ff_{peer}"));
    for (who, can) in [
        (
            parent.as_str(),
            json!({ff_parent.as_str(): {"call": ["*"]}, MEMORY: {"call": ["*"]}}),
        ),
        (
            peer.as_str(),
            json!({ff_peer: {"call": ["*"]}, MEMORY: {"call": ["*"]}, ff_parent.as_str(): {"call": ["*"]},
                parent.as_str(): {"call": ["*"]},
                "kernel_state": {"create": {"who": ["*"], "what": "*"}}}),
        ),
    ] {
        let r = verb(
            &kernel,
            &AgentId::from("kernel_state"),
            json!({"type": "update_agent", "id": who, "can": can}),
        )
        .await;
        assert_eq!(r["updated"], true, "{r}");
    }
    let all = three_exchanges(&kernel, &parent).await;
    let out = as_agent(
        peer.clone(),
        verb(
            &kernel,
            &parent,
            json!({"type": "subagent", "fork": true, "at": all[1]}),
        ),
    )
    .await;
    assert_eq!(out["copied"], 2, "{out}");
    let child = AgentId::from(out["id"].as_str().unwrap());
    assert_eq!(ids(&store(&kernel, &child).await), all[..2].to_vec());
    let under = kernel
        .resolve_target(child.as_str())
        .and_then(|r| r.parent_id.clone());
    assert_eq!(under.map(|p| p.to_string()), Some(parent.to_string()));
}

/// `parent_id` set to the source's own parent: the copy is made BESIDE it, with its rows
/// up to `at`. Asked by the operator, and by the source itself holding a create line over
/// its parent (the copy then goes for the asker, whose line covers the new sibling).
#[tokio::test]
async fn parent_id_places_the_copy_beside_its_source() {
    let tmp = TempDir::new().unwrap();
    let (kernel, src) = mk_kernel(&tmp, "fk_beside").await;
    let all = three_exchanges(&kernel, &src).await;
    let up = kernel
        .resolve_target(src.as_str())
        .and_then(|r| r.parent_id.clone())
        .expect("the source's parent");
    let under = |id: &str| kernel.resolve_target(id).and_then(|r| r.parent_id.clone());
    let out = verb(
        &kernel,
        &src,
        json!({"type": "subagent", "fork": true, "at": all[3], "id": "fk_beside_op", "parent_id": up.as_str()}),
    )
    .await;
    assert_eq!(out["copied"], 4, "{out}");
    assert_eq!(under("fk_beside_op"), Some(up.clone()), "beside the source");
    let twin = AgentId::from("fk_beside_op");
    assert_eq!(
        ids(&store(&kernel, &twin).await),
        all[..4].to_vec(),
        "ids kept, none above"
    );
    assert_eq!(
        agent_meta(&twin, &kernel)["can"]["$parent"],
        json!({"call": ["send"]})
    );
    // the source asks for itself: a create line and `send` over its parent
    let ff = format!("ff_{src}");
    let can = json!({ff: {"call": ["*"]}, MEMORY: {"call": ["*"]},
        up.as_str(): {"call": ["send"], "create": {"who": ["*"], "what": "*"}}});
    let r = verb(
        &kernel,
        &AgentId::from("kernel_state"),
        json!({"type": "update_agent", "id": src.as_str(), "can": can}),
    )
    .await;
    assert_eq!(r["updated"], true, "{r}");
    let asked = as_agent(
        src.clone(),
        verb(&kernel, &src, json!({"type": "subagent", "fork": true, "at": all[1], "id": "fk_beside_self", "parent_id": up.as_str()})),
    )
    .await;
    assert_eq!(asked["copied"], 2, "{asked}");
    assert_eq!(under("fk_beside_self"), Some(up), "beside the source");
    assert_eq!(
        ids(&store(&kernel, &AgentId::from("fk_beside_self")).await),
        all[..2].to_vec()
    );
}

/// `subagent` and `mark` already answer in the kernel's shape: the sentence in
/// `error`, the code in `reason`. Pinned so they stay that way (#451).
#[tokio::test]
async fn fork_and_mark_refusals_put_sentence_in_error_code_in_reason() {
    let tmp = TempDir::new().unwrap();
    let (kernel, parent) = mk_kernel(&tmp, "fk_shape").await;
    let u = put_row(&kernel, &parent, json!({"role": "user", "content": "go"})).await;
    let call = call_envelope("kernel", json!({"type": "reflect"}), Some("self"));
    let a = put_row(
        &kernel,
        &parent,
        json!({"role": "assistant", "content": call, "parent": u}),
    )
    .await;
    let r = put_row(
        &kernel,
        &parent,
        json!({"role": "user", "content": "[reply]", "parent": a}),
    )
    .await;
    put_row(
        &kernel,
        &parent,
        json!({"role": "assistant", "content": "fine", "parent": r}),
    )
    .await;
    let out = verb(
        &kernel,
        &parent,
        json!({"type": "subagent", "fork": true, "at": a}),
    )
    .await;
    assert_eq!(out["reason"], "bad_arg", "{out}");
    assert_ne!(out["error"], out["reason"], "{out}");
    assert!(out["error"].as_str().unwrap().contains(' '), "{out}");
    assert!(out["hint"].is_string(), "{out}");
    assert!(out.get("at").is_some(), "{out}");
    let _mid = crate::tests::MidPass::new(&kernel, &parent);
    let out = verb_mid_pass(&kernel, &parent, json!({"type": "mark", "label": "busy"})).await;
    assert_eq!(out["reason"], "locked", "{out}");
    assert_ne!(out["error"], out["reason"], "{out}");
}

/// #1325: the fork gets the bytes of the images its copied rows name, under its own key.
#[tokio::test]
async fn a_fork_holds_the_images_of_the_rows_it_copied() {
    let tmp = TempDir::new().unwrap();
    let (kernel, parent) = mk_kernel(&tmp, "fk_image").await;
    as_agent(
        parent.clone(),
        crate::memory::put_bytes(&parent, &kernel, "img-7", "image/png", vec![1, 0, 2]),
    )
    .await
    .expect("the image is kept");
    let user = put_row(
        &kernel,
        &parent,
        json!({"role": "user", "content": "look", "images": [{"type": "image", "ref": "img-7", "media_type": "image/png"}]}),
    )
    .await;
    put_row(
        &kernel,
        &parent,
        json!({"role": "assistant", "content": "a picture", "parent": user}),
    )
    .await;
    let out = verb(&kernel, &parent, json!({"type": "subagent", "fork": true})).await;
    assert_eq!(out["copied"], 2, "{out}");
    let fork = AgentId::from(out["id"].as_str().expect("the fork's id"));
    let (media, bytes) = as_agent(
        fork.clone(),
        crate::memory::get_bytes(&fork, &kernel, "img-7"),
    )
    .await
    .expect("the fork's own copy of the image");
    assert_eq!((media.as_str(), bytes), ("image/png", vec![1, 0, 2]));
}
