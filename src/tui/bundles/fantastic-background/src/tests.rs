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
        &BackgroundBundle,
        &AgentId::from("background"),
        Arc::new(payload),
        None,
        kernel,
    )
    .await
    .unwrap()
    .0
    .unwrap()
}

/// A kernel with its root and the agent `background` under it, its record `meta`.
fn world(meta: Value) -> Arc<Kernel> {
    let mut kernel = Kernel::new();
    kernel.bundles.register(HANDLER_MODULE, BackgroundBundle);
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
            AgentId::from("background"),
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
async fn reflect_lists_the_light_and_the_stock_scenes_then_the_plain_shaders_and_the_one_picked() {
    let kernel = world(json!({}));
    let r = op(&kernel, "background", json!({"type": "reflect"})).await;
    let names: Vec<&str> = r["list"]
        .as_array()
        .expect("a list")
        .iter()
        .filter_map(|s| s["name"].as_str())
        .collect();
    assert_eq!(
        names.len(),
        21,
        "the light, four scenes in four colour sets, then three shaders and one image: {names:?}"
    );
    assert_eq!(
        &names[..6],
        [
            "light",
            "isoline-ember",
            "isoline-lagoon",
            "isoline-damson",
            "isoline-cloud",
            "glyph-ember"
        ]
    );
    assert_eq!(
        &names[17..],
        ["raymarch-rings", "plasma-waves", "violet-pulse", "halftone"]
    );
    assert_eq!(
        r["list"][1]["note"],
        "topographic hairlines · one burning contour"
    );
    assert!(r.get("source").is_none(), "the sources are the page's: {r}");
    assert_eq!(
        r["background"],
        Value::Null,
        "none picked: the page draws the first"
    );
    assert_eq!(r["sentence"], MAN);
}

#[tokio::test]
async fn a_plain_shader_is_picked_by_name_like_a_stock_scene() {
    for name in ["raymarch-rings", "moire-cloud"] {
        let kernel = world(json!({"background": name}));
        let r = op(&kernel, "background", json!({"type": "reflect"})).await;
        assert_eq!(r["background"], name, "{r}");
        assert_eq!(
            Handler::validate_meta(
                &BackgroundBundle,
                json!({"background": name}).as_object().unwrap(),
                &Map::new()
            ),
            None
        );
    }
}

#[test]
fn a_name_in_neither_the_stock_nor_the_shaders_is_refused_and_a_listed_name_or_none_is_not() {
    let rec = Map::new();
    let meta = |v: Value| v.as_object().cloned().unwrap();
    for ok in [
        json!({}),
        json!({"background": null}),
        json!({"background": "copper-lagoon"}),
        json!({"background": "violet-pulse"}),
        json!({"display_name": "x"}),
    ] {
        assert_eq!(
            Handler::validate_meta(&BackgroundBundle, &meta(ok.clone()), &rec),
            None,
            "{ok}"
        );
    }
    for (bad, says) in [
        (json!("isoline"), "\"isoline\""),
        (json!("blue-gradient"), "\"blue-gradient\""),
        (json!(7), "7"),
    ] {
        assert_eq!(
            Handler::validate_meta(&BackgroundBundle, &meta(json!({"background": bad})), &rec),
            Some(format!(
                "background: {says} is no background of the list (its reflect lists them)"
            ))
        );
    }
}

#[tokio::test]
async fn from_its_boot_it_publishes_each_change_of_its_background_and_nothing_else() {
    let kernel = world(json!({}));
    let me = AgentId::from("background");
    let mut rx = kernel.ensure_inbox(&me);
    let boot = json!({"type": "boot"});
    assert_eq!(ask(&kernel, boot.clone()).await, json!({"following": true}));
    assert_eq!(
        ask(&kernel, boot).await,
        json!({"following": true}),
        "a second boot: still one tap"
    );
    // another field of its own, and another agent's background: not its change
    kernel.publish_state(
        json!({"agent_id": "background", "kind": "updated", "changed": ["display_name"]}),
    );
    kernel
        .publish_state(json!({"agent_id": "other", "kind": "updated", "changed": ["background"]}));
    kernel.publish_state(
        json!({"agent_id": "background", "kind": "updated", "changed": ["background"]}),
    );
    // the event is waited for; the timeout only ends a test that would hang
    let got = tokio::time::timeout(std::time::Duration::from_secs(60), rx.recv())
        .await
        .expect("published")
        .expect("open");
    assert_eq!(
        *got.payload,
        json!({"type": "agent_updated", "id": "background"})
    );
    assert!(rx.try_recv().is_none(), "nothing else was published");
    // deleted: it publishes no more
    fantastic_kernel::Bundle::on_delete(&BackgroundBundle, &me, &kernel)
        .await
        .unwrap();
    kernel.publish_state(
        json!({"agent_id": "background", "kind": "updated", "changed": ["background"]}),
    );
    for _ in 0..32 {
        tokio::task::yield_now().await;
    }
    assert!(
        rx.try_recv().is_none(),
        "a deleted background agent publishes nothing"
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
    let src =
        Handler::renderer(&BackgroundBundle, &Map::new()).expect("the agent has a view of its own");
    assert!(src.contains("export const mount = (ctx) =>"), "{src}");
    assert!(src.contains("class BackgroundViewVM"), "{src}");
}
