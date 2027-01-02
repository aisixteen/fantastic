use super::*;
use fantastic_kernel::Item;

/// A test call as the operator: the settle's reply.
async fn op(kernel: &Arc<Kernel>, target: &str, payload: Value) -> Value {
    fantastic_kernel::send::as_operator(fantastic_kernel::test_support::settled(
        kernel,
        vec![Item::new(AgentId::from(target), payload)],
    ))
    .await
    .remove(0)
    .result
}

/// A call straight to the bundle's handler (no inbox), as the kernel's boot sends it.
async fn ask(kernel: &Arc<Kernel>, payload: Value) -> Value {
    fantastic_kernel::Bundle::handle_binary(
        &SkinBundle,
        &AgentId::from("skin"),
        Arc::new(payload),
        None,
        kernel,
    )
    .await
    .unwrap()
    .0
    .unwrap()
}

/// A kernel with its root and the agent `skin` under it, its record `meta`.
fn world(meta: Value) -> Arc<Kernel> {
    let mut kernel = Kernel::new();
    kernel.bundles.register(HANDLER_MODULE, SkinBundle);
    let kernel = Arc::new(kernel);
    let root = fantastic_kernel::Agent::new(
        AgentId::from("root"),
        None,
        None,
        Map::new(),
        std::path::PathBuf::new(),
        false,
    );
    fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
    kernel.set_root(root);
    fantastic_kernel::test_support::register(
        &kernel,
        fantastic_kernel::Agent::new(
            AgentId::from("skin"),
            Some(HANDLER_MODULE.to_string()),
            Some(AgentId::from("root")),
            meta.as_object().cloned().unwrap_or_default(),
            std::path::PathBuf::new(),
            false,
        ),
    );
    kernel
}

#[tokio::test]
async fn reflect_carries_the_stock_skins_by_name_and_the_one_picked() {
    let kernel = world(json!({}));
    let r = op(&kernel, "skin", json!({"type": "reflect"})).await;
    let names: Vec<&str> = r["stock"]
        .as_array()
        .expect("a stock list")
        .iter()
        .filter_map(|s| s["name"].as_str())
        .collect();
    assert_eq!(names, ["day", "night", "dark", "glass", "ember"], "{r}");
    assert_eq!(
        r["stock"][2]["tokens"]["color"]["page"]["bg"]["$value"]["hex"], "#120726",
        "each skin carries its tokens"
    );
    assert_eq!(
        r["stock"][2]["note"],
        "the canvas's own look: deep violet cells, a lilac accent (the web default)"
    );
    assert_eq!(r["skin"], Value::Null, "none picked: the backdrop's");
    assert_eq!(r["sentence"], MAN);
    let kernel = world(json!({"skin": "day"}));
    let r = op(&kernel, "skin", json!({"type": "reflect"})).await;
    assert_eq!(r["skin"], "day");
}

#[test]
fn a_name_the_stock_list_lacks_is_refused_and_a_stock_name_or_none_is_not() {
    let rec = Map::new();
    let meta = |v: Value| v.as_object().cloned().unwrap();
    for ok in [
        json!({}),
        json!({"skin": null}),
        json!({"skin": "glass"}),
        json!({"display_name": "x"}),
    ] {
        assert_eq!(
            Handler::validate_meta(&SkinBundle, &meta(ok.clone()), &rec),
            None,
            "{ok}"
        );
    }
    assert_eq!(
        Handler::validate_meta(&SkinBundle, &meta(json!({"skin": "paper"})), &rec),
        Some("skin: \"paper\" is no stock skin (day, night, dark, glass, ember)".into())
    );
    assert_eq!(
        Handler::validate_meta(&SkinBundle, &meta(json!({"skin": 3})), &rec),
        Some("skin: 3 is no stock skin (day, night, dark, glass, ember)".into())
    );
}

#[tokio::test]
async fn from_its_boot_it_publishes_each_change_of_its_skin_and_nothing_else() {
    let kernel = world(json!({}));
    let me = AgentId::from("skin");
    let mut rx = kernel.ensure_inbox(&me);
    let boot = json!({"type": "boot"});
    assert_eq!(ask(&kernel, boot.clone()).await, json!({"following": true}));
    assert_eq!(
        ask(&kernel, boot).await,
        json!({"following": true}),
        "a second boot: still one tap"
    );
    // another field of its own, and another agent's skin: not its change
    kernel
        .publish_state(json!({"agent_id": "skin", "kind": "updated", "changed": ["display_name"]}));
    kernel.publish_state(json!({"agent_id": "other", "kind": "updated", "changed": ["skin"]}));
    kernel.publish_state(json!({"agent_id": "skin", "kind": "updated", "changed": ["skin"]}));
    // the event is waited for; the timeout only ends a test that would hang
    let got = tokio::time::timeout(std::time::Duration::from_secs(60), rx.recv())
        .await
        .expect("published")
        .expect("open");
    assert_eq!(*got.payload, json!({"type": "agent_updated", "id": "skin"}));
    assert!(rx.try_recv().is_none(), "nothing else was published");
    // deleted: it publishes no more
    fantastic_kernel::Bundle::on_delete(&SkinBundle, &me, &kernel)
        .await
        .unwrap();
    kernel.publish_state(json!({"agent_id": "skin", "kind": "updated", "changed": ["skin"]}));
    for _ in 0..32 {
        tokio::task::yield_now().await;
    }
    assert!(
        rx.try_recv().is_none(),
        "a deleted skin agent publishes nothing"
    );
}

/// The bundle's resource file loads, and every call names a key it holds with exactly its
/// parameters (#760).
#[test]
fn the_texts_match_their_calls() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let problems = fantastic_kernel::refusal::check::check_sources(&TEXTS, &root);
    assert!(problems.is_empty(), "{problems:#?}");
}

#[test]
fn renderer_is_declared() {
    let src = Handler::renderer(&SkinBundle, &Map::new()).expect("the agent has a view of its own");
    assert!(src.contains("export const mount = (ctx) =>"), "{src}");
    assert!(src.contains("class SkinViewVM"), "{src}");
}
