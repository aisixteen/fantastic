//! THE LAST SYSTEM BLOCK, FOR AUDIT (#942): each chat writes the system block of its last
//! request to `last_system_block.txt` beside its record; the file is rewritten when the
//! block changes, not written again when it does not, and never read.

use super::*;

fn audit_path(kernel: &Arc<Kernel>, backend: &AgentId) -> std::path::PathBuf {
    kernel
        .resolve_target(backend.as_str())
        .expect("the chat is live")
        .root_path
        .join("last_system_block.txt")
}

/// The chat as a persisted agent has it: its own folder already exists (the persistence layer
/// made it with the agent's record). This harness runs no record writer, so the test makes the
/// folder itself; the audit file never creates it (a deleted agent's folder must not come back).
async fn with_chat_folder(kernel: &Arc<Kernel>, backend: &AgentId) {
    let dir = kernel
        .resolve_target(backend.as_str())
        .expect("the chat is live")
        .root_path
        .clone();
    std::fs::create_dir_all(dir).unwrap();
}

/// The system block handed to pass `n`.
fn system_of(s: &Arc<MockScript>, n: usize) -> String {
    let msgs = s.request_messages(n);
    assert_eq!(msgs[0]["role"], "system", "{msgs:?}");
    msgs[0]["content"].as_str().unwrap_or_default().to_string()
}

async fn set_record_prompt(kernel: &Arc<Kernel>, backend: &AgentId, v: Value) {
    let r = fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "update_agent", "id": backend.as_str(), "system_prompt": v}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert!(r.get("error").is_none(), "{r}");
}

async fn say(kernel: &Arc<Kernel>, backend: &AgentId, text: &str) {
    let _ = crate::tests::settled(
        kernel,
        fantastic_kernel::test_support::send_settled(
            kernel,
            vec![Item::new(
                backend.clone(),
                json!({"type": "send", "client_id": "cli", "text": text}),
            )],
        ),
    )
    .await
    .remove(0)
    .result;
}

fn done_passes(n: usize) -> Vec<Vec<ScriptEvent>> {
    (0..n)
        .map(|_| pass(r#"ok {"name":"done","arguments":{}}"#))
        .collect()
}

/// The block of the last request lands in the file beside the chat's record.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_system_block_is_written_beside_the_chat() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "aud_w").await;
    with_chat_folder(&kernel, &backend).await;
    let s = script(&backend, done_passes(1), Duration::ZERO);
    say(&kernel, &backend, "go").await;
    assert!(until_passes(&s, 1).await);
    let written = std::fs::read_to_string(audit_path(&kernel, &backend)).ok();
    assert_eq!(
        written,
        Some(system_of(&s, 0)),
        "the file holds the block the model got"
    );
    assert!(written
        .unwrap()
        .contains(&format!("You are `{}`.", backend.as_str())));
}

/// A block that changed (a record edit takes effect at a restart) is written over the old one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_file_is_rewritten_when_the_block_changes() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "aud_c").await;
    with_chat_folder(&kernel, &backend).await;
    let s = script(&backend, done_passes(2), Duration::ZERO);
    say(&kernel, &backend, "a").await;
    assert!(until_passes(&s, 1).await);
    let first = std::fs::read_to_string(audit_path(&kernel, &backend)).unwrap_or_default();
    assert!(first.contains("You are `"), "{first}");
    set_record_prompt(&kernel, &backend, json!("a new role")).await;
    crate::state::drop_state(&kernel, &backend);
    say(&kernel, &backend, "b").await;
    assert!(until_passes(&s, 2).await);
    let second = std::fs::read_to_string(audit_path(&kernel, &backend)).ok();
    assert_eq!(second, Some("a new role".to_string()));
}

/// An unchanged block is not written again: a file removed between two passes stays removed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_file_is_not_written_again_when_the_block_is_unchanged() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "aud_u").await;
    with_chat_folder(&kernel, &backend).await;
    let s = script(&backend, done_passes(2), Duration::ZERO);
    say(&kernel, &backend, "a").await;
    assert!(until_passes(&s, 1).await);
    let path = audit_path(&kernel, &backend);
    assert!(path.exists(), "the first pass writes it");
    std::fs::remove_file(&path).unwrap();
    say(&kernel, &backend, "b").await;
    assert!(until_passes(&s, 2).await);
    assert_eq!(
        system_of(&s, 0),
        system_of(&s, 1),
        "the block did not change"
    );
    assert!(!path.exists(), "an unchanged block was written again");
}

/// Never read: a file left there is no part of the block, and is written over; and the
/// block is not in the history store.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_file_is_never_read_back_and_stays_out_of_the_history() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "aud_r").await;
    let path = audit_path(&kernel, &backend);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "STALE BLOCK FROM A PAST RUN").unwrap();
    let s = script(&backend, done_passes(1), Duration::ZERO);
    say(&kernel, &backend, "go").await;
    assert!(until_passes(&s, 1).await);
    let sent = system_of(&s, 0);
    assert!(
        !sent.contains("STALE BLOCK"),
        "the old file reached the request: {sent}"
    );
    assert_eq!(
        std::fs::read_to_string(&path).ok(),
        Some(sent.clone()),
        "the stale file is written over"
    );
    let rows = fantastic_kernel::test_support::as_agent(
        backend.clone(),
        crate::memory::load_history(&backend, &kernel, true),
    )
    .await
    .expect("history");
    let dump = serde_json::to_string(&rows).unwrap();
    assert!(
        !dump.contains("You are `"),
        "the system block is in the history store: {dump}"
    );
}

/// An in-memory kernel never touches the disk, even where the chat's folder exists.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_in_memory_kernel_writes_nothing() {
    let tmp = TempDir::new().unwrap();
    let kernel = base_kernel(&tmp, |k| {
        k.storage = fantastic_kernel::StorageMode::InMemory
    })
    .await;
    assert!(kernel.storage.is_in_memory());
    let backend_id = id_for(&tmp, "aud_m");
    let file_id = format!("ff_{backend_id}");
    add_file_bridge(&kernel, &file_id, &tmp.path().join(".fantastic")).await;
    let backend = add_backend(&kernel, &backend_id, &file_id).await;
    let path = audit_path(&kernel, &backend);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let s = script(&backend, done_passes(1), Duration::ZERO);
    say(&kernel, &backend, "go").await;
    assert!(until_passes(&s, 1).await);
    assert!(!path.exists(), "an in-memory kernel wrote {path:?}");
}
