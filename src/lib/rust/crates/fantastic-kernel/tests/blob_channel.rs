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
        let blob: Vec<u8> = body.map(|b| b.bytes.to_vec()).unwrap_or_default();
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
                // as the file bundle says a path that is not there
                Err(_) => Ok((
                    Some(json!({
                        "error": format!("no such path {path:?}"),
                        "reason": "not_found",
                    })),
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
    let root = store_root.to_path_buf();
    kernel_with(store_root, FakeStore { root })
}

/// [`kernel_at`] with `store` answering for `file_bridge.tools`.
fn kernel_with(store_root: &Path, store: impl fantastic_kernel::Bundle + 'static) -> Arc<Kernel> {
    let mut kernel = Kernel::with_storage(StorageMode::Disk {
        state_dir: store_root.to_path_buf().join(".fantastic"),
        work_dir: store_root.to_path_buf(),
    });
    let mut reg = BundleRegistry::new();
    reg.register("counting.tools", CountingBundle);
    reg.register("file_bridge.tools", store);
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
        vec![
            Item::new(
                AgentId::from("kernel"),
                json!({
                    "type": "create_agent", "parent_id": "kernel",
                    "handler_module": "file_bridge.tools", "allow": ["."],
                    "id": "store",
                    "root": store_root.to_string_lossy(),
                }),
            ),
            Item::new(
                AgentId::from("kernel"),
                json!({"type": "update_agent", "id": "kernel_state", "store_id": "store"}),
            ),
        ],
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
        fantastic_kernel::test_support::unknown_to(&kernel, "attacker", "kernel"),
        "{forged}"
    );
    assert!(
        !store.join("agents").join(DESK).join("state.yaml").exists(),
        "the forged sidecar was written"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_walk_that_escapes_the_root_raises_the_blob_verb() {
    // Outcome. A namespace that is not live is placed by walking
    // the loader's persisted tree; the walk has no `try`,
    // so an entry linked outside the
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

/// A store whose answer about the sidecar `s.txt` is what the test says: the function
/// gets the call's payload and gives the reply with its chunk. Everything else (the
/// agents' own records) is taken, and reads as not there.
struct ScriptedStore<F>(F);

impl<F: Fn(&Value) -> (Value, Option<Vec<u8>>)> ScriptedStore<F> {
    fn answer(&self, call: &Value) -> (Value, Option<Vec<u8>>) {
        if call["path"].as_str().is_some_and(|p| p.ends_with("s.txt")) {
            (self.0)(call)
        } else if call["type"] == "read_stream" {
            (json!({"error": "no such path"}), None)
        } else {
            (json!({"ok": true}), None)
        }
    }
}

#[async_trait]
impl<F> Handler for ScriptedStore<F>
where
    F: Fn(&Value) -> (Value, Option<Vec<u8>>) + Send + Sync + 'static,
{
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
        Ok(Some(self.answer(&call.payload()).0))
    }
    async fn handle_binary(
        &self,
        _id: &AgentId,
        call: Self::Call,
        _body: Option<fantastic_kernel::Blob>,
        _kernel: &Arc<Kernel>,
    ) -> Result<(Reply, Option<fantastic_kernel::Blob>), Box<dyn std::error::Error + Send + Sync>>
    {
        let (reply, chunk) = self.answer(&call.payload());
        let chunk = chunk.map(|b| fantastic_kernel::Blob::key("bytes", b));
        Ok((Some(reply), chunk))
    }
}

/// The root loader's answer to one blob verb, which must settle completed.
async fn blob_verb(kernel: &Arc<Kernel>, payload: Value) -> Value {
    let out = fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(AgentId::from("kernel"), payload)],
    )
    .await
    .remove(0);
    assert_ne!(out.status, Status::Failed, "nothing raised: {}", out.result);
    out.result
}

/// `load_blob` of `desk`'s `s.txt` through a store that answers with `answer`.
async fn loaded(
    answer: impl Fn(&Value) -> (Value, Option<Vec<u8>>) + Send + Sync + 'static,
) -> Value {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_with(tmp.path(), ScriptedStore(answer));
    wire(&kernel, tmp.path(), "desk").await;
    blob_verb(
        &kernel,
        json!({"type": "load_blob", "agent_id": "desk", "name": "s.txt"}),
    )
    .await
}

#[tokio::test]
async fn a_kernel_managed_name_is_refused_and_the_record_is_not_touched() {
    let tmp = TempDir::new().unwrap();
    let store = tmp.path().join(".fantastic");
    let kernel = kernel_at(&store);
    wire(&kernel, &store, "desk").await;

    for (verb, name) in [
        ("persist_blob", "agent.yaml"),
        ("persist_blob", "Children.yaml"),
        ("load_blob", "agent.yaml"),
    ] {
        let mut call = json!({"type": verb, "agent_id": "desk", "name": name});
        if verb == "persist_blob" {
            call["content"] = json!("can: {}\n");
        }
        assert_eq!(
            blob_verb(&kernel, call).await,
            json!({
                "error": format!("{verb}: name must be a name other than a kernel-managed file"),
                "reason": "bad_arg",
                "arg": "name",
            }),
            "{verb} {name}"
        );
    }
    // what the call carried is in neither file, under any spelling of the name
    for name in ["agent.yaml", "Children.yaml", "children.yaml"] {
        let kept = std::fs::read_to_string(store.join("agents/desk").join(name));
        assert_ne!(kept.unwrap_or_default(), "can: {}\n", "{name}");
    }
}

#[tokio::test]
async fn with_no_store_wired_a_sidecar_is_refused_not_kept_in_ram() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_at(tmp.path());
    for payload in [
        json!({"type": "persist_blob", "agent_id": "kernel_state", "name": "s.txt", "content": "x"}),
        json!({"type": "load_blob", "agent_id": "kernel_state", "name": "s.txt"}),
    ] {
        let verb = payload["type"].as_str().unwrap().to_string();
        assert_eq!(
            blob_verb(&kernel, payload).await,
            json!({
                "error": format!("{verb}: no store wired — persistence not available"),
                "reason": "not_found",
            })
        );
    }
    assert!(!tmp.path().join("s.txt").exists());
}

#[tokio::test]
async fn a_refused_write_keeps_the_stores_reason_and_hint() {
    for (refusal, want) in [
        (
            json!({"error": "sealed", "reason": "unauthorized", "hint": "add the path to `allow`"}),
            json!({
                "error": "persist_blob: sealed",
                "reason": "unauthorized",
                "hint": "add the path to `allow`",
            }),
        ),
        // a field the store left empty is not passed on as if it said something
        (
            json!({"error": "disk full", "reason": null, "hint": ""}),
            json!({"error": "persist_blob: disk full"}),
        ),
    ] {
        let tmp = TempDir::new().unwrap();
        let kernel = kernel_with(
            tmp.path(),
            ScriptedStore(move |_: &Value| (refusal.clone(), None::<Vec<u8>>)),
        );
        wire(&kernel, tmp.path(), "desk").await;
        let got = blob_verb(
            &kernel,
            json!({"type": "persist_blob", "agent_id": "desk", "name": "s.txt", "content": "x"}),
        )
        .await;
        assert_eq!(got, want);
    }
}

#[tokio::test]
async fn a_refused_read_is_refused_and_never_reads_as_nothing_saved() {
    let got = loaded(|_| {
        let r =
            json!({"error": "sealed", "reason": "unauthorized", "hint": "add the path to `allow`"});
        (r, None)
    })
    .await;
    assert_eq!(
        got,
        json!({
            "error": "load_blob: sealed",
            "reason": "unauthorized",
            "hint": "add the path to `allow`",
        })
    );
    let got = loaded(|_| {
        let r = json!({"error": "", "reason": "unauthorized", "hint": ""});
        (r, None)
    })
    .await;
    assert_eq!(
        got,
        json!({"error": "load_blob: unauthorized", "reason": "unauthorized"}),
        "a refusal with no text still says it is one"
    );
}

#[tokio::test]
async fn a_sidecar_longer_than_one_chunk_is_read_to_its_end() {
    let got = loaded(|call| match call["offset"].as_u64() {
        Some(0) => (
            json!({"eof": false, "next_offset": 3}),
            Some(b"one".to_vec()),
        ),
        Some(3) => (
            json!({"eof": false, "next_offset": 7}),
            Some(b" two".to_vec()),
        ),
        at => (json!({"eof": at == Some(7)}), Some(b" three".to_vec())),
    })
    .await;
    assert_eq!(got, json!({"name": "s.txt", "content": "one two three"}));
}

#[tokio::test]
async fn a_store_that_makes_no_progress_is_said_and_not_asked_again() {
    let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = Arc::clone(&asked);
    let got = loaded(move |call| {
        count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        // past the first chunk the store names the offset it was asked for again
        let r = json!({"eof": false, "next_offset": 3});
        (r, (call["offset"] == 0).then(|| b"one".to_vec()))
    })
    .await;
    assert_eq!(
        got,
        json!({
            "error": "load_blob: \"s.txt\" stalled at offset 3 — the store returned no forward progress",
            "name": "s.txt",
            "content": null,
        }),
        "the part that was read is not handed back as the whole"
    );
    assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 2);
}

#[tokio::test]
async fn a_sidecar_that_is_not_utf8_is_refused_naming_the_byte() {
    let got = loaded(|_| (json!({"eof": true}), Some(b"ab\xffcd".to_vec()))).await;
    assert_eq!(
        got,
        json!({
            "error": "load_blob: \"s.txt\" is not utf-8 at byte 2",
            "reason": "bad_encoding",
            "name": "s.txt",
            "content": null,
        })
    );
}

/// A read that fails past the first chunk: the part that was read is not the sidecar.
#[tokio::test]
async fn a_sidecar_whose_later_chunk_cannot_be_read_is_an_error_not_its_first_part() {
    let got = loaded(|call| match call["offset"].as_u64() {
        Some(0) => (
            json!({"eof": false, "next_offset": 3}),
            Some(b"one".to_vec()),
        ),
        _ => (json!({"error": "read_stream: the disk gave up"}), None),
    })
    .await;
    assert_eq!(
        got,
        json!({"error": "load_blob: read_stream: the disk gave up"})
    );
    // gone between two chunks: still not the whole, and not "nothing saved yet"
    let got = loaded(|call| match call["offset"].as_u64() {
        Some(0) => (
            json!({"eof": false, "next_offset": 3}),
            Some(b"one".to_vec()),
        ),
        _ => (
            json!({"error": "no such path", "reason": "not_found"}),
            None,
        ),
    })
    .await;
    assert_eq!(
        got,
        json!({"error": "load_blob: no such path", "reason": "not_found"})
    );
}

/// Only a file that is not there reads as "nothing saved yet": a read that failed for
/// any other reason is said, with the store's reason and hint.
#[tokio::test]
async fn a_read_that_failed_is_not_read_as_nothing_saved() {
    let got = loaded(|_| {
        let r = json!({"error": "no such path", "reason": "not_found", "path": "s.txt"});
        (r, None)
    })
    .await;
    assert_eq!(got, json!({"name": "s.txt", "content": null}));

    let got = loaded(|_| (json!({"error": "read_stream: the disk gave up"}), None)).await;
    assert_eq!(
        got,
        json!({"error": "load_blob: read_stream: the disk gave up"})
    );
    let got = loaded(|_| {
        let r = json!({
            "error": "the link is down", "reason": "transport_error", "hint": "try again",
        });
        (r, None)
    })
    .await;
    assert_eq!(
        got,
        json!({
            "error": "load_blob: the link is down",
            "reason": "transport_error",
            "hint": "try again",
        })
    );
    // a refusal with no text is said by its reason, not as a denial
    let got = loaded(|_| (json!({"error": "", "reason": "transport_error"}), None)).await;
    assert_eq!(
        got,
        json!({"error": "load_blob: transport_error", "reason": "transport_error"})
    );
}
