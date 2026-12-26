//! Persistence integration — Agent records survive write→read cycles
//! and weak-load skip+log fires the documented contract line.
//!
//! Persistence is now INVERTED: the substrate persists records THROUGH a
//! DISCOVERED `file_bridge` provider's stream verbs (no direct `fs::write`).
//! These tests wire a minimal provider (`FakeStore`, a stand-in for the real
//! `fantastic-file` bundle — which can't be a dev-dep here without a cycle)
//! and assert the record lands on disk via it. With NO provider wired, persist
//! is a no-op (RAM) — also asserted.

use async_trait::async_trait;
use fantastic_kernel::Item;
use fantastic_kernel::{Agent, AgentId, BundleRegistry, Handler, Kernel, Reply, StorageMode};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tempfile::TempDir;

// A noop bundle so we can register a recognized handler_module for
// the weak-load contrast tests (known vs unknown).
struct NoopBundle;

#[async_trait]
impl Handler for NoopBundle {
    type Call = fantastic_kernel::test_support::NoCall;
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn name(&self) -> &str {
        "noop"
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        fantastic_kernel::test_support::no_verbs()
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    async fn handle(
        &self,
        _id: &AgentId,
        _call: Self::Call,
        _kernel: &std::sync::Arc<Kernel>,
    ) -> Result<Reply, Box<dyn std::error::Error + Send + Sync>> {
        Ok(None)
    }
}

/// Like [`NoopBundle`], under another name.
struct ReadmeBundle;

#[async_trait]
impl Handler for ReadmeBundle {
    type Call = fantastic_kernel::test_support::NoCall;
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn name(&self) -> &str {
        "readme_bundle"
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        fantastic_kernel::test_support::no_verbs()
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    async fn handle(
        &self,
        _id: &AgentId,
        _call: Self::Call,
        _kernel: &std::sync::Arc<Kernel>,
    ) -> Result<Reply, Box<dyn std::error::Error + Send + Sync>> {
        Ok(None)
    }
}

/// The marker that makes a [`FakeStore`] a full disk.
const NO_SPACE: &str = "no_space";

/// A minimal stand-in for the real `file_bridge` provider — answers
/// `read_stream`/`write_stream` (raw bytes via the binary channel) and `delete`
/// over a real directory (`root`). Registered under `file_bridge.tools` so
/// `persistence::find_store` discovers it. NOT gated (a fake) — the real
/// bundle's gate is tested in `fantastic-file`.
///
/// While its root holds a file named [`NO_SPACE`], a write makes an empty file and fails.
struct FakeStore {
    root: PathBuf,
}

#[async_trait]
impl Handler for FakeStore {
    type Call = fantastic_kernel::test_support::declared_fixtures::store_verbs::Call;
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn name(&self) -> &str {
        "file_bridge"
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        fantastic_kernel::test_support::declared_fixtures::store_verbs::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    async fn handle(
        &self,
        _id: &AgentId,
        call: Self::Call,
        _kernel: &Arc<Kernel>,
    ) -> Result<Reply, Box<dyn std::error::Error + Send + Sync>> {
        let payload = &call.payload();
        let verb = payload.get("type").and_then(Value::as_str).unwrap_or("");
        if verb == "delete" {
            let path = payload.get("path").and_then(Value::as_str).unwrap_or("");
            let target = self.root.join(path);
            let _ = if target.is_dir() {
                std::fs::remove_dir_all(&target)
            } else {
                std::fs::remove_file(&target)
            };
            return Ok(Some(json!({"deleted": true})));
        }
        if verb == "rename" {
            // The commit protocol's atomic op — a text-channel verb, no blob.
            let old_path = payload
                .get("old_path")
                .and_then(Value::as_str)
                .unwrap_or("");
            let new_path = payload
                .get("new_path")
                .and_then(Value::as_str)
                .unwrap_or("");
            let old = self.root.join(old_path);
            let new = self.root.join(new_path);
            if let Some(parent) = new.parent() {
                std::fs::create_dir_all(parent).ok();
            }
            return match std::fs::rename(&old, &new) {
                Ok(()) => Ok(Some(json!({"renamed": true}))),
                Err(e) => Ok(Some(json!({"error": format!("FakeStore rename: {e}")}))),
            };
        }
        Ok(Some(
            json!({"error": format!("FakeStore: text verb {verb:?}")}),
        ))
    }
    async fn handle_binary(
        &self,
        id: &AgentId,
        call: Self::Call,
        body: Option<fantastic_kernel::Blob>,
        kernel: &Arc<Kernel>,
    ) -> Result<(Reply, Option<fantastic_kernel::Blob>), Box<dyn std::error::Error + Send + Sync>>
    {
        let header = call.payload();
        let blob: Vec<u8> = body.map(|b| b.bytes.to_vec()).unwrap_or_default();
        let verb = header.get("type").and_then(Value::as_str).unwrap_or("");
        let path = header.get("path").and_then(Value::as_str).unwrap_or("");
        let target = self.root.join(path);
        match verb {
            "read_stream" => match std::fs::read(&target) {
                // one page, the whole file: `eof` is part of the provider's reply
                Ok(bytes) => Ok((
                    Some(json!({"size": bytes.len(), "eof": true})),
                    Some(fantastic_kernel::Blob::key("bytes", bytes)),
                )),
                Err(_) => Ok((Some(json!({"error": "not found"})), None)),
            },
            "write_stream" => {
                if let Some(parent) = target.parent() {
                    std::fs::create_dir_all(parent).ok();
                }
                // out of space, a file can still be made, only not filled
                if self.root.join(NO_SPACE).exists() {
                    std::fs::write(&target, b"").ok();
                    return Ok((Some(json!({"error": "FakeStore: no space left"})), None));
                }
                std::fs::write(&target, &blob).ok();
                Ok((Some(json!({"written": blob.len()})), None))
            }
            // every other verb is the JSON half — the kernel dispatches
            // EVERY call here
            _ => Ok((self.handle(id, call, kernel).await?, None)),
        }
    }
}

fn fresh_workdir() -> TempDir {
    TempDir::new().expect("tempdir")
}

/// Build a Disk-mode kernel rooted at `store_root` (root id `kernel_state`) with the
/// noop + FakeStore bundles registered. The store is NOT wired yet — callers
/// wire it through the real `create_agent` verb when they want persistence.
fn kernel_at(store_root: &Path) -> Arc<Kernel> {
    let mut kernel = Kernel::with_storage(StorageMode::Disk {
        state_dir: store_root.to_path_buf().join(".fantastic"),
        work_dir: store_root.to_path_buf(),
    });
    let mut reg = BundleRegistry::new();
    reg.register("noop.tools", NoopBundle);
    reg.register("readme_bundle.tools", ReadmeBundle);
    reg.register(
        "file_bridge.tools",
        FakeStore {
            root: store_root.to_path_buf(),
        },
    );
    fantastic_kernel::test_support::register_root_loader(&mut reg);
    kernel.bundles = reg;
    let kernel = Arc::new(kernel);
    let root = Agent::new(
        AgentId::from("kernel_state"),
        Some("kernel_state.tools".to_string()),
        None,
        Map::new(),
        store_root.to_path_buf(),
        false,
    );
    fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
    kernel.set_root(Arc::clone(&root));
    kernel
}

/// Wire the FakeStore as a `file_bridge.tools` child of root rooted at
/// `store_root`, THROUGH the real `create_agent` verb (so `children` is
/// populated for `find_store` exactly as in production).
async fn wire_store(kernel: &Arc<Kernel>, store_root: &Path) {
    let _ = fantastic_kernel::test_support::send_settled(
        kernel,
        vec![
            Item::new(
                AgentId::from("kernel_state"),
                json!({
                    "type": "create_agent", "parent_id": "kernel",
                    "handler_module": "file_bridge.tools", "allow": ["."],
                    "id": "store",
                    "root": store_root.to_string_lossy(),
                }),
            ),
            Item::new(
                AgentId::from("kernel_state"),
                json!({"type": "update_agent", "id": "kernel_state", "store_id": "store"}),
            ),
        ],
    )
    .await
    .remove(0)
    .result;
}

#[tokio::test]
async fn persist_through_provider_writes_record() {
    let tmp = fresh_workdir();
    let store_root = tmp.path();
    let kernel = kernel_at(store_root);
    // THE ROOT BOOTS FIRST (registration order): its `boot` subscribes the
    // record writer, which is the only path a record reaches disk by now.
    fantastic_kernel::test_support::boot_root(&kernel).await;
    wire_store(&kernel, store_root).await;

    // Create a child of root through the real lifecycle — its record persists
    // THROUGH the discovered provider (no direct fs::write in the substrate).
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({
                "type": "create_agent", "parent_id": "kernel",
                "handler_module": "noop.tools",
                "id": "test_1",
                "display_name": "Testy",
                "port": 18181,
            }),
        )],
    )
    .await
    .remove(0)
    .result;

    // The flush barrier: every write dirty at call time has landed.
    kernel.flush_records().await;
    let rec =
        fantastic_kernel::persistence::read_record_at(&store_root.join("agents/test_1/agent.yaml"))
            .expect("read ok")
            .expect("file exists — persisted through the provider");
    assert_eq!(rec.id, "test_1");
    assert_eq!(rec.handler_module.as_deref(), Some("noop.tools"));
    assert_eq!(rec.parent_id.as_deref(), Some("kernel_state"));
    assert_eq!(rec.meta["port"], json!(18181));
    assert_eq!(rec.meta["display_name"], json!("Testy"));
    // The provider also persisted its OWN record through itself (self-persist).
    assert!(store_root.join("agents/store/agent.yaml").exists());
}

#[tokio::test]
async fn persist_with_no_provider_is_ram_noop() {
    let tmp = fresh_workdir();
    let store_root = tmp.path();
    let kernel = kernel_at(store_root); // NO store wired ⇒ find_store → None.

    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({
                "type": "create_agent", "parent_id": "kernel",
                "handler_module": "noop.tools",
                "id": "test_1",
            }),
        )],
    )
    .await
    .remove(0)
    .result;

    kernel.flush_records().await;
    // No provider ⇒ nothing written (RAM). NO FALLBACK to direct fs.
    assert!(
        !store_root.join("agents/test_1/agent.yaml").exists(),
        "no provider wired ⇒ record must stay in RAM (no direct-fs fallback)"
    );
    // But the agent IS live in RAM.
    assert!(kernel.exists("test_1"));
}

#[tokio::test]
async fn delete_removes_record_through_provider() {
    let tmp = fresh_workdir();
    let store_root = tmp.path();
    let kernel = kernel_at(store_root);
    // THE ROOT BOOTS FIRST (registration order): its `boot` subscribes the
    // record writer, which is the only path a record reaches disk by now.
    fantastic_kernel::test_support::boot_root(&kernel).await;
    wire_store(&kernel, store_root).await;
    let _ = fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(AgentId::from("kernel_state"), json!({"type": "create_agent", "parent_id": "kernel", "handler_module": "noop.tools", "id": "doomed"}))])
        .await.remove(0).result;
    kernel.flush_records().await;
    assert!(store_root.join("agents/doomed/agent.yaml").exists());
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "delete_agent", "id": "doomed"}),
        )],
    )
    .await
    .remove(0)
    .result;
    kernel.flush_records().await;
    // The provider's recursive delete removed the dir.
    assert!(
        !store_root.join("agents/doomed").exists(),
        "delete must remove the agent dir through the provider"
    );
}

/// Boot a workdir whose `.fantastic/` was staged by hand — the real hydration
/// path, with `noop.tools` installed.
fn boot_staged(workdir: &Path) -> Arc<Kernel> {
    let mut reg = BundleRegistry::new();
    reg.register("noop.tools", NoopBundle);
    fantastic_kernel::test_support::register_root_loader(&mut reg);
    fantastic_kernel::bootstrap::bootstrap(
        reg,
        fantastic_kernel::bootstrap::BootstrapOptions::one_shot(
            workdir.join(".fantastic"),
            workdir,
        ),
    )
    .expect("boot")
    .kernel
}

#[test]
fn boot_hydrates_registered_agents() {
    let tmp = fresh_workdir();
    let root = tmp.path().join(".fantastic");
    // Stage two children under root: agents/known + agents/known/agents/grandchild.
    let known_dir = root.join("agents/known");
    let grand_dir = known_dir.join("agents/grandchild");
    std::fs::create_dir_all(&grand_dir).unwrap();
    std::fs::write(
        known_dir.join("agent.yaml"),
        r#"{"id":"known","handler_module":"noop.tools","parent_id":"kernel_state"}"#,
    )
    .unwrap();
    std::fs::write(
        grand_dir.join("agent.yaml"),
        r#"{"id":"grandchild","handler_module":"noop.tools","parent_id":"known"}"#,
    )
    .unwrap();
    let kernel = boot_staged(tmp.path());
    assert!(kernel.exists("known"));
    assert!(kernel.exists("grandchild"));
    // Grandchild also wired into known's children map:
    let known = kernel.resolve_target("known").unwrap().clone();
    assert!(known.has_child(&AgentId::from("grandchild")));
}

#[test]
fn boot_weak_load_skips_unknown_handler_module_and_subtree() {
    // Plant a ghost agent whose handler_module isn't registered, AND
    // a real child underneath it. Both must be skipped; neither should
    // appear in kernel.agents. The on-disk records stay untouched.
    let tmp = fresh_workdir();
    let root = tmp.path().join(".fantastic");
    let ghost_dir = root.join("agents/ghost_1");
    let ghost_child = ghost_dir.join("agents/ghost_child");
    std::fs::create_dir_all(&ghost_child).unwrap();
    std::fs::write(
        ghost_dir.join("agent.yaml"),
        r#"{"id":"ghost_1","handler_module":"unknown.tools","parent_id":"kernel_state"}"#,
    )
    .unwrap();
    std::fs::write(
        ghost_child.join("agent.yaml"),
        r#"{"id":"ghost_child","handler_module":"noop.tools","parent_id":"ghost_1"}"#,
    )
    .unwrap();
    // And a sibling with a recognized handler — must STILL load.
    let real_dir = root.join("agents/real_1");
    std::fs::create_dir_all(&real_dir).unwrap();
    std::fs::write(
        real_dir.join("agent.yaml"),
        r#"{"id":"real_1","handler_module":"noop.tools","parent_id":"kernel_state"}"#,
    )
    .unwrap();

    let kernel = boot_staged(tmp.path());
    // Only `real_1` loaded; ghost branch skipped wholesale.
    assert!(kernel.exists("real_1"));
    assert!(!kernel.exists("ghost_1"));
    assert!(!kernel.exists("ghost_child"));

    // On-disk records survived untouched (Reboot under a runtime with
    // unknown.tools and ghost_1 rehydrates intact).
    assert!(ghost_dir.join("agent.yaml").exists());
    assert!(ghost_child.join("agent.yaml").exists());
}

/// #1323: a start that skips an agent names in the log every agent that goes with it.
/// (The log is stderr, so the start runs in a process of its own.)
#[test]
fn the_log_names_every_agent_skipped_under_an_unknown_bundle() {
    const STAGED: &str = "STAGED_WORKDIR";
    if let Some(dir) = std::env::var_os(STAGED) {
        boot_staged(Path::new(&dir));
        return;
    }
    let tmp = fresh_workdir();
    let root = tmp.path().join(".fantastic");
    for (dir, text) in [
        ("agents/old", "id: old\nhandler_module: unknown.tools\n"),
        (
            "agents/old/agents/lead",
            "id: lead\nhandler_module: noop.tools\n",
        ),
        (
            "agents/old/agents/lead/agents/helper",
            "id: helper\nhandler_module: noop.tools\n",
        ),
    ] {
        std::fs::create_dir_all(root.join(dir)).unwrap();
        std::fs::write(root.join(dir).join("agent.yaml"), text).unwrap();
    }
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "the_log_names_every_agent_skipped_under_an_unknown_bundle",
            "--nocapture",
        ])
        .env(STAGED, tmp.path())
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{log}");
    assert!(
        log.contains("skipping agent old: bundle unknown.tools not installed"),
        "{log}"
    );
    for id in ["lead", "helper"] {
        assert!(log.contains(&format!("skipping agent {id}:")), "{log}");
    }
}

#[test]
fn boot_tolerates_a_corrupt_child_record() {
    let tmp = fresh_workdir();
    let bad = tmp.path().join(".fantastic/agents/broken");
    std::fs::create_dir_all(&bad).unwrap();
    std::fs::write(bad.join("agent.yaml"), "{NOT_JSON").unwrap();
    let kernel = boot_staged(tmp.path());
    assert!(!kernel.exists("broken"));
    assert_eq!(kernel.agent_ids().len(), 1, "only the root");
}

/// Create `id` under `parent` through the real lifecycle.
async fn create_noop(kernel: &Arc<Kernel>, parent: &str, id: &str) {
    let made = fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "create_agent", "parent_id": parent,
                   "handler_module": "noop.tools", "id": id}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(made["id"], json!(id), "{made}");
}

/// `id`'s children, as the tree holds them.
fn kids(kernel: &Kernel, id: &str) -> Vec<String> {
    kernel
        .resolve_target(id)
        .expect("agent")
        .child_ids()
        .into_iter()
        .map(|c| c.0)
        .collect()
}

/// THE ORDER SURVIVES A RESTART: the loader keeps the order children were created
/// in (its `children.yaml`, in each parent's dir), and the boot rehydrates them in
/// that order — not in name order — at every level.
#[tokio::test]
async fn after_a_restart_the_children_come_back_in_the_order_they_were_created() {
    let tmp = fresh_workdir();
    let state = tmp.path().join(".fantastic");
    let kernel = kernel_at(&state);
    fantastic_kernel::test_support::boot_root(&kernel).await;
    wire_store(&kernel, &state).await;
    for id in ["zeta", "alpha", "mid"] {
        create_noop(&kernel, "kernel", id).await;
    }
    for id in ["z2", "a2", "m2"] {
        create_noop(&kernel, "zeta", id).await;
    }
    kernel.flush_records().await;
    assert_eq!(kids(&kernel, "zeta"), ["z2", "a2", "m2"]);

    // the restart: a fresh kernel over what is on disk (the store is not
    // installed there, so it does not load)
    let back = boot_staged(tmp.path());
    assert_eq!(kids(&back, "kernel_state"), ["zeta", "alpha", "mid"]);
    assert_eq!(kids(&back, "zeta"), ["z2", "a2", "m2"]);
}

/// A deleted child leaves its parent's order, and a create — the same id made
/// again included — goes last.
#[tokio::test]
async fn a_deleted_child_leaves_the_order_and_a_create_goes_last() {
    let tmp = fresh_workdir();
    let state = tmp.path().join(".fantastic");
    let kernel = kernel_at(&state);
    fantastic_kernel::test_support::boot_root(&kernel).await;
    wire_store(&kernel, &state).await;
    for id in ["x", "y", "w"] {
        create_noop(&kernel, "kernel", id).await;
    }
    kernel.flush_records().await;
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "delete_agent", "id": "x"}),
        )],
    )
    .await;
    kernel.flush_records().await;
    let order = |p: &Path| {
        fantastic_kernel::persistence::parse_order(
            &std::fs::read_to_string(p.join(fantastic_kernel::persistence::ORDER_FILE))
                .unwrap_or_default(),
        )
    };
    assert_eq!(order(&state), ["store", "y", "w"]);
    create_noop(&kernel, "kernel", "x").await;
    kernel.flush_records().await;
    assert_eq!(order(&state), ["store", "y", "w", "x"]);
    let back = boot_staged(tmp.path());
    assert_eq!(kids(&back, "kernel_state"), ["y", "w", "x"]);
}

/// A TREE WITH NO ORDER FILE (written before the loader kept the order): a create
/// goes last, behind the children already there, not ahead of them.
#[tokio::test]
async fn a_create_in_a_tree_with_no_order_file_goes_behind_the_children_there() {
    let tmp = fresh_workdir();
    let state = tmp.path().join(".fantastic");
    let kernel = kernel_at(&state);
    fantastic_kernel::test_support::boot_root(&kernel).await;
    wire_store(&kernel, &state).await;
    for id in ["zeta", "alpha"] {
        create_noop(&kernel, "kernel", id).await;
    }
    kernel.flush_records().await;
    std::fs::remove_file(state.join(fantastic_kernel::persistence::ORDER_FILE)).unwrap();
    create_noop(&kernel, "kernel", "mid").await;
    kernel.flush_records().await;
    let back = boot_staged(tmp.path());
    assert_eq!(kids(&back, "kernel_state"), ["zeta", "alpha", "mid"]);
}

/// A dir's order file is read first; a child it does not name (a record staged by
/// hand) follows, in name order, and an id it names with no record is nothing.
#[test]
fn the_walk_reads_the_order_then_the_rest_by_name() {
    let tmp = fresh_workdir();
    let state = tmp.path().join(".fantastic");
    for id in ["b", "a", "d", "c"] {
        let dir = state.join("agents").join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("agent.yaml"),
            format!("id: {id}\nhandler_module: noop.tools\n"),
        )
        .unwrap();
    }
    std::fs::write(
        state.join(fantastic_kernel::persistence::ORDER_FILE),
        "- c\n- gone\n- a\n",
    )
    .unwrap();
    let kernel = boot_staged(tmp.path());
    assert_eq!(kids(&kernel, "kernel_state"), ["c", "a", "b", "d"]);
}

/// The record writer's DIRTY SET SURVIVES a no-store flush.
/// It returns BEFORE clearing the queues when nothing is wired, so everything
/// created before a store exists lands the moment one does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn records_created_before_the_store_persist_once_it_is_wired() {
    let tmp = fresh_workdir();
    let store_root = tmp.path();
    let kernel = kernel_at(store_root);
    fantastic_kernel::test_support::boot_root(&kernel).await;

    // NO store yet: the record is queued, not written, and NOT dropped.
    let _ = fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(AgentId::from("kernel_state"), json!({"type":"create_agent","parent_id":"kernel","handler_module":"noop.tools","id":"early"}))])
        .await.remove(0).result;
    kernel.flush_records().await;
    assert!(!store_root.join("agents/early/agent.yaml").exists());

    // Wire one — the queued record drains on the flush barrier.
    wire_store(&kernel, store_root).await;
    kernel.flush_records().await;
    assert!(
        store_root.join("agents/early/agent.yaml").exists(),
        "the dirty set must survive a no-store flush"
    );
}

/// The JSON bytes — 2-space indent, NO trailing
/// newline, non-ASCII escaped as lowercase `\uXXXX` (surrogate pairs above the
/// BMP), never raw UTF-8.
#[tokio::test]
async fn persisted_record_bytes_are_a_block_yaml_mapping() {
    let tmp = fresh_workdir();
    let store_root = tmp.path();
    let kernel = kernel_at(store_root);
    fantastic_kernel::test_support::boot_root(&kernel).await;
    wire_store(&kernel, store_root).await;

    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({
                "type": "create_agent", "parent_id": "kernel",
                "handler_module": "noop.tools", "id": "readings",
                "note": "Sensor readings \u{2014} one integer per file. \u{1F600}",
            }),
        )],
    )
    .await
    .remove(0)
    .result;
    kernel.flush_records().await;

    let bytes = std::fs::read(store_root.join("agents/readings/agent.yaml")).expect("on disk");
    let text = String::from_utf8(bytes).expect("utf-8");
    // The record as YAML: block mapping, record key order,
    // BMP text verbatim (`allow_unicode`), non-BMP escaped in a double-quoted
    // scalar, a final newline.
    assert!(text.starts_with("id: readings\n"), "{text}");
    assert!(text.ends_with('\n'), "{text:?}");
    assert!(
        text.contains("\nnote: \"Sensor readings \u{2014} one integer per file. \\U0001F600\"\n"),
        "em dash verbatim, emoji as \\U0001F600: {text}"
    );
}

/// The merged bytes land at a `<af>.tmp.<8 hex>` sibling first, then a
/// `rename` onto `agent.yaml` — never a direct truncating write onto the live
/// name (a crash mid-write must never leave a torn or half-written record).
#[tokio::test]
async fn a_record_commits_via_tmp_and_rename() {
    let tmp = fresh_workdir();
    let store_root = tmp.path();
    let kernel = kernel_at(store_root);
    fantastic_kernel::test_support::boot_root(&kernel).await;
    wire_store(&kernel, store_root).await;

    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({
                "type": "create_agent", "parent_id": "kernel",
                "handler_module": "noop.tools", "id": "committed",
            }),
        )],
    )
    .await
    .remove(0)
    .result;
    kernel.flush_records().await;

    let dir = store_root.join("agents/committed");
    assert!(dir.join("agent.yaml").exists(), "the final name exists");
    let tmp_debris: Vec<_> = std::fs::read_dir(&dir)
        .expect("dir")
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
        .collect();
    assert!(
        tmp_debris.is_empty(),
        "no tmp sibling survives a successful commit: {tmp_debris:?}"
    );
}

/// A record write that fails, at the write or at the rename, leaves no staging file
/// behind: each try takes a new name, so they would pile up (#1325).
#[tokio::test]
async fn a_failed_record_write_leaves_no_tmp_file() {
    let tmp = fresh_workdir();
    let store_root = tmp.path();
    let kernel = kernel_at(store_root);
    fantastic_kernel::test_support::boot_root(&kernel).await;
    wire_store(&kernel, store_root).await;
    kernel.flush_records().await;
    std::fs::write(store_root.join(NO_SPACE), "").unwrap();
    // a folder where the second record goes: its write lands, its rename cannot
    std::fs::create_dir_all(store_root.join("agents/blocked/agent.yaml/x")).unwrap();
    for id in ["full", "blocked"] {
        let made = fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(
                AgentId::from("kernel_state"),
                json!({"type": "create_agent", "parent_id": "kernel",
                       "handler_module": "noop.tools", "id": id}),
            )],
        )
        .await
        .remove(0)
        .result;
        assert_eq!(made["id"], id, "{made}");
        kernel.flush_records().await;
        let _ = std::fs::remove_file(store_root.join(NO_SPACE));
    }
    assert!(
        fantastic_kernel::persistence::persist_error(&kernel).is_some(),
        "a write failed"
    );
    let mut left = Vec::new();
    let mut dirs = vec![store_root.to_path_buf()];
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            if e.path().is_dir() {
                dirs.push(e.path());
            } else if e.file_name().to_string_lossy().contains(".tmp.") {
                left.push(e.path());
            }
        }
    }
    assert!(left.is_empty(), "staging files left: {left:?}");
}

/// A provider whose `read_stream` pages like the real one: it answers at most
/// `cap` bytes from the requested `offset`, with `eof` and `next_offset` in the
/// reply (`file_bridge`'s cap is 65536 bytes; this test uses a tiny one so the
/// fixture stays small). Records every read so a test can assert the merge paged.
struct PagingStore {
    root: PathBuf,
    cap: usize,
    read_stream_paths: std::sync::Mutex<Vec<String>>,
}

#[async_trait]
impl Handler for PagingStore {
    type Call = fantastic_kernel::test_support::declared_fixtures::store_verbs::Call;
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn name(&self) -> &str {
        "file_bridge"
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        fantastic_kernel::test_support::declared_fixtures::store_verbs::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    async fn handle(
        &self,
        _id: &AgentId,
        call: Self::Call,
        _kernel: &Arc<Kernel>,
    ) -> Result<Reply, Box<dyn std::error::Error + Send + Sync>> {
        let payload = &call.payload();
        let verb = payload.get("type").and_then(Value::as_str).unwrap_or("");
        if verb == "rename" {
            let old_path = payload
                .get("old_path")
                .and_then(Value::as_str)
                .unwrap_or("");
            let new_path = payload
                .get("new_path")
                .and_then(Value::as_str)
                .unwrap_or("");
            let old = self.root.join(old_path);
            let new = self.root.join(new_path);
            if let Some(parent) = new.parent() {
                std::fs::create_dir_all(parent).ok();
            }
            let _ = std::fs::rename(&old, &new);
            return Ok(Some(json!({"renamed": true})));
        }
        Ok(Some(
            json!({"error": format!("PagingStore: text verb {verb:?}")}),
        ))
    }
    async fn handle_binary(
        &self,
        id: &AgentId,
        call: Self::Call,
        body: Option<fantastic_kernel::Blob>,
        kernel: &Arc<Kernel>,
    ) -> Result<(Reply, Option<fantastic_kernel::Blob>), Box<dyn std::error::Error + Send + Sync>>
    {
        let header = call.payload();
        let blob: Vec<u8> = body.map(|b| b.bytes.to_vec()).unwrap_or_default();
        let verb = header.get("type").and_then(Value::as_str).unwrap_or("");
        let path = header.get("path").and_then(Value::as_str).unwrap_or("");
        let target = self.root.join(path);
        match verb {
            "read_stream" => {
                self.read_stream_paths
                    .lock()
                    .expect("lock")
                    .push(path.to_string());
                match std::fs::read(&target) {
                    Ok(bytes) => {
                        let offset = (header.get("offset").and_then(Value::as_u64).unwrap_or(0)
                            as usize)
                            .min(bytes.len());
                        let n = (bytes.len() - offset).min(self.cap);
                        Ok((
                            Some(json!({
                                "size": n,
                                "eof": offset + n >= bytes.len(),
                                "next_offset": offset + n,
                            })),
                            Some(fantastic_kernel::Blob::key(
                                "bytes",
                                bytes[offset..offset + n].to_vec(),
                            )),
                        ))
                    }
                    Err(_) => Ok((Some(json!({"error": "not found"})), None)),
                }
            }
            "write_stream" => {
                if let Some(parent) = target.parent() {
                    std::fs::create_dir_all(parent).ok();
                }
                std::fs::write(&target, &blob).ok();
                Ok((Some(json!({"written": blob.len()})), None))
            }
            // every other verb is the JSON half — the kernel dispatches
            // EVERY call here
            _ => Ok((self.handle(id, call, kernel).await?, None)),
        }
    }
}

/// The merge read pages: a record bigger than the provider's chunk
/// is read to EOF, so a key past the first chunk survives the write.
#[tokio::test]
async fn store_sink_merge_keeps_unknown_keys_past_one_chunk() {
    let tmp = fresh_workdir();
    let store_root = tmp.path();
    let mut kernel = Kernel::with_storage(StorageMode::Disk {
        state_dir: store_root.to_path_buf().join(".fantastic"),
        work_dir: store_root.to_path_buf(),
    });
    let mut reg = BundleRegistry::new();
    reg.register("noop.tools", NoopBundle);
    let store = Arc::new(PagingStore {
        root: store_root.to_path_buf(),
        cap: 40,
        read_stream_paths: std::sync::Mutex::new(Vec::new()),
    });
    // `BundleRegistry::register` takes ownership, so keep a second Arc to read
    // the call counter back after the send.
    reg.register("file_bridge.tools", ArcBundle(Arc::clone(&store)));
    fantastic_kernel::test_support::register_root_loader(&mut reg);
    kernel.bundles = reg;
    let kernel = Arc::new(kernel);
    let root = Agent::new(
        AgentId::from("kernel_state"),
        Some("kernel_state.tools".to_string()),
        None,
        Map::new(),
        store_root.to_path_buf(),
        false,
    );
    fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
    kernel.set_root(Arc::clone(&root));
    fantastic_kernel::test_support::boot_root(&kernel).await;
    wire_store(&kernel, store_root).await;

    // Existing on-disk record with a sidecar key that sits PAST the 40-byte
    // cap — the merge must page to it and keep it.
    let dir = store_root.join("agents/big");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("agent.yaml"),
        format!(
            "{{\n  \"id\": \"big\",\n  \"handler_module\": \"noop.tools\",\n  \"padding\": \"{}\",\n  \"sidecar_beyond_the_cap\": true\n}}",
            "x".repeat(64)
        ),
    )
    .unwrap();

    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({
                "type": "create_agent", "parent_id": "kernel",
                "handler_module": "noop.tools", "id": "big",
                "display_name": "Big",
            }),
        )],
    )
    .await
    .remove(0)
    .result;
    kernel.flush_records().await; // a barrier: every dirty write has landed

    let text = std::fs::read_to_string(dir.join("agent.yaml")).expect("on disk");
    assert!(
        text.contains("sidecar_beyond_the_cap") && text.contains(&"x".repeat(64)),
        "a key past the first chunk must survive the merge: {text}"
    );
    assert!(
        text.contains("Big"),
        "the new display_name is written: {text}"
    );
    let reads_of_big = store
        .read_stream_paths
        .lock()
        .expect("lock")
        .iter()
        .filter(|p| p.as_str() == "agents/big/agent.yaml")
        .count();
    assert!(
        reads_of_big > 1,
        "the merge pages: more than one read_stream call for this record, got {reads_of_big}"
    );
}

/// Wraps an `Arc<PagingStore>` so the same instance can be registered
/// (the registry needs an owned `Bundle`) while the test keeps its own `Arc`
/// to read `read_stream_paths` back afterward.
struct ArcBundle(Arc<PagingStore>);

#[async_trait]
impl Handler for ArcBundle {
    type Call = fantastic_kernel::test_support::declared_fixtures::store_verbs::Call;
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn name(&self) -> &str {
        self.0.name()
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        fantastic_kernel::test_support::declared_fixtures::store_verbs::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    async fn handle(
        &self,
        id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<Reply, Box<dyn std::error::Error + Send + Sync>> {
        self.0.handle(id, call, kernel).await
    }
    async fn handle_binary(
        &self,
        id: &AgentId,
        call: Self::Call,
        body: Option<fantastic_kernel::Blob>,
        kernel: &Arc<Kernel>,
    ) -> Result<(Reply, Option<fantastic_kernel::Blob>), Box<dyn std::error::Error + Send + Sync>>
    {
        self.0.handle_binary(id, call, body, kernel).await
    }
}

/// A record write through the store lands the record, on create and on every
/// later write.
#[tokio::test]
async fn a_record_write_lands_the_record() {
    let tmp = fresh_workdir();
    let store_root = tmp.path();
    let kernel = kernel_at(store_root);
    fantastic_kernel::test_support::boot_root(&kernel).await;
    wire_store(&kernel, store_root).await;
    for payload in [
        json!({
            "type": "create_agent", "parent_id": "kernel",
            "handler_module": "readme_bundle.tools", "id": "documented",
        }),
        json!({"type": "update_agent", "id": "documented", "display_name": "Documented"}),
    ] {
        let _ = fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(AgentId::from("kernel_state"), payload)],
        )
        .await;
        kernel.flush_records().await;
        let dir = store_root.join("agents/documented");
        assert!(dir.join("agent.yaml").exists());
    }
}

/// Every payload the persistence provider `store` was handed — what its traffic
/// events carry (a raw body's slot `null` in place). The store IO is kernel
/// bookkeeping, so it writes no call rows; the fanout still announces it.
fn store_payloads(kernel: &Arc<Kernel>) -> Arc<std::sync::Mutex<Vec<Value>>> {
    let seen: Arc<std::sync::Mutex<Vec<Value>>> = Arc::default();
    let sink = Arc::clone(&seen);
    kernel.add_state_subscriber(Arc::new(move |ev: &Value, _body| {
        if ev["agent_id"] == "store" && ev["kind"] == "send" {
            sink.lock().unwrap().push(ev["payload"].clone());
        }
    }));
    seen
}

/// The `kernel_state` store calls are TEXT-channel dicts: a read is
/// `{type: read_stream, path, offset}` with no `bytes` key, a write
/// `{type: write_stream, path, bytes, truncate}` — the chunk at `bytes` IN PLACE.
/// Never a binary item, which would give a read a `bytes` key and move a
/// write's `bytes` last.
#[tokio::test]
async fn store_calls_are_text_channel_dicts() {
    let tmp = fresh_workdir();
    let store_root = tmp.path();
    let kernel = kernel_at(store_root);
    fantastic_kernel::test_support::boot_root(&kernel).await;
    wire_store(&kernel, store_root).await;
    let seen = store_payloads(&kernel);
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "create_agent", "parent_id": "kernel",
                   "handler_module": "noop.tools", "id": "shaped"}),
        )],
    )
    .await;
    kernel.flush_records().await; // a barrier: every dirty write has landed
    let store_calls: Vec<Value> = seen.lock().unwrap().clone();
    let keys = |p: &Value| -> Vec<String> { p.as_object().unwrap().keys().cloned().collect() };
    let read = store_calls
        .iter()
        .find(|p| p["type"] == "read_stream" && p["path"] == "agents/shaped/agent.yaml")
        .expect("the merge read is a call");
    assert_eq!(keys(read), ["type", "path", "offset"], "{read}");
    let write = store_calls
        .iter()
        .find(|p| {
            p["type"] == "write_stream"
                && p["path"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("agents/shaped/agent.yaml.tmp."))
        })
        .expect("the record write is a call");
    assert_eq!(
        keys(write),
        ["type", "path", "bytes", "truncate"],
        "{write}"
    );
    assert!(write["bytes"].is_null(), "{write}");
}

/// A store that answers every stream verb with a refusal — a sealed or
/// unexposed provider.
struct RefusingStore;

#[async_trait]
impl Handler for RefusingStore {
    type Call = fantastic_kernel::test_support::declared_fixtures::store_verbs::Call;
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn name(&self) -> &str {
        "file_bridge"
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        fantastic_kernel::test_support::declared_fixtures::store_verbs::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    async fn handle(
        &self,
        _id: &AgentId,
        _call: Self::Call,
        _kernel: &Arc<Kernel>,
    ) -> Result<Reply, Box<dyn std::error::Error + Send + Sync>> {
        Ok(Some(json!({"error": "sealed", "reason": "unauthorized"})))
    }
}

/// A refused record write is attempted through the store.
#[tokio::test]
async fn a_refused_record_write_was_attempted() {
    let tmp = fresh_workdir();
    let store_root = tmp.path();
    let mut kernel = Kernel::with_storage(StorageMode::Disk {
        state_dir: store_root.to_path_buf().join(".fantastic"),
        work_dir: store_root.to_path_buf(),
    });
    let mut reg = BundleRegistry::new();
    reg.register("readme_bundle.tools", ReadmeBundle);
    reg.register("file_bridge.tools", RefusingStore);
    fantastic_kernel::test_support::register_root_loader(&mut reg);
    kernel.bundles = reg;
    let kernel = Arc::new(kernel);
    let root = Agent::new(
        AgentId::from("kernel_state"),
        Some("kernel_state.tools".to_string()),
        None,
        Map::new(),
        store_root.to_path_buf(),
        false,
    );
    fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
    kernel.set_root(Arc::clone(&root));
    fantastic_kernel::test_support::boot_root(&kernel).await;
    wire_store(&kernel, store_root).await;
    let seen = store_payloads(&kernel);
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "create_agent", "parent_id": "kernel",
                   "handler_module": "readme_bundle.tools", "id": "doc"}),
        )],
    )
    .await;
    kernel.flush_records().await;
    let paths: Vec<String> = seen
        .lock()
        .unwrap()
        .iter()
        .filter_map(|p| p["path"].as_str().map(str::to_string))
        .collect();
    assert!(
        paths
            .iter()
            .any(|p| p.starts_with("agents/doc/agent.yaml.tmp.")),
        "the record write was attempted: {paths:?}"
    );
}

/// Boot `daemon(state, work)` with the fake store rooted at `state`, wire a
/// store whose record says `store_root`, and create the child `kid`.
async fn persist_kid_with_store_root(state: &Path, work: &Path, store_root: &str) {
    let mut reg = BundleRegistry::new();
    reg.register("noop.tools", NoopBundle);
    reg.register(
        "file_bridge.tools",
        FakeStore {
            root: state.to_path_buf(),
        },
    );
    fantastic_kernel::test_support::register_root_loader(&mut reg);
    let booted = fantastic_kernel::bootstrap::bootstrap(
        reg,
        fantastic_kernel::bootstrap::BootstrapOptions::daemon(state, work),
    )
    .expect("boot");
    let kernel = booted.kernel;
    fantastic_kernel::test_support::boot_root(&kernel).await;
    let made = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![
            Item::new(
                AgentId::from("kernel_state"),
                json!({
                    "type": "create_agent", "parent_id": "kernel",
                    "handler_module": "file_bridge.tools", "allow": ["."],
                    "id": "store", "root": store_root,
                }),
            ),
            Item::new(
                AgentId::from("kernel_state"),
                json!({"type": "update_agent", "id": "kernel_state", "store_id": "store"}),
            ),
        ],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(made["id"], "store", "{made}");
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "create_agent", "parent_id": "kernel",
                   "handler_module": "noop.tools", "id": "kid"}),
        )],
    )
    .await;
    kernel.flush_records().await;
    fantastic_kernel::bootstrap::shutdown(state).unwrap();
}

#[tokio::test]
async fn a_store_at_state_persists_into_a_state_folder_far_from_work() {
    let tmp = fresh_workdir();
    let state = tmp.path().join("far/s");
    let work = tmp.path().join("w");
    std::fs::create_dir_all(&work).unwrap();
    persist_kid_with_store_root(&state, &work, "@state").await;
    assert!(state.join("agents/kid/agent.yaml").exists());
    assert!(!work.join(".fantastic").exists());
}

#[tokio::test]
async fn a_relative_store_root_is_under_the_work_folder() {
    let tmp = fresh_workdir();
    let work = tmp.path().join("w");
    let state = work.join(".fantastic");
    std::fs::create_dir_all(&work).unwrap();
    persist_kid_with_store_root(&state, &work, ".fantastic").await;
    assert!(state.join("agents/kid/agent.yaml").exists());
}

#[tokio::test]
async fn a_state_folder_with_dotdot_still_finds_its_store() {
    let tmp = fresh_workdir();
    let work = tmp.path().join("w");
    std::fs::create_dir_all(&work).unwrap();
    // The folder as `--statedir ../x/.fantastic` leaves it: absolute, `..` kept.
    let state = work.join("../x/.fantastic");
    persist_kid_with_store_root(&state, &work, "@state").await;
    assert!(tmp
        .path()
        .join("x/.fantastic/agents/kid/agent.yaml")
        .exists());
}

#[test]
fn an_agents_place_in_a_store_is_its_path_below_the_stores_root_and_whole_outside_it() {
    use fantastic_kernel::persistence::store_reldir;
    let root = Path::new("/w/.fantastic");
    assert_eq!(store_reldir(root, root), "");
    assert_eq!(
        store_reldir(root, &root.join("agents").join("a")),
        "agents/a"
    );
    // not below it: kept whole, so a store refuses it instead of writing it under its root
    assert_eq!(
        store_reldir(root, Path::new("/w/other/agents/a")),
        "/w/other/agents/a"
    );
}
