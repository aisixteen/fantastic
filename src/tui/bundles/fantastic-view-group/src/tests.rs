//! The view group's units: `dock`, `undock`, the page's own edit, and the group that deletes
//! itself with one member left.

use super::*;
use fantastic_kernel::Item;
use serde_json::json;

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

/// A kernel with its root `kernel`, a canvas stand-in `canvas` under it, and the group `g` on it
/// with `layout`.
async fn world(layout: Value) -> Arc<Kernel> {
    let mut kernel = Kernel::new();
    kernel.bundles.register(HANDLER_MODULE, ViewGroupBundle);
    kernel.bundles.register(
        fantastic_core::HANDLER_MODULE,
        fantastic_core::KernelStateBundle::default(),
    );
    let kernel = Arc::new(kernel);
    let root = fantastic_kernel::Agent::new(
        AgentId::from("kernel"),
        Some(fantastic_core::HANDLER_MODULE.to_string()),
        None,
        Default::default(),
        std::path::PathBuf::new(),
        false,
    );
    fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
    kernel.set_root(root);
    let made = op(&kernel, "kernel", json!({"type": "create_agent", "parent_id": "kernel", "id": "g", "handler_module": HANDLER_MODULE, "layout": layout})).await;
    assert!(made.get("error").is_none(), "{made}");
    kernel
}

fn two() -> Value {
    json!({"kind": "tabs", "active": 0, "items": [{"kind": "leaf", "id": "t1"}, {"kind": "leaf", "id": "t2"}]})
}

/// The group's layout in its record, once a write that was asked for has landed (the write is a
/// call: the settle ends this wait, the timeout only ends a test that would hang).
async fn layout_is(kernel: &Arc<Kernel>, want: &Value) {
    let waited = tokio::time::timeout(std::time::Duration::from_secs(60), async {
        loop {
            let now = kernel
                .resolve_target("g")
                .and_then(|a| a.record().meta.get("layout").cloned());
            if now.as_ref() == Some(want) {
                return;
            }
            tokio::task::yield_now().await;
        }
    })
    .await;
    assert!(waited.is_ok(), "the record never held {want}");
}

#[tokio::test]
async fn reflect_names_the_layout_and_its_members_and_carries_no_view() {
    let kernel = world(two()).await;
    let r = op(&kernel, "g", json!({"type": "reflect"})).await;
    assert_eq!(r["members"], json!(["t1", "t2"]), "{r}");
    assert_eq!(r["layout"], two(), "{r}");
    assert!(r.get("view").is_none(), "drawn by its renderer: {r}");
}

#[tokio::test]
async fn dock_on_an_edge_splits_and_in_the_centre_makes_a_tab_and_the_record_follows() {
    let kernel = world(two()).await;
    let r = op(
        &kernel,
        "g",
        json!({"type": "dock", "id": "t3", "target": "t2", "zone": "right"}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
    let want = json!({"kind": "tabs", "active": 1, "items": [{"kind": "leaf", "id": "t1"}, {"kind": "split", "dir": "row", "sizes": [0.5, 0.5], "items": [{"kind": "leaf", "id": "t2"}, {"kind": "leaf", "id": "t3"}]}]});
    assert_eq!(r["layout"], want, "{r}");
    layout_is(&kernel, &want).await;
}

#[tokio::test]
async fn docking_an_id_already_in_the_targets_tabs_selects_it() {
    let kernel = world(two()).await;
    let r = op(
        &kernel,
        "g",
        json!({"type": "dock", "id": "t2", "target": "t1", "zone": "center"}),
    )
    .await;
    let want = json!({"kind": "tabs", "active": 1, "items": [{"kind": "leaf", "id": "t1"}, {"kind": "leaf", "id": "t2"}]});
    assert_eq!(r["layout"], want, "{r}");
    layout_is(&kernel, &want).await;
}

#[tokio::test]
async fn dock_refuses_a_target_that_is_no_member_and_an_unknown_zone() {
    let kernel = world(two()).await;
    let r = op(
        &kernel,
        "g",
        json!({"type": "dock", "id": "t3", "target": "zz", "zone": "left"}),
    )
    .await;
    assert_eq!(r["reason"], "not_found", "{r}");
    let r = op(
        &kernel,
        "g",
        json!({"type": "dock", "id": "t3", "target": "t1", "zone": "diagonal"}),
    )
    .await;
    assert!(r.get("error").is_some(), "{r}");
}

#[tokio::test]
async fn undock_takes_one_out_and_the_group_stays_while_two_remain() {
    let three = json!({"kind": "tabs", "active": 0, "items": [{"kind": "leaf", "id": "t1"}, {"kind": "leaf", "id": "t2"}, {"kind": "leaf", "id": "t3"}]});
    let kernel = world(three).await;
    let r = op(&kernel, "g", json!({"type": "undock", "id": "t1"})).await;
    let want = json!({"kind": "tabs", "active": 0, "items": [{"kind": "leaf", "id": "t2"}, {"kind": "leaf", "id": "t3"}]});
    assert_eq!(r["layout"], want, "{r}");
    layout_is(&kernel, &want).await;
    assert!(kernel.exists("g"));
}

#[tokio::test]
async fn with_one_member_left_the_reply_says_alone_and_the_group_is_not_left_to_delete_itself() {
    let kernel = world(two()).await;
    let r = op(&kernel, "g", json!({"type": "undock", "id": "t1"})).await;
    let lone = json!({"kind": "leaf", "id": "t2"});
    assert_eq!((&r["alone"], &r["layout"]), (&json!(true), &lone), "{r}");
    layout_is(&kernel, &lone).await;
    // an agent cannot delete itself (the kernel refuses): whoever made it deletes it
    let r = op(
        &kernel,
        "kernel",
        json!({"type": "delete_agent", "id": "g"}),
    )
    .await;
    assert_eq!(r["deleted"], json!(true), "{r}");
}

#[tokio::test]
async fn the_page_edits_its_layout_and_the_group_hears_it_on_its_inbox() {
    let kernel = world(two()).await;
    let mut rx = kernel.ensure_inbox(&AgentId::from("g"));
    let next = json!({"kind": "tabs", "active": 1, "items": [{"kind": "leaf", "id": "t1"}, {"kind": "leaf", "id": "t2"}]});
    let r = op(&kernel, "g", json!({"type": "layout", "layout": next})).await;
    assert_eq!(r["layout"], next, "{r}");
    layout_is(&kernel, &next).await;
    // the call itself is on the inbox first; the event is waited for, the timeout only ends a test that would hang
    let heard = tokio::time::timeout(std::time::Duration::from_secs(60), async {
        loop {
            let got = rx.recv().await.expect("open");
            if got.payload["type"] == "layout" {
                return (*got.payload).clone();
            }
        }
    })
    .await
    .expect("published");
    assert_eq!(heard, json!({"type": "layout", "layout": next}));
    // anything but `layout` is not the page's to change, and a tree that is none is refused
    let r = op(
        &kernel,
        "g",
        json!({"type": "layout", "layout": next, "display_name": "x"}),
    )
    .await;
    assert_eq!(r["reason"], "bad_arg", "{r}");
    let r = op(
        &kernel,
        "g",
        json!({"type": "layout", "layout": {"kind": "nope"}}),
    )
    .await;
    assert_eq!(r["reason"], "bad_arg", "{r}");
}

#[tokio::test]
async fn the_page_dock_and_undock_are_the_verbs() {
    let kernel = world(two()).await;
    let r = op(
        &kernel,
        "g",
        json!({"type": "dock", "id": "t3", "target": "t1", "zone": "left"}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
    assert_eq!(
        r["layout"]["items"].as_array().map(Vec::len),
        Some(2),
        "{r}"
    );
}

/// The renderer: an ES module the page mounts.
#[test]
fn renderer_is_declared() {
    let source =
        Handler::renderer(&ViewGroupBundle, &Map::new()).expect("the group has a renderer");
    assert!(
        source.contains("export function mount(ctx)"),
        "an ES module with mount"
    );
    assert!(
        source.contains("ctx.page.dock"),
        "it draws through the page's dock view"
    );
    assert!(!source.contains("fantastic."), "no page global: only ctx");
}

/// The bundle's resource file loads, and every call names a key it holds with exactly its
/// parameters (#760).
#[test]
fn the_texts_match_their_calls() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let problems = fantastic_kernel::refusal::check::check_sources(&TEXTS, &root);
    assert!(problems.is_empty(), "{problems:#?}");
}
