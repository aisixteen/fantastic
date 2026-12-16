//! WHAT A CHAT PASSES ON (#1192): a chat its model creates, of the creator's own kind,
//! runs as the creator runs (call form, knobs, repeat check); another kind of agent gets
//! nothing; a field the create names stays as written.

use super::*;

async fn kernel_call(kernel: &Arc<Kernel>, payload: Value) -> Value {
    fantastic_kernel::test_support::send_settled(kernel, vec![Item::new(AgentId::from("kernel_state"), payload)])
        .await
        .remove(0)
        .result
}

fn create(fields: Value) -> String {
    let mut args = Map::new();
    args.insert("target_id".into(), json!("kernel_state"));
    let mut payload = json!({"type": "create_agent"});
    payload.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
    args.insert("payload".into(), payload);
    call_text("send", &args)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_of_its_own_kind_runs_as_its_creator() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_kernel(&tmp, "carry").await;
    let check = json!({"all_models": {"max_loops": 2}});
    let mut can = crate::helpers::agent_meta(&a, &kernel)["can"].as_object().cloned().unwrap_or_default();
    can.insert("kernel_state".into(), json!({"create": {"who": ["*"], "what": "*"}}));
    let r = kernel_call(&kernel, json!({"type": "update_agent", "id": a.as_str(), "can": can,
        "call_form": "json", "temperature": 0.3, "top_p": 0.9, "repeat_check": check})).await;
    assert_eq!(r["updated"], true, "{r}");
    let root = tmp.path().to_string_lossy().to_string();
    let answer = [
        create(json!({"handler_module": HANDLER_MODULE, "parent_id": a.as_str(), "id": "kid", "model": "test-model"})),
        create(json!({"handler_module": HANDLER_MODULE, "parent_id": a.as_str(), "id": "own", "model": "test-model", "temperature": 0.9})),
        create(json!({"handler_module": "file_bridge.tools", "parent_id": a.as_str(), "id": "fb_kid", "root": root, "allow": ["."]})),
    ]
    .concat()
        + r#"{"name":"done","arguments":{}}"#;
    let s = script(&a, vec![pass(&answer), pass(r#"{"name":"done","arguments":{}}"#)], Duration::ZERO);
    let _ = fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(
        a.clone(),
        json!({"type": "send", "text": "make them", "client_id": "t"}),
    )])
    .await;
    assert!(settle(&kernel).await, "the agent never went quiet");
    assert!(s.passes_served() >= 1);
    let meta = |id: &str| crate::helpers::agent_meta(&AgentId::from(id), &kernel);
    let kid = meta("kid");
    assert_eq!(kid.get("call_form"), Some(&json!("json")), "{kid:?}");
    assert_eq!(kid.get("temperature"), Some(&json!(0.3)), "{kid:?}");
    assert_eq!(kid.get("top_p"), Some(&json!(0.9)), "{kid:?}");
    assert_eq!(kid.get("repeat_check"), Some(&check), "{kid:?}");
    let own = meta("own");
    assert_eq!(own.get("temperature"), Some(&json!(0.9)), "the create's own value stays: {own:?}");
    assert_eq!(own.get("repeat_check"), Some(&check), "{own:?}");
    let fb = meta("fb_kid");
    assert!(fb.contains_key("root"), "the bridge was made: {fb:?}");
    for k in ["call_form", "temperature", "top_p", "repeat_check"] {
        assert!(!fb.contains_key(k), "another kind gets nothing: {k} in {fb:?}");
    }
}

/// The model is told what a create carries, every field of it by name.
#[test]
fn the_model_is_told_every_carried_field() {
    let told = crate::model_format::texts::HOWTO_REFLECT;
    for k in crate::record::KNOBS.iter().chain(crate::carry::CARRIED.iter()) {
        assert!(told.contains(&format!("`{k}`")), "{k} is carried but not told");
    }
}
