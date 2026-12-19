//! Binary-channel path gate, per verb (#155). Every path-carrying verb sent over
//! the BINARY channel with a path outside the exposed view is refused, and nothing
//! reaches the disk.

use super::*;
use fantastic_kernel::{Agent, Item};
use serde_json::json;

/// A bridge `fb` rooted at `tmp/served`, exposing only `sub/`. Outside the view:
/// `other.txt` (a file) and `priv/p.txt` (a directory). `extra` is merged into
/// the create_agent payload (e.g. `readonly`).
async fn bridge(tmp: &tempfile::TempDir, extra: Value) -> Arc<Kernel> {
    let served = tmp.path().join("served");
    std::fs::create_dir_all(served.join("sub")).unwrap();
    std::fs::write(served.join("sub/in.txt"), "old\n").unwrap();
    std::fs::write(served.join("other.txt"), "secret\n").unwrap();
    std::fs::create_dir_all(served.join("priv")).unwrap();
    std::fs::write(served.join("priv/p.txt"), "p\n").unwrap();
    let mut kernel = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
        state_dir: tmp.path().join(".fantastic"),
        work_dir: tmp.path().to_path_buf(),
    });
    kernel
        .bundles
        .register(HANDLER_MODULE, FileBundle::default());
    let kernel = Arc::new(kernel);
    let root = Agent::new(
        AgentId::from("kernel_state"),
        None,
        None,
        serde_json::Map::new(),
        tmp.path().join(".fantastic"),
        false,
    );
    fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
    kernel.set_root(root);
    let mut cfg = json!({
        "type": "create_agent",
        "parent_id": "kernel",
        "handler_module": HANDLER_MODULE,
        "id": "fb",
        "root": served.display().to_string(),
        "allow": ["sub"],
    });
    cfg.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from("kernel_state"), cfg)],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["id"], "fb", "{r}");
    kernel
}

/// A verb over the BINARY channel: the header plus the body at `bytes`.
async fn bin(k: &Arc<Kernel>, header: Value, blob: &[u8]) -> Value {
    fantastic_kernel::test_support::send_settled(
        k,
        vec![Item::new(AgentId::from("fb"), header).with_binary_key("bytes", blob.to_vec())],
    )
    .await
    .remove(0)
    .result
}

/// The same verb over the TEXT channel.
async fn txt(k: &Arc<Kernel>, header: Value) -> Value {
    fantastic_kernel::test_support::send_settled(k, vec![Item::new(AgentId::from("fb"), header)])
        .await
        .remove(0)
        .result
}

fn refused(r: &Value) {
    assert!(r.get("error").is_some(), "expected a refusal, got {r}");
}

fn served(tmp: &tempfile::TempDir, rel: &str) -> std::path::PathBuf {
    tmp.path().join("served").join(rel)
}

#[tokio::test]
async fn list_outside_is_refused() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = bridge(&tmp, json!({})).await;
    refused(&bin(&k, json!({"type": "list", "path": "priv"}), b"").await);
}

#[tokio::test]
async fn read_outside_is_refused() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = bridge(&tmp, json!({})).await;
    refused(&bin(&k, json!({"type": "read", "path": "other.txt"}), b"").await);
}

#[tokio::test]
async fn read_stream_outside_is_refused() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = bridge(&tmp, json!({})).await;
    refused(&bin(&k, json!({"type": "read_stream", "path": "other.txt"}), b"").await);
}

#[tokio::test]
async fn watch_path_outside_is_refused() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = bridge(&tmp, json!({})).await;
    refused(&bin(&k, json!({"type": "watch_path", "path": "other.txt"}), b"").await);
}

#[tokio::test]
async fn write_outside_is_refused_and_creates_nothing() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = bridge(&tmp, json!({})).await;
    refused(&bin(&k, json!({"type": "write", "path": "new.txt"}), b"x").await);
    assert!(!served(&tmp, "new.txt").exists());
}

#[tokio::test]
async fn append_outside_is_refused() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = bridge(&tmp, json!({})).await;
    refused(&bin(&k, json!({"type": "append", "path": "other.txt"}), b"x").await);
    assert_eq!(
        std::fs::read(served(&tmp, "other.txt")).unwrap(),
        b"secret\n"
    );
}

#[tokio::test]
async fn write_stream_outside_is_refused() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = bridge(&tmp, json!({})).await;
    refused(&bin(&k, json!({"type": "write_stream", "path": "new.bin"}), b"x").await);
    assert!(!served(&tmp, "new.bin").exists());
}

#[tokio::test]
async fn delete_outside_is_refused_and_the_file_stays() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = bridge(&tmp, json!({})).await;
    refused(&bin(&k, json!({"type": "delete", "path": "other.txt"}), b"").await);
    assert!(served(&tmp, "other.txt").exists());
}

#[tokio::test]
async fn mkdir_outside_is_refused() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = bridge(&tmp, json!({})).await;
    refused(&bin(&k, json!({"type": "mkdir", "path": "newdir"}), b"").await);
    assert!(!served(&tmp, "newdir").exists());
}

#[tokio::test]
async fn undo_outside_is_refused() {
    // Seed a REAL undo slot for other.txt: open it, write it (the slot now holds
    // "secret\n"), then close the view again. Without the gate, undo would swap the
    // slot back in and overwrite "changed\n" with "secret\n".
    let tmp = tempfile::TempDir::new().unwrap();
    let k = bridge(&tmp, json!({"allow": ["sub", "other.txt"]})).await;
    let w = bin(
        &k,
        json!({"type": "write", "path": "other.txt"}),
        b"changed\n",
    )
    .await;
    assert!(w.get("error").is_none(), "{w}");
    let r = fantastic_kernel::test_support::send_settled(
        &k,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "update_agent", "id": "fb", "allow": ["sub"]}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert!(r.get("error").is_none(), "{r}");
    refused(&bin(&k, json!({"type": "undo", "path": "other.txt"}), b"").await);
    assert_eq!(
        std::fs::read(served(&tmp, "other.txt")).unwrap(),
        b"changed\n"
    );
}

#[tokio::test]
async fn edit_with_one_path_outside_writes_nothing() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = bridge(&tmp, json!({})).await;
    let patch = "<<<<<<< SEARCH sub/in.txt\nold\n=======\nnew\n>>>>>>> REPLACE\n\
                 <<<<<<< SEARCH other.txt\nsecret\n=======\nchanged\n>>>>>>> REPLACE\n";
    let header = json!({"type": "edit", "edits": [{"path": "sub/in.txt"}, {"path": "other.txt"}]});
    refused(&bin(&k, header, patch.as_bytes()).await);
    assert_eq!(std::fs::read(served(&tmp, "sub/in.txt")).unwrap(), b"old\n");
    assert_eq!(
        std::fs::read(served(&tmp, "other.txt")).unwrap(),
        b"secret\n"
    );
}

#[tokio::test]
async fn rename_out_of_the_view_is_refused() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = bridge(&tmp, json!({})).await;
    let header = json!({"type": "rename", "old_path": "other.txt", "new_path": "sub/moved.txt"});
    refused(&bin(&k, header, b"").await);
    assert!(served(&tmp, "other.txt").exists());
    assert!(!served(&tmp, "sub/moved.txt").exists());
}

#[tokio::test]
async fn rename_into_the_view_from_outside_is_refused() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = bridge(&tmp, json!({})).await;
    let header =
        json!({"type": "rename", "old_path": "priv/p.txt", "new_path": "sub/imported.txt"});
    refused(&bin(&k, header, b"").await);
    assert!(served(&tmp, "priv/p.txt").exists());
    assert!(!served(&tmp, "sub/imported.txt").exists());
}

#[tokio::test]
async fn dotdot_and_absolute_paths_are_refused() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = bridge(&tmp, json!({})).await;
    refused(&bin(&k, json!({"type": "read", "path": "../other.txt"}), b"").await);
    refused(&bin(&k, json!({"type": "read", "path": "/etc/passwd"}), b"").await);
    refused(&bin(&k, json!({"type": "write", "path": "../escape.txt"}), b"x").await);
}

#[tokio::test]
async fn inside_paths_work_for_every_verb() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = bridge(&tmp, json!({})).await;
    let r = bin(&k, json!({"type": "read", "path": "sub/in.txt"}), b"").await;
    assert!(r.get("error").is_none(), "{r}");
    let w = bin(&k, json!({"type": "write", "path": "sub/in.txt"}), b"new\n").await;
    assert!(w.get("error").is_none(), "{w}");
    assert_eq!(std::fs::read(served(&tmp, "sub/in.txt")).unwrap(), b"new\n");
}

#[tokio::test]
async fn binary_and_json_channels_give_the_same_refusal() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = bridge(&tmp, json!({})).await;
    let header = json!({"type": "read", "path": "other.txt"});
    let b = bin(&k, header.clone(), b"").await;
    let t = txt(&k, header).await;
    assert_eq!(b, t);
}

/// The kernel state folder is never exposed, even by `allow: ["."]`: it holds
/// the records and their lines.
#[tokio::test]
async fn the_state_folder_is_refused_under_a_whole_project_allow() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = bridge(&tmp, json!({"allow": ["."]})).await;
    let rec = served(&tmp, ".fantastic/agents/x/agent.yaml");
    std::fs::create_dir_all(rec.parent().unwrap()).unwrap();
    std::fs::write(&rec, "can: secret\n").unwrap();
    let p = ".fantastic/agents/x/agent.yaml";
    for verb in ["read", "read_stream", "watch_path", "list"] {
        let path = if verb == "list" {
            ".fantastic/agents"
        } else {
            p
        };
        let r = bin(&k, json!({"type": verb, "path": path}), b"").await;
        refused(&r);
        assert!(!r.to_string().contains("secret"), "{verb}: {r}");
    }
    let top = bin(&k, json!({"type": "list", "path": "."}), b"").await;
    assert!(!top.to_string().contains(".fantastic"), "{top}");
    assert!(top.to_string().contains("other.txt"), "{top}");
    assert!(txt(&k, json!({"type": "read", "path": "other.txt"}))
        .await
        .get("error")
        .is_none());
}

/// A bridge rooted over a work folder whose `allow` names no path under `.fantastic/`
/// (the stock blueprint's form): a write there is `not_found` (not exposed) and creates nothing.
#[tokio::test]
async fn write_under_state_folder_outside_allow_is_refused_and_creates_nothing() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = bridge(&tmp, json!({})).await;
    let r = txt(
        &k,
        json!({"type": "write", "path": ".fantastic/agents/x.json", "bytes": "{}"}),
    )
    .await;
    assert_eq!(r["reason"], "not_found", "{r}");
    assert!(
        r["error"]
            .as_str()
            .unwrap()
            .contains("is not exposed by this bridge"),
        "{r}"
    );
    assert!(!served(&tmp, ".fantastic/agents/x.json").exists());
}
