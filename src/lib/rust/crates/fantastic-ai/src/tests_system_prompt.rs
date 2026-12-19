//! THE RECORD'S `system_prompt`: set on an ai_core
//! agent's record it REPLACES the default system block on EVERY pass — a main
//! pass, a self-delivery, a pass woken by a reply. Precedence: the per-call
//! argument (that delivery) > the record field > the default block; the record
//! is read when the chat starts, and the block is fixed for the run (#868): an
//! `update_agent` lands at the next restart (`drop_state` here).

use super::*;

/// The system block handed to pass `n`.
fn system_of(s: &Arc<MockScript>, n: usize) -> String {
    let msgs = s.request_messages(n);
    assert_eq!(msgs[0]["role"], "system", "{msgs:?}");
    msgs[0]["content"].as_str().unwrap_or_default().to_string()
}

async fn set_record_prompt(kernel: &Arc<Kernel>, backend: &AgentId, v: Value) -> Value {
    fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "update_agent", "id": backend.as_str(), "system_prompt": v}),
        )],
    )
    .await
    .remove(0)
    .result
}

async fn say(kernel: &Arc<Kernel>, backend: &AgentId, payload: Value) {
    let _ = crate::tests::settled(
        kernel,
        fantastic_kernel::test_support::send_settled(
            kernel,
            vec![Item::new(backend.clone(), payload)],
        ),
    )
    .await
    .remove(0)
    .result;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_record_prompt_is_the_system_block_of_a_main_and_a_reply_woken_pass() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "sp_rec").await;
    let r = set_record_prompt(&kernel, &backend, json!("You are the record's role.")).await;
    assert!(r.get("error").is_none(), "{r}");
    let s = script(
        &backend,
        vec![
            pass(call_envelope(
                "kernel_state",
                json!({"type": "list_agents"}),
                None,
            )),
            pass(r#"done {"name":"done","arguments":{}}"#),
        ],
        Duration::ZERO,
    );
    say(
        &kernel,
        &backend,
        json!({"type": "send", "client_id": "cli", "text": "go"}),
    )
    .await;
    assert!(until_passes(&s, 2).await, "the reply never woke a pass");
    assert_eq!(system_of(&s, 0), "You are the record's role.");
    // pass 2 is the one the list_agents reply woke
    assert!(s.request(1).contains("[reply to "), "{}", s.request(1));
    assert_eq!(system_of(&s, 1), "You are the record's role.");
}

/// A send carries no system prompt: the block is the record's, the same for every pass.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_send_takes_no_system_prompt() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "sp_call").await;
    let r = crate::tests::settled(&kernel, fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(
            backend.clone(),
            json!({"type": "send", "client_id": "cli", "text": "go", "system_prompt": "call role"}),
        )]))
        .await
        .remove(0)
        .result;
    assert_eq!(r["reason"], "bad_arg", "{r}");
    assert!(
        r.to_string().contains("system_prompt"),
        "the refusal names it: {r}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_update_agent_lands_on_the_next_restart_and_null_restores_the_default() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "sp_upd").await;
    let s = script(
        &backend,
        vec![
            pass(r#"one {"name":"done","arguments":{}}"#),
            pass(r#"two {"name":"done","arguments":{}}"#),
            pass(r#"three {"name":"done","arguments":{}}"#),
            pass(r#"four {"name":"done","arguments":{}}"#),
        ],
        Duration::ZERO,
    );
    // no record prompt: the default block (it names the agent)
    say(
        &kernel,
        &backend,
        json!({"type": "send", "client_id": "cli", "text": "a"}),
    )
    .await;
    assert!(until_passes(&s, 1).await);
    let default = system_of(&s, 0);
    assert!(
        default.contains(&format!("You are `{}`.", backend.as_str())),
        "{default}"
    );
    set_record_prompt(&kernel, &backend, json!("first role")).await;
    crate::state::drop_state(&kernel, &backend);
    say(
        &kernel,
        &backend,
        json!({"type": "send", "client_id": "cli", "text": "b"}),
    )
    .await;
    assert!(until_passes(&s, 2).await);
    assert_eq!(system_of(&s, 1), "first role");
    set_record_prompt(&kernel, &backend, json!("second role")).await;
    crate::state::drop_state(&kernel, &backend);
    say(
        &kernel,
        &backend,
        json!({"type": "send", "client_id": "cli", "text": "c"}),
    )
    .await;
    assert!(until_passes(&s, 3).await);
    assert_eq!(system_of(&s, 2), "second role");
    // null clears it: the default block again
    let r = set_record_prompt(&kernel, &backend, Value::Null).await;
    assert!(r.get("error").is_none(), "{r}");
    crate::state::drop_state(&kernel, &backend);
    say(
        &kernel,
        &backend,
        json!({"type": "send", "client_id": "cli", "text": "d"}),
    )
    .await;
    assert!(until_passes(&s, 4).await);
    assert!(
        system_of(&s, 3).contains(&format!("You are `{}`.", backend.as_str())),
        "{}",
        system_of(&s, 3)
    );
}

/// `context_recall` budgets the body against the block the pass will actually
/// carry — a short record prompt leaves more room than the default block
/// (`recall_sizes_the_block_the_turn_uses`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recall_sizes_the_block_the_pass_uses() {
    let tmp = TempDir::new().unwrap();
    let mut budgets = Vec::new();
    for (name, prompt) in [("rc_default", None), ("rc_short", Some("R"))] {
        let (kernel, backend) = mk_kernel(&tmp, name).await;
        if let Some(p) = prompt {
            set_record_prompt(&kernel, &backend, json!(p)).await;
        }
        put_row(
            &kernel,
            &backend,
            json!({"role": "user", "content": "THE GOAL"}),
        )
        .await;
        let r = fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(
                backend,
                json!({"type": "context_recall", "dry": true}),
            )],
        )
        .await
        .remove(0)
        .result;
        budgets.push(r["budget"].as_i64().unwrap_or_else(|| panic!("{r:#?}")));
    }
    assert!(budgets[1] > budgets[0], "{budgets:?}");
}

async fn update(kernel: &Arc<Kernel>, backend: &AgentId, fields: Value) -> Value {
    let mut p = json!({"type": "update_agent", "id": backend.as_str()});
    for (k, v) in fields.as_object().unwrap() {
        p[k] = v.clone();
    }
    fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(AgentId::from("kernel_state"), p)],
    )
    .await
    .remove(0)
    .result
}

/// `pre_system_prompt` / `post_system_prompt` WRAP the block in
/// force — the default, the record's, the per-call — verbatim, never replacing it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pre_and_post_wrap_whichever_block_is_in_force() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "sp_wrap").await;
    let r = update(
        &kernel,
        &backend,
        json!({"pre_system_prompt": "PRE {tree}", "post_system_prompt": "POST"}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
    let done = || pass(r#"ok {"name":"done","arguments":{}}"#);
    let s = script(&backend, vec![done(), done(), done()], Duration::ZERO);
    say(
        &kernel,
        &backend,
        json!({"type": "send", "client_id": "cli", "text": "go"}),
    )
    .await;
    assert!(until_passes(&s, 1).await);
    // the default block stays whole between them, verbatim pre (no fill)
    let first = system_of(&s, 0);
    assert!(first.starts_with("PRE {tree}\n\n"), "{first}");
    assert!(first.ends_with("\n\nPOST"), "{first}");
    assert!(first.contains("\n\nYou are `"), "{first}");
    update(&kernel, &backend, json!({"system_prompt": "ROLE"})).await;
    crate::state::drop_state(&kernel, &backend);
    say(
        &kernel,
        &backend,
        json!({"type": "send", "client_id": "cli", "text": "go"}),
    )
    .await;
    assert!(until_passes(&s, 2).await);
    assert_eq!(system_of(&s, 1), "PRE {tree}\n\nROLE\n\nPOST");
    update(
        &kernel,
        &backend,
        json!({"pre_system_prompt": null, "post_system_prompt": null}),
    )
    .await;
    crate::state::drop_state(&kernel, &backend);
    say(
        &kernel,
        &backend,
        json!({"type": "send", "client_id": "cli", "text": "go"}),
    )
    .await;
    assert!(until_passes(&s, 3).await);
    assert_eq!(system_of(&s, 2), "ROLE");
}

#[test]
fn an_unusable_wrap_value_is_refused_at_the_write() {
    for name in ["pre_system_prompt", "post_system_prompt"] {
        for bad in [json!(""), json!("   "), json!(42), json!(["x"])] {
            let mut meta = serde_json::Map::new();
            meta.insert(name.to_string(), bad.clone());
            let refused = crate::tests_decl::refused_at_the_write(&meta);
            assert!(refused.is_some_and(|e| e.contains(name)), "{name}={bad}");
        }
        for ok in [json!("FINE"), Value::Null] {
            let mut meta = serde_json::Map::new();
            meta.insert(name.to_string(), ok);
            assert_eq!(crate::tests_decl::refused_at_the_write(&meta), None);
        }
    }
}

/// The default block as the default type maps it.
async fn default_block(agent: &AgentId, kernel: &Arc<Kernel>) -> String {
    fantastic_kernel::test_support::as_agent(
        agent.clone(),
        assembly::default_system_content(
            agent,
            kernel,
            crate::model_format::of(crate::model_format::DEFAULT),
        ),
    )
    .await
    .expect("the block")
}

/// The default system block holds no tree: it is the same before and after an agent is
/// made; nor does it read the clock: its date is the thread's first row's, so the clock
/// passing midnight changes nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_default_block_does_not_change_when_the_tree_does() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "sp_notree").await;
    // the thread's first row, written long before today (2026-11-19 19:40 UTC)
    fantastic_kernel::test_support::as_agent(
        agent.clone(),
        crate::memory::save_history(
            &agent,
            &kernel,
            &[json!({"role": "user", "content": "hi",
                     "attributes": {"ts": 1_795_117_200, "utc_offset": 0}})],
        ),
    )
    .await
    .expect("saved");
    let before = default_block(&agent, &kernel).await;
    assert!(before.contains("2026-11-19 (UTC+00:00)"), "{before}");
    let _ = fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "create_agent", "handler_module": "file_bridge.tools", "parent_id": "kernel",
                   "id": "sp_new", "root": tmp.path().to_string_lossy(), "allow": ["."]}),
        )])
        .await;
    assert!(
        kernel.resolve_target("sp_new").is_some(),
        "the new agent is in the tree"
    );
    assert_eq!(default_block(&agent, &kernel).await, before);
}
