//! THE DEV WATCHER (`watch.rs`): the root loader's own watch of `bundles/` on its
//! store. A file changed in a loaded folder bundle reloads it; a folder added is
//! loaded and then reloads on an edit too. Every wait is on the kernel's state
//! stream (an instance's `updated`), never a clock; one outer guard fails a test
//! that would hang.

use super::*;

const NOTES: &str = "base: file_bridge.tools\nsentence: A notes folder.\nrecord:\n  root: notes\n  allow: ['.']\n";
const ELSEWHERE: &str = "base: file_bridge.tools\nsentence: A notes folder.\nrecord:\n  root: elsewhere\n  allow: ['.']\n";
const GUARD: std::time::Duration = std::time::Duration::from_secs(60);

fn bundles_dir(tmp: &TempDir) -> std::path::PathBuf {
    tmp.path().join(".fantastic").join("bundles")
}

fn write_yaml(tmp: &TempDir, name: &str, yaml: &str) {
    let folder = bundles_dir(tmp).join(name);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("bundle.yaml"), yaml).unwrap();
}

/// A booted kernel with its store and the root's watcher running, the folders
/// `names` loaded; the kernel's `updated` events arrive on the returned channel.
async fn watched(
    tmp: &TempDir,
    names: &[&str],
) -> (Arc<Kernel>, tokio::sync::mpsc::UnboundedReceiver<String>) {
    for n in names {
        write_yaml(tmp, n, NOTES);
    }
    let kernel = with_file(tmp);
    crate::folders::load_bundles(&kernel, &tmp.path().join(".fantastic"));
    make_store(&kernel, json!({})).await;
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    kernel.add_state_subscriber(Arc::new(move |ev: &serde_json::Value, _body| {
        if ev["kind"] == json!("updated") {
            if let Some(id) = ev["agent_id"].as_str() {
                let _ = tx.send(id.to_string());
            }
        }
    }));
    boot_root(&kernel).await;
    // the disk watch is armed once its call settles: arm `bundles` and each folder
    // from here too, so no edit below can precede the arming
    for p in std::iter::once("bundles".to_string()).chain(names.iter().map(|n| format!("bundles/{n}"))) {
        let r = root_ask(&kernel, "store", json!({"type": "watch_path", "path": p})).await;
        assert!(r.get("error").is_none(), "{r}");
    }
    (kernel, rx)
}

async fn root_ask(kernel: &Arc<Kernel>, target: &str, payload: serde_json::Value) -> serde_json::Value {
    fantastic_kernel::test_support::send_settled(kernel, vec![Item::new(AgentId::from(target), payload)])
        .await
        .remove(0)
        .result
}

async fn instance(kernel: &Arc<Kernel>, id: &str, bundle: &str) {
    let r = root_reflect(
        kernel,
        json!({"type": "create_agent", "parent_id": "kernel", "id": id, "handler_module": bundle}),
    )
    .await;
    assert_eq!(r["id"], json!(id), "{r}");
}

fn root_of(kernel: &Arc<Kernel>, id: &str) -> serde_json::Value {
    kernel.resolve_target(id).unwrap().record().meta["root"].clone()
}

/// Wait on the state stream until instance `id` inherits `root`.
async fn until_root(
    kernel: &Arc<Kernel>,
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<String>,
    id: &str,
    root: &str,
) {
    tokio::time::timeout(GUARD, async {
        while root_of(kernel, id) != json!(root) {
            rx.recv().await.expect("the state stream ended");
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{id} never inherited root {root}: {}", root_of(kernel, id)));
}

#[tokio::test]
async fn an_edit_in_a_loaded_bundles_folder_reloads_it() {
    let tmp = TempDir::new().unwrap();
    let (kernel, mut rx) = watched(&tmp, &["notes"]).await;
    instance(&kernel, "n1", "notes").await;
    assert_eq!(root_of(&kernel, "n1"), json!("notes"));
    std::fs::write(bundles_dir(&tmp).join("notes").join("bundle.yaml"), ELSEWHERE).unwrap();
    until_root(&kernel, &mut rx, "n1", "elsewhere").await;
    kernel.shutdown().await;
    fantastic_kernel::bootstrap::shutdown(&tmp.path().join(".fantastic")).unwrap();
}

#[tokio::test]
async fn a_bundle_folder_added_loads_and_then_reloads_on_an_edit() {
    let tmp = TempDir::new().unwrap();
    // `zold` is loaded, and sorts after `fresh`: its reload, which the stream shows,
    // comes after the load of `fresh` that precedes it on disk
    let (kernel, mut rx) = watched(&tmp, &["zold"]).await;
    instance(&kernel, "z1", "zold").await;
    // the folder arrives whole, in one step: its `added` finds the bundle.yaml
    let stage = tmp.path().join("stage").join("fresh");
    std::fs::create_dir_all(&stage).unwrap();
    std::fs::write(stage.join("bundle.yaml"), NOTES).unwrap();
    std::fs::rename(&stage, bundles_dir(&tmp).join("fresh")).unwrap();
    std::fs::write(bundles_dir(&tmp).join("zold").join("bundle.yaml"), ELSEWHERE).unwrap();
    until_root(&kernel, &mut rx, "z1", "elsewhere").await;
    // loaded: an instance of it can be made, and an edit reaches it
    instance(&kernel, "f1", "fresh").await;
    assert_eq!(root_of(&kernel, "f1"), json!("notes"));
    std::fs::write(bundles_dir(&tmp).join("fresh").join("bundle.yaml"), ELSEWHERE).unwrap();
    until_root(&kernel, &mut rx, "f1", "elsewhere").await;
    kernel.shutdown().await;
    fantastic_kernel::bootstrap::shutdown(&tmp.path().join(".fantastic")).unwrap();
}
