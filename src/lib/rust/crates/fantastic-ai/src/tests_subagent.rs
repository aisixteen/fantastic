//! `subagent` (#1196): a child made under a chat as a copy of its record, `can`
//! included, with the call's `fields` set instead; another bundle's record wins over the
//! copy; the child holds `send` on its parent; the create is checked as the asker.
//! `parent_id` makes it under another agent: the asker's create line over that one is
//! judged, and the child's lines are capped by it.

use super::*;
use crate::helpers::agent_meta;
use fantastic_kernel::test_support::as_agent;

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

async fn update(kernel: &Arc<Kernel>, fields: Value) {
    let r = verb(kernel, &AgentId::from("kernel_state"), fields).await;
    assert_eq!(r["updated"], true, "{r}");
}

fn parent_of(kernel: &Kernel, id: &str) -> Option<String> {
    kernel
        .resolve_target(id)
        .and_then(|r| r.parent_id.clone())
        .map(|p| p.to_string())
}

fn can_of(m: &Map<String, Value>) -> Map<String, Value> {
    m.get("can")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

/// The parent's record, as a child is made from it: its settings set apart.
async fn parent_with_settings(kernel: &Arc<Kernel>, a: &AgentId) -> Map<String, Value> {
    update(
        kernel,
        json!({"type": "update_agent", "id": a.as_str(), "call_form": "json", "context_titles": true,
            "line_summaries": true, "repeat_check": {"all_models": {"max_loops": 2}},
            "post_system_prompt": "the parent's directive", "cache_primer_until": 40}),
    )
    .await;
    agent_meta(a, kernel)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_subagent_is_a_copy_of_its_parent_and_holds_send_on_it() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_kernel(&tmp, "sa_copy").await;
    let pm = parent_with_settings(&kernel, &a).await;
    let out = verb(
        &kernel,
        &a,
        json!({"type": "subagent", "id": "sa_kid", "name": "kid"}),
    )
    .await;
    assert_eq!(out, json!({"id": "sa_kid"}));
    let km = agent_meta(&AgentId::from("sa_kid"), &kernel);
    for (k, v) in &pm {
        if [
            "id",
            "parent_id",
            "display_name",
            "delete_lock",
            "can",
            "cache_primer_until",
        ]
        .contains(&k.as_str())
        {
            continue;
        }
        assert_eq!(km.get(k), Some(v), "{k} is copied: {km:?}");
    }
    assert_eq!(parent_of(&kernel, "sa_kid"), Some(a.to_string()));
    assert_eq!(km["display_name"], json!("kid"));
    assert_eq!(pm["cache_primer_until"], json!(40));
    assert!(
        km.get("cache_primer_until").is_none(),
        "a row of the parent's own conversation: {km:?}"
    );
    let (pc, kc) = (can_of(&pm), can_of(&km));
    for (t, line) in pc.iter().filter(|(t, _)| *t != "$parent") {
        assert_eq!(kc.get(t), Some(line), "the line on {t} is copied: {kc:?}");
    }
    assert_eq!(kc["$parent"], json!({"call": ["send"]}), "{kc:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fields_are_set_instead_of_the_copy() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_kernel(&tmp, "sa_over").await;
    parent_with_settings(&kernel, &a).await;
    let can = json!({MEMORY: {"call": ["read", "append"]}});
    let out = verb(
        &kernel,
        &a,
        json!({"type": "subagent", "id": "sa_own", "fields": {"context_titles": false, "can": can}}),
    )
    .await;
    assert_eq!(out["id"], "sa_own", "{out}");
    let km = agent_meta(&AgentId::from("sa_own"), &kernel);
    assert_eq!(km["context_titles"], json!(false));
    assert_eq!(
        km["line_summaries"],
        json!(true),
        "the rest is still copied"
    );
    assert_eq!(km["can"], can, "a whole `can` named is the child's");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_bundles_record_wins_over_the_copy_and_its_lines_join() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_kernel(&tmp, "sa_other").await;
    kernel
        .bundles
        .register_meta_yaml(
            "sa_tester",
            &format!(
                "base: {HANDLER_MODULE}\nsentence: A test bundle.\nrecord:\n  post_system_prompt: the tester directive\n  can:\n    sa_target: {{call: [read]}}\n"
            ),
        )
        .unwrap();
    let pm = parent_with_settings(&kernel, &a).await;
    let out = verb(
        &kernel,
        &a,
        json!({"type": "subagent", "id": "sa_worker", "fields": {"handler_module": "sa_tester"}}),
    )
    .await;
    assert_eq!(out["id"], "sa_worker", "{out}");
    let km = agent_meta(&AgentId::from("sa_worker"), &kernel);
    let hm = kernel
        .resolve_target("sa_worker")
        .and_then(|r| r.handler_module.clone());
    assert_eq!(hm.as_deref(), Some("sa_tester"));
    assert_eq!(
        km["post_system_prompt"],
        json!("the tester directive"),
        "the bundle's own record first"
    );
    for k in ["model", "context_titles", "call_form", "repeat_check"] {
        assert_eq!(
            km.get(k),
            pm.get(k),
            "{k}: the bundle names none, so it is copied"
        );
    }
    let kc = can_of(&km);
    assert_eq!(
        kc["sa_target"],
        json!({"call": ["read"]}),
        "the bundle's line: {kc:?}"
    );
    assert_eq!(
        kc.get(MEMORY),
        can_of(&pm).get(MEMORY),
        "the parent's line: {kc:?}"
    );
    assert_eq!(kc["$parent"], json!({"call": ["send"]}), "{kc:?}");
}

/// A child of another compiled bundle takes from the copy only the fields that bundle's
/// record declares: the parent's own settings are not sent to a record that refuses them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_child_of_another_bundle_takes_only_the_fields_its_record_has() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_kernel(&tmp, "sa_kind").await;
    let pm = parent_with_settings(&kernel, &a).await;
    let root = tmp.path().to_string_lossy().into_owned();
    let out = verb(
        &kernel,
        &a,
        json!({"type": "subagent", "id": "sa_files",
            "fields": {"handler_module": "file_bridge.tools", "root": root, "allow": ["."]}}),
    )
    .await;
    assert_eq!(out, json!({"id": "sa_files"}));
    let km = agent_meta(&AgentId::from("sa_files"), &kernel);
    assert_eq!(km["root"], json!(root), "the call's fields: {km:?}");
    for k in ["model", "call_form", "context_titles", "repeat_check"] {
        assert!(pm.contains_key(k), "the parent has {k}: {pm:?}");
        assert!(!km.contains_key(k), "{k} is the parent's alone: {km:?}");
    }
    // a field the CALL names is still judged by the child's record
    let out = verb(
        &kernel,
        &a,
        json!({"type": "subagent", "id": "sa_wrong",
            "fields": {"handler_module": "file_bridge.tools", "root": root, "allow": ["."], "model": "m"}}),
    )
    .await;
    assert_eq!(out["reason"], "bad_arg", "{out}");
    assert!(!kernel.exists("sa_wrong"), "nothing is made");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_asker_with_no_create_line_makes_nothing() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_kernel(&tmp, "sa_denied").await;
    let out = as_agent(
        a.clone(),
        verb(&kernel, &a, json!({"type": "subagent", "id": "sa_nope"})),
    )
    .await;
    assert!(out.get("error").is_some_and(|e| !e.is_null()), "{out}");
    assert!(!kernel.exists("sa_nope"), "{out}");
}

/// The model starts its own child by sending `subagent` to itself; it needs a create
/// line covering its children, and the child holds `send` on it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_model_starts_a_subagent_of_its_own() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_kernel(&tmp, "sa_model").await;
    let mut can = can_of(&agent_meta(&a, &kernel));
    // the fixture's line on `cli` names no agent: a copied line must name one
    can.remove("cli");
    can.insert(
        "kernel_state".into(),
        json!({"create": {"who": ["*"], "what": "*"}}),
    );
    can.insert(a.as_str().into(), json!({"call": ["*"]}));
    update(
        &kernel,
        json!({"type": "update_agent", "id": a.as_str(), "can": can, "context_titles": true}),
    )
    .await;
    let mut args = Map::new();
    args.insert("target_id".into(), json!(a.as_str()));
    args.insert(
        "payload".into(),
        json!({"type": "subagent", "id": "sa_mkid", "fields": {"line_summaries": true}}),
    );
    let answer = call_text("send", &args) + r#"{"name":"done","arguments":{}}"#;
    let s = script(
        &a,
        vec![pass(&answer), pass(r#"{"name":"done","arguments":{}}"#)],
        Duration::ZERO,
    );
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            a.clone(),
            json!({"type": "send", "text": "make one", "client_id": "t"}),
        )],
    )
    .await;
    assert!(settle(&kernel).await, "the agent never went quiet");
    assert!(s.passes_served() >= 1);
    let km = agent_meta(&AgentId::from("sa_mkid"), &kernel);
    if km.is_empty() {
        let rows = as_agent(
            a.clone(),
            crate::memory::store_call(&a, &kernel, json!({"type": "read"})),
        )
        .await;
        panic!(
            "no child; the chat's rows: {}",
            serde_json::to_string(&rows.ok())
                .unwrap_or_default()
                .chars()
                .rev()
                .take(3000)
                .collect::<String>()
                .chars()
                .rev()
                .collect::<String>()
        );
    }
    assert_eq!(
        parent_of(&kernel, "sa_mkid"),
        Some(a.to_string()),
        "made under the model's chat: {km:?}"
    );
    assert_eq!(km["context_titles"], json!(true));
    assert_eq!(km["line_summaries"], json!(true));
    assert_eq!(can_of(&km)["$parent"], json!({"call": ["send"]}));
}

/// No `parent_id`: the child is made under the agent that receives `subagent`, as
/// before; naming that agent is the same place.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn with_no_parent_id_the_child_is_made_under_the_receiver() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_kernel(&tmp, "sa_place").await;
    let out = verb(
        &kernel,
        &a,
        json!({"type": "subagent", "id": "sa_place_kid"}),
    )
    .await;
    assert_eq!(out, json!({"id": "sa_place_kid"}));
    assert_eq!(parent_of(&kernel, "sa_place_kid"), Some(a.to_string()));
    let named = verb(
        &kernel,
        &a,
        json!({"type": "subagent", "id": "sa_place_named", "parent_id": a.as_str()}),
    )
    .await;
    assert_eq!(named, json!({"id": "sa_place_named"}));
    assert_eq!(parent_of(&kernel, "sa_place_named"), Some(a.to_string()));
}

/// The asker holds a create line over the receiver's children, none over the receiver's
/// parent: a child under the receiver is made, one beside it is refused and nothing is
/// made.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_asker_with_no_create_line_over_the_given_parent_makes_nothing() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_kernel(&tmp, "sa_noline").await;
    let mut can = can_of(&agent_meta(&a, &kernel));
    // the fixture's line on `cli` names no agent: a copied line must name one
    can.remove("cli");
    can.insert(
        a.as_str().into(),
        json!({"call": ["*"], "create": {"who": ["*"], "what": "*"}}),
    );
    update(
        &kernel,
        json!({"type": "update_agent", "id": a.as_str(), "can": can}),
    )
    .await;
    let mine = as_agent(
        a.clone(),
        verb(
            &kernel,
            &a,
            json!({"type": "subagent", "id": "sa_noline_mine"}),
        ),
    )
    .await;
    assert_eq!(mine, json!({"id": "sa_noline_mine"}));
    let up = parent_of(&kernel, a.as_str()).expect("the receiver's parent");
    let out = as_agent(
        a.clone(),
        verb(
            &kernel,
            &a,
            json!({"type": "subagent", "id": "sa_noline_up", "parent_id": up}),
        ),
    )
    .await;
    assert!(out.get("error").is_some_and(|e| !e.is_null()), "{out}");
    assert!(!kernel.exists("sa_noline_up"), "{out}");
}

/// The child's lines are capped by the parent it is made under: under the receiver it
/// keeps the receiver's line on its own file leg; under a peer that holds no line there,
/// the operator's create trims it and an agent's create is refused, naming `can`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_childs_lines_are_capped_by_the_given_parent() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_kernel(&tmp, "sa_cap").await;
    let peer = add_peer(&kernel, &tmp, &a).await;
    let ff_a = format!("ff_{a}");
    assert!(can_of(&agent_meta(&a, &kernel)).contains_key(&ff_a));
    assert!(
        !can_of(&agent_meta(&peer, &kernel)).contains_key(&ff_a),
        "the peer holds no line on it"
    );
    let mine = verb(
        &kernel,
        &a,
        json!({"type": "subagent", "id": "sa_cap_mine"}),
    )
    .await;
    assert_eq!(mine, json!({"id": "sa_cap_mine"}));
    assert!(can_of(&agent_meta(&AgentId::from("sa_cap_mine"), &kernel)).contains_key(&ff_a));
    let there = verb(
        &kernel,
        &a,
        json!({"type": "subagent", "id": "sa_cap_there", "parent_id": peer.as_str()}),
    )
    .await;
    assert_eq!(there, json!({"id": "sa_cap_there"}));
    assert_eq!(parent_of(&kernel, "sa_cap_there"), Some(peer.to_string()));
    let kc = can_of(&agent_meta(&AgentId::from("sa_cap_there"), &kernel));
    assert!(!kc.contains_key(&ff_a), "over the peer's cap: {kc:?}");
    assert_eq!(
        kc.get(MEMORY),
        can_of(&agent_meta(&a, &kernel)).get(MEMORY),
        "within it: {kc:?}"
    );
    // an agent asking, with a create line over the peer: the line over the cap refuses it
    let mut can = can_of(&agent_meta(&a, &kernel));
    can.remove("cli");
    can.insert(
        peer.as_str().into(),
        json!({"call": ["*"], "create": {"who": ["*"], "what": "*"}}),
    );
    update(
        &kernel,
        json!({"type": "update_agent", "id": a.as_str(), "can": can}),
    )
    .await;
    let out = as_agent(
        a.clone(),
        verb(
            &kernel,
            &a,
            json!({"type": "subagent", "id": "sa_cap_asked", "parent_id": peer.as_str()}),
        ),
    )
    .await;
    assert_eq!(out["arg"], "can", "{out}");
    assert!(!kernel.exists("sa_cap_asked"), "{out}");
}

/// The model is told it can start a subagent, and how.
#[test]
fn the_model_is_told_about_subagent() {
    let told = crate::model_format::texts::HOWTO_REFLECT;
    for word in [
        "`subagent`",
        "`fields`",
        "`fork: true`",
        "`can`",
        // the root may leave position no create: then even this one needs a line (#1326)
        "`position_creates: false`",
    ] {
        assert!(told.contains(word), "{word} is not told");
    }
}
