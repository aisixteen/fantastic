//! `watch_path` on a path that does not exist yet: accepted as pending, goes live
//! when it appears (`added`), then ordinary `modified`. Refusals and `unwatch_path`
//! still hold for a pending path.

use super::*;
use fantastic_kernel::{Agent, Item};
use serde_json::json;
use std::time::Duration;

async fn kernel(tmp: &tempfile::TempDir, allow: Value) -> Arc<Kernel> {
    std::fs::create_dir_all(tmp.path().join("served")).unwrap();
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
    let r = fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "create_agent", "parent_id": "kernel", "handler_module": HANDLER_MODULE,
                   "id": "fb", "root": tmp.path().join("served").display().to_string(), "allow": allow}),
        )])
        .await
        .remove(0)
        .result;
    assert_eq!(r["id"], "fb", "{r}");
    kernel
}

async fn call(kernel: &Arc<Kernel>, payload: Value) -> Value {
    fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(AgentId::from("fb"), payload)],
    )
    .await
    .remove(0)
    .result
}

async fn inbox(kernel: &Arc<Kernel>) -> fantastic_kernel::inbox::InboxReceiver {
    let w = AgentId::from("_t_watch_missing");
    let rx = kernel.ensure_inbox(&w);
    assert!(
        fantastic_kernel::send::as_operator(kernel.watch(&AgentId::from("fb"), w))
            .await
            .is_none()
    );
    rx
}

/// The next `changed` for `path` with `kind` within `secs` (others skipped).
async fn next_changed(
    rx: &mut fantastic_kernel::inbox::InboxReceiver,
    path: &str,
    kind: &str,
    secs: u64,
) -> Option<Value> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
    loop {
        let left = deadline.checked_duration_since(tokio::time::Instant::now())?;
        let item = tokio::time::timeout(left, rx.recv()).await.ok()??;
        if item.payload["type"] == "changed"
            && item.payload["path"] == path
            && item.payload["kind"] == kind
        {
            return Some(item.into_payload());
        }
    }
}

/// Write `file` and wait for its `modified` for `path` (at most `secs`). On Linux
/// one write must be seen: `watch.rs` re-arms before it reports `added`, and
/// inotify is armed at once, so a lost write is a bug.
#[cfg(not(target_os = "macos"))]
async fn write_until_modified(
    rx: &mut fantastic_kernel::inbox::InboxReceiver,
    file: &std::path::Path,
    path: &str,
    secs: u64,
) -> bool {
    std::fs::write(file, "write 0").unwrap();
    next_changed(rx, path, "modified", secs).await.is_some()
}

/// On macOS a write made the instant the watch was armed can be lost (FSEvents
/// starts delivering a moment after its stream is created; a coalesced burst can
/// also read as one event), so the write is repeated with new content, each one a
/// real change, and the wait is on the event, not on a delay.
#[cfg(target_os = "macos")]
async fn write_until_modified(
    rx: &mut fantastic_kernel::inbox::InboxReceiver,
    file: &std::path::Path,
    path: &str,
    secs: u64,
) -> bool {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
    for n in 0u64.. {
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        std::fs::write(file, format!("write {n}")).unwrap();
        if next_changed(rx, path, "modified", 1).await.is_some() {
            return true;
        }
    }
    false
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn watch_of_a_missing_file_is_accepted_pending() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(&tmp, json!(["."])).await;
    let r = call(&k, json!({"type": "watch_path", "path": "a/b/c.txt"})).await;
    assert_eq!(r["watching"], "a/b/c.txt", "{r}");
    assert_eq!(r["pending"], true, "{r}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_created_later_in_a_missing_folder_fires_added() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(&tmp, json!(["."])).await;
    let mut rx = inbox(&k).await;
    call(&k, json!({"type": "watch_path", "path": "a/b/c.txt"})).await;
    let served = tmp.path().join("served");
    std::fs::create_dir(served.join("a")).unwrap();
    std::fs::create_dir(served.join("a").join("b")).unwrap();
    // an empty create: a single Create event, so the batch reads as `added`
    std::fs::File::create(served.join("a/b/c.txt")).unwrap();
    assert!(
        next_changed(&mut rx, "a/b/c.txt", "added", 10)
            .await
            .is_some(),
        "no added event for a/b/c.txt"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn later_writes_fire_modified_after_the_path_appears() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(&tmp, json!(["."])).await;
    let mut rx = inbox(&k).await;
    call(&k, json!({"type": "watch_path", "path": "a/b/c.txt"})).await;
    let served = tmp.path().join("served");
    std::fs::create_dir(served.join("a")).unwrap();
    std::fs::create_dir(served.join("a").join("b")).unwrap();
    std::fs::File::create(served.join("a/b/c.txt")).unwrap();
    assert!(next_changed(&mut rx, "a/b/c.txt", "added", 10)
        .await
        .is_some());
    assert!(
        write_until_modified(&mut rx, &served.join("a/b/c.txt"), "a/b/c.txt", 10).await,
        "no modified event after the path appeared"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unwatch_of_a_pending_path_stops_events() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(&tmp, json!(["."])).await;
    let mut rx = inbox(&k).await;
    call(&k, json!({"type": "watch_path", "path": "a/b/c.txt"})).await;
    call(&k, json!({"type": "unwatch_path", "path": "a/b/c.txt"})).await;
    let served = tmp.path().join("served");
    std::fs::create_dir_all(served.join("a").join("b")).unwrap();
    std::fs::File::create(served.join("a/b/c.txt")).unwrap();
    assert!(
        next_changed(&mut rx, "a/b/c.txt", "added", 1)
            .await
            .is_none(),
        "events kept coming after unwatch of a pending path"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_missing_path_outside_the_root_is_still_refused() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(&tmp, json!(["."])).await;
    let r = call(
        &k,
        json!({"type": "watch_path", "path": "../outside/x.txt"}),
    )
    .await;
    assert!(r["watching"].is_null(), "{r}");
    assert!(r["pending"].is_null(), "{r}");
}

/// Every `changed` for `path` within `secs`, in order of arrival.
async fn changed_kinds(
    rx: &mut fantastic_kernel::inbox::InboxReceiver,
    path: &str,
    secs: u64,
) -> Vec<String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
    let mut kinds = Vec::new();
    while let Some(left) = deadline.checked_duration_since(tokio::time::Instant::now()) {
        match tokio::time::timeout(left, rx.recv()).await {
            Ok(Some(item)) if item.payload["type"] == "changed" && item.payload["path"] == path => {
                kinds.push(
                    item.payload["kind"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                );
            }
            Ok(Some(_)) => {}
            _ => break,
        }
    }
    kinds
}

/// The race of `a_file_created_later_in_a_missing_folder_fires_added`, repeated:
/// folders and the file are created back to back, and each run must report
/// `added` for the file. Before the fix, a run could lose the create event of
/// the file to the OS (inotify does not replay a folder's events).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fifty_quick_nested_creates_each_fire_added() {
    for run in 0..50 {
        let tmp = tempfile::TempDir::new().unwrap();
        let k = kernel(&tmp, json!(["."])).await;
        let mut rx = inbox(&k).await;
        let r = call(&k, json!({"type": "watch_path", "path": "a/b/c.txt"})).await;
        assert_eq!(r["watching"], "a/b/c.txt", "run {run}: {r}");
        let served = tmp.path().join("served");
        std::fs::create_dir(served.join("a")).unwrap();
        std::fs::create_dir(served.join("a").join("b")).unwrap();
        std::fs::File::create(served.join("a/b/c.txt")).unwrap();
        assert!(
            next_changed(&mut rx, "a/b/c.txt", "added", 10)
                .await
                .is_some(),
            "run {run}: no added event for a/b/c.txt"
        );
        // the system gives one user a fixed number of watchers (Linux: 128)
        call(&k, json!({"type": "unwatch_path", "path": "a/b/c.txt"})).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_in_a_deep_missing_folder_created_at_once_fires_added() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(&tmp, json!(["."])).await;
    let mut rx = inbox(&k).await;
    call(&k, json!({"type": "watch_path", "path": "a/b/c/d/e.txt"})).await;
    let served = tmp.path().join("served");
    std::fs::create_dir_all(served.join("a/b/c/d")).unwrap();
    std::fs::File::create(served.join("a/b/c/d/e.txt")).unwrap();
    assert!(
        next_changed(&mut rx, "a/b/c/d/e.txt", "added", 10)
            .await
            .is_some(),
        "no added event for a/b/c/d/e.txt"
    );
    assert!(
        write_until_modified(&mut rx, &served.join("a/b/c/d/e.txt"), "a/b/c/d/e.txt", 10).await,
        "no modified event after the deep path appeared"
    );
}

/// A file that exists when it is first watched is not pending: no `pending`
/// flag, no `added`; its later writes read as `modified`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_that_exists_when_watched_is_not_pending() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(&tmp, json!(["."])).await;
    let served = tmp.path().join("served");
    std::fs::create_dir_all(served.join("a")).unwrap();
    std::fs::write(served.join("a/c.txt"), "x").unwrap();
    let mut rx = inbox(&k).await;
    let r = call(&k, json!({"type": "watch_path", "path": "a/c.txt"})).await;
    assert_eq!(r["watching"], "a/c.txt", "{r}");
    assert!(r["pending"].is_null(), "{r}");
    // the disk watch starts asynchronously (as in tests_watch.rs)
    tokio::time::sleep(Duration::from_millis(300)).await;
    std::fs::write(served.join("a/c.txt"), "y").unwrap();
    assert!(
        next_changed(&mut rx, "a/c.txt", "modified", 10)
            .await
            .is_some(),
        "no modified event for an existing file"
    );
    assert!(
        next_changed(&mut rx, "a/c.txt", "added", 1).await.is_none(),
        "an existing file was announced as added"
    );
}

/// The create event and the disk check see the same file: one `added`, then
/// `modified` for later writes, never a second `added`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_created_file_is_announced_added_once_then_modified() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(&tmp, json!(["."])).await;
    let mut rx = inbox(&k).await;
    call(&k, json!({"type": "watch_path", "path": "a/b/c.txt"})).await;
    let served = tmp.path().join("served");
    std::fs::create_dir(served.join("a")).unwrap();
    std::fs::create_dir(served.join("a").join("b")).unwrap();
    std::fs::File::create(served.join("a/b/c.txt")).unwrap();
    assert!(
        next_changed(&mut rx, "a/b/c.txt", "added", 10)
            .await
            .is_some(),
        "no added event for a/b/c.txt"
    );
    // the create is settled before the write, so the write is its own event
    tokio::time::sleep(Duration::from_millis(300)).await;
    std::fs::write(served.join("a/b/c.txt"), b"hello").unwrap();
    let kinds = changed_kinds(&mut rx, "a/b/c.txt", 2).await;
    assert!(
        kinds.iter().all(|k| k == "modified"),
        "a second added after the first, or a non-modified event: {kinds:?}"
    );
    assert!(kinds.contains(&"modified".to_string()), "{kinds:?}");
}

/// The next `changed` for `path`, whatever its kind.
async fn any_changed(rx: &mut fantastic_kernel::inbox::InboxReceiver, path: &str) -> String {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let item = rx.recv().await.expect("the inbox is open");
            if item.payload["type"] == "changed" && item.payload["path"] == path {
                return item.payload["kind"].as_str().unwrap_or("").to_string();
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no changed event for {path}"))
}

/// #1325: a watched folder that is deleted and made again is watched again, whether the
/// two changes are seen apart or as one; so is a watched file whose folder is replaced.
#[cfg(not(target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_watched_folder_deleted_and_made_again_still_reports_its_entries() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(&tmp, json!(["."])).await;
    let d = tmp.path().join("served").join("d");
    std::fs::create_dir(&d).unwrap();
    let mut rx = inbox(&k).await;
    call(&k, json!({"type": "watch_path", "path": "d"})).await;
    std::fs::remove_dir(&d).unwrap();
    assert_eq!(any_changed(&mut rx, "d").await, "deleted");
    std::fs::create_dir(&d).unwrap();
    assert_eq!(any_changed(&mut rx, "d").await, "added");
    std::fs::write(d.join("one.txt"), "1").unwrap();
    assert_eq!(any_changed(&mut rx, "d/one.txt").await, "added");
    // both in one batch of events
    std::fs::remove_dir_all(&d).unwrap();
    std::fs::create_dir(&d).unwrap();
    any_changed(&mut rx, "d").await;
    std::fs::write(d.join("two.txt"), "2").unwrap();
    assert_eq!(any_changed(&mut rx, "d/two.txt").await, "added");
    // a watched file whose folder is swapped for another one: the new file is reported
    // at once, and its later writes too
    let served = tmp.path().join("served");
    for (folder, text) in [("e", "old"), ("next", "new")] {
        std::fs::create_dir(served.join(folder)).unwrap();
        std::fs::write(served.join(folder).join("x"), text).unwrap();
    }
    call(&k, json!({"type": "watch_path", "path": "e/x"})).await;
    std::fs::rename(served.join("e"), served.join("gone")).unwrap();
    std::fs::rename(served.join("next"), served.join("e")).unwrap();
    assert!(
        next_changed(&mut rx, "e/x", "added", 10).await.is_some(),
        "no event for a file whose folder was swapped"
    );
    assert!(write_until_modified(&mut rx, &served.join("e/x"), "e/x", 10).await);
}
