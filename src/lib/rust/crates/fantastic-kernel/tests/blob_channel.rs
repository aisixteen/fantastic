//! #10 — the BLOB CHANNEL, through the REAL persistence path.
//!
//! The unit tests in `persistence/blob/tests.rs` prove the name and owner
//! guards in isolation. This one proves the part that only breaks when the
//! pieces are joined: a consumer that names ONLY itself and a filename, and a
//! sidecar that lands where the loader decided — beside the agent's own record.
//!
//! Uses `FakeStore` (the same stand-in `persistence_roundtrip` uses — the real
//! `fantastic-file` bundle cannot be a dev-dep here without a cycle).

use async_trait::async_trait;
use fantastic_kernel::test_support::symlink;
use fantastic_kernel::{
    Agent, AgentId, BundleRegistry, Handler, Item, Kernel, Reply, Status, StorageMode,
};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tempfile::TempDir;

struct CountingBundle;

fantastic_kernel::stand_in_verbs!(countingbundle_verbs { BoomV "boom" {  }, BootV "boot" {  }, ShutdownV "shutdown" {  }, WorkV "work" {  } });
#[async_trait]
impl Handler for CountingBundle {
    type Call = countingbundle_verbs::Call;
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn name(&self) -> &str {
        "counting"
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        countingbundle_verbs::VERBS
    }
    fn dynamic_verbs(&self, agent: &fantastic_kernel::Agent) -> Vec<fantastic_kernel::DynVerb> {
        countingbundle_verbs::dynamic_verbs(agent)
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
        match payload.get("type").and_then(Value::as_str).unwrap_or("") {
            "boot" | "shutdown" => Ok(None),
            "work" => Ok(Some(json!({ "ok": true }))),
            "boom" => Ok(Some(json!({"error": "always fails"}))),
            other => Ok(Some(json!({ "error": format!("unknown verb {other:?}") }))),
        }
    }
}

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
    fn dynamic_verbs(&self, agent: &fantastic_kernel::Agent) -> Vec<fantastic_kernel::DynVerb> {
        fantastic_kernel::test_support::declared_fixtures::store_verbs::dynamic_verbs(agent)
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
        Ok(Some(json!({"ok": true, "verb": payload.get("type")})))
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
        let blob: Vec<u8> = body.map(|b| b.bytes).unwrap_or_default();
        let path = header.get("path").and_then(Value::as_str).unwrap_or("");
        let target = self.root.join(path);
        match header.get("type").and_then(Value::as_str).unwrap_or("") {
            "write_stream" => {
                if let Some(p) = target.parent() {
                    std::fs::create_dir_all(p).ok();
                }
                std::fs::write(&target, &blob).ok();
                Ok((Some(json!({"written": blob.len()})), None))
            }
            "read_stream" => match std::fs::read(&target) {
                // One whole file, `eof: true` — the pump stops on the first pass.
                Ok(b) => Ok((
                    Some(json!({"path": path, "eof": true, "size": b.len()})),
                    Some(fantastic_kernel::Blob::key("bytes", b)),
                )),
                Err(_) => Ok((
                    Some(json!({"error": format!("no such path {path:?}")})),
                    None,
                )),
            },
            // every other verb is the JSON half — the kernel dispatches
            // EVERY call here
            _ => Ok((self.handle(id, call, kernel).await?, None)),
        }
    }
}

fn kernel_at(store_root: &Path) -> Arc<Kernel> {
    let mut kernel = Kernel::with_storage(StorageMode::Disk {
        state_dir: store_root.to_path_buf().join(".fantastic"),
        work_dir: store_root.to_path_buf(),
    });
    let mut reg = BundleRegistry::new();
    reg.register("counting.tools", CountingBundle);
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

/// Wire the store + a counting agent, exactly as an operator would.
async fn wire(kernel: &Arc<Kernel>, store_root: &Path, desk: &str) {
    let _ = fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(
            AgentId::from("kernel"),
            json!({
                "type": "create_agent", "parent_id": "kernel",
                "handler_module": "file_bridge.tools", "allow": ["."],
                "id": "store",
                "root": store_root.to_string_lossy(),
            }),
        )],
    )
    .await;
    let _ = fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(
            AgentId::from("kernel"),
            json!({
                "type": "create_agent", "parent_id": "kernel",
                "handler_module": "counting.tools", "id": desk,
            }),
        )],
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sidecar_round_trips_and_lands_beside_the_record() {
    const DESK: &str = "desk_blob";
    let tmp = TempDir::new().unwrap();
    let store = tmp.path().join(".fantastic");

    let kernel = kernel_at(&store);
    wire(&kernel, &store, DESK).await;

    let w = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel"),
            json!({
                "type": "persist_blob", "agent_id": DESK,
                "name": "state.yaml", "content": "k: v\n",
            }),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(w["ok"], true, "{w}");

    // The CONSUMER never computed this path — the loader did.
    let on_disk = store.join("agents").join(DESK).join("state.yaml");
    assert!(on_disk.exists(), "sidecar not at {on_disk:?}");
    assert_eq!(std::fs::read_to_string(&on_disk).unwrap(), "k: v\n");

    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel"),
            json!({"type": "load_blob", "agent_id": DESK, "name": "state.yaml"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["content"], "k: v\n");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_never_written_sidecar_reads_empty_not_error() {
    const DESK: &str = "desk_blob_absent";
    let tmp = TempDir::new().unwrap();
    let store = tmp.path().join(".fantastic");
    let kernel = kernel_at(&store);
    wire(&kernel, &store, DESK).await;

    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel"),
            json!({"type": "load_blob", "agent_id": DESK, "name": "nothing.yaml"}),
        )],
    )
    .await
    .remove(0)
    .result;
    // "nothing saved yet" is the normal FIRST state, not a failure.
    assert!(r["content"].is_null(), "{r}");
    assert!(r.get("error").is_none(), "{r}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_cannot_write_another_agents_namespace() {
    // THE CONFUSED DEPUTY. `agent_id` arrives in the PAYLOAD, so without the
    // owner guard any agent granted `persist_blob` could forge another agent's
    // memory, and the victim would read the forged content back as its own.
    const DESK: &str = "desk_blob_guard";
    let tmp = TempDir::new().unwrap();
    let store = tmp.path().join(".fantastic");
    let kernel = kernel_at(&store);
    wire(&kernel, &store, DESK).await;

    let forged = fantastic_kernel::test_support::as_agent(AgentId::from("attacker"), async {
        fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(
                AgentId::from("kernel"),
                json!({
                    "type": "persist_blob", "agent_id": DESK,
                    "name": "state.yaml", "content": "owned: true\n",
                }),
            )],
        )
        .await
        .remove(0)
        .result
    })
    .await;

    assert_eq!(
        forged,
        fantastic_kernel::unknown_agent("kernel"),
        "{forged}"
    );
    assert!(
        !store.join("agents").join(DESK).join("state.yaml").exists(),
        "the forged sidecar was written"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_walk_that_escapes_the_root_raises_the_blob_verb() {
    // Outcome parity. A namespace that is not live is placed by walking
    // the loader's persisted tree; python's walk (`_blob_reldir` → `_resolve_path`
    // → `_disk_parents` → `_walk`) has no `try`, so an entry linked outside the
    // root RAISES and the verb settles `failed` — not a `completed` reply.
    let tmp = TempDir::new().unwrap();
    let store = tmp.path().join(".fantastic");
    let kernel = kernel_at(&store);
    wire(&kernel, &store, "desk_blob_escape").await;
    std::fs::create_dir_all(tmp.path().join("outside")).unwrap();
    std::fs::write(tmp.path().join("outside/agent.yaml"), "id: probe_out\n").unwrap();
    std::fs::create_dir_all(store.join("agents")).unwrap();
    symlink(tmp.path().join("outside"), store.join("agents/evil")).unwrap();

    for payload in [
        json!({"type": "persist_blob", "agent_id": "ghost", "name": "s.yaml", "content": "x"}),
        json!({"type": "load_blob", "agent_id": "ghost", "name": "s.yaml"}),
    ] {
        let out = fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(AgentId::from("kernel"), payload)],
        )
        .await
        .remove(0);
        assert_eq!(out.status, Status::Failed, "{}", out.result);
        assert_eq!(
            out.result,
            json!({
                "error": "ValueError: fs: path 'agents/evil/agent.yaml' escapes root",
                "raised": true,
            }),
        );
    }
    assert!(!tmp.path().join("outside/s.yaml").exists());
}
