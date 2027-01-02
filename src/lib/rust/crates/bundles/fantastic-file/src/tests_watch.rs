//! `watch_path`:
//! against the real disk, a direct write (an editor), an atomic save (a temp file
//! renamed over), a write through the bridge, a directory's entries; refusals;
//! `unwatch_path` ends it; deleting the bridge stops its watcher.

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
    let w = AgentId::from("_t_watch");
    let rx = kernel.ensure_inbox(&w);
    assert!(
        fantastic_kernel::send::as_operator(kernel.watch(&AgentId::from("fb"), w))
            .await
            .is_none()
    );
    rx
}

/// The next `changed` for `path` within `secs` (other events skipped).
async fn next_changed(
    rx: &mut fantastic_kernel::inbox::InboxReceiver,
    path: &str,
    secs: u64,
) -> Option<Value> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
    loop {
        let left = deadline.checked_duration_since(tokio::time::Instant::now())?;
        let item = tokio::time::timeout(left, rx.recv()).await.ok()??;
        if item.payload["type"] == "changed" && item.payload["path"] == path {
            return Some(item.into_payload());
        }
    }
}

fn served(tmp: &tempfile::TempDir) -> PathBuf {
    tmp.path().join("served")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_direct_write_an_atomic_save_and_a_bridge_write_are_seen() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(&tmp, json!(["."])).await;
    std::fs::write(served(&tmp).join("prompt.md"), "one\n").unwrap();
    let mut rx = inbox(&k).await;
    let r = call(&k, json!({"type": "watch_path", "path": "prompt.md"})).await;
    assert_eq!(r, json!({"watching": "prompt.md", "paths": ["prompt.md"]}));
    tokio::time::sleep(Duration::from_millis(300)).await;
    std::fs::write(served(&tmp).join("prompt.md"), "two\n").unwrap();
    let ev = next_changed(&mut rx, "prompt.md", 5)
        .await
        .expect("an editor's save");
    assert!(
        matches!(ev["kind"].as_str(), Some("modified" | "added")),
        "{ev}"
    );
    std::fs::write(served(&tmp).join(".prompt.md.tmp"), "three\n").unwrap();
    std::fs::rename(
        served(&tmp).join(".prompt.md.tmp"),
        served(&tmp).join("prompt.md"),
    )
    .unwrap();
    next_changed(&mut rx, "prompt.md", 5)
        .await
        .expect("an atomic save");
    let w = call(
        &k,
        json!({"type": "write", "path": "prompt.md", "bytes": "four\n"}),
    )
    .await;
    assert!(w.get("version").is_some(), "{w}");
    next_changed(&mut rx, "prompt.md", 5)
        .await
        .expect("a write through the bridge");
    std::fs::remove_file(served(&tmp).join("prompt.md")).unwrap();
    let ev = next_changed(&mut rx, "prompt.md", 5)
        .await
        .expect("a delete");
    assert_eq!(ev["kind"], "deleted", "{ev}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_directory_reports_its_entries() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(&tmp, json!(["."])).await;
    std::fs::create_dir_all(served(&tmp).join("notes")).unwrap();
    let mut rx = inbox(&k).await;
    assert_eq!(
        call(&k, json!({"type": "watch_path", "path": "notes"})).await["watching"],
        "notes"
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    std::fs::write(served(&tmp).join("notes/a.md"), "x").unwrap();
    next_changed(&mut rx, "notes/a.md", 5)
        .await
        .expect("a new entry");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_watched_path_is_reported_and_unwatch_ends_it() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(&tmp, json!(["."])).await;
    std::fs::write(served(&tmp).join("prompt.md"), "one\n").unwrap();
    let mut rx = inbox(&k).await;
    call(&k, json!({"type": "watch_path", "path": "prompt.md"})).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    std::fs::write(served(&tmp).join("other.md"), "noise").unwrap();
    assert!(next_changed(&mut rx, "other.md", 1).await.is_none());
    let r = call(&k, json!({"type": "unwatch_path", "path": "prompt.md"})).await;
    assert_eq!(r, json!({"watching": false, "paths": []}));
    tokio::time::sleep(Duration::from_millis(300)).await;
    std::fs::write(served(&tmp).join("prompt.md"), "two\n").unwrap();
    assert!(next_changed(&mut rx, "prompt.md", 1).await.is_none());
}

#[tokio::test]
async fn what_is_not_exposed_or_not_there_is_refused() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(&tmp, json!(["docs"])).await;
    std::fs::write(served(&tmp).join("secret.md"), "no").unwrap();
    let r = call(&k, json!({"type": "watch_path", "path": "secret.md"})).await;
    assert_eq!(r["reason"], "not_found", "{r}");
    // no `path` is the declaration's refusal
    let r = call(&k, json!({"type": "watch_path"})).await;
    assert_eq!(r["reason"], "missing_arg", "{r}");
    assert_eq!(r["arg"], "path", "{r}");
}

/// `allow` is read live: narrowed after the watch was armed, the path is `deleted` for its
/// watchers (it is shown no more) and its later changes do not reach them.
///
/// THE FIRST WRITE CAN BE REPORTED LATE. macOS FSEvents may deliver the event of a
/// write made before the watch was armed (its stream latency), and that event
/// lands in the inbox before `allow` is narrowed, so the assertion below read
/// it. Write a marker after arming and drain the inbox up to the marker's own
/// event: a stream delivers its events in event-id order, so nothing older can
/// arrive after it, and the watch is known live.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_path_the_bridge_stops_exposing_reports_nothing() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(&tmp, json!(["."])).await;
    std::fs::create_dir_all(served(&tmp).join("notes")).unwrap();
    std::fs::write(served(&tmp).join("notes/a.md"), "x").unwrap();
    let mut rx = inbox(&k).await;
    call(&k, json!({"type": "watch_path", "path": "notes"})).await;
    std::fs::write(served(&tmp).join("notes/marker.md"), "m").unwrap();
    assert!(
        next_changed(&mut rx, "notes/marker.md", 10).await.is_some(),
        "the armed watch reports the marker"
    );
    let mut patch = serde_json::Map::new();
    patch.insert("allow".into(), json!(["other.md"]));
    fantastic_kernel::test_support::update(&k, &AgentId::from("fb"), patch);
    let ev = next_changed(&mut rx, "notes/a.md", 5)
        .await
        .expect("it is shown no more");
    assert_eq!(ev["kind"], "deleted", "{ev}");
    std::fs::write(served(&tmp).join("notes/a.md"), "y").unwrap();
    assert!(next_changed(&mut rx, "notes/a.md", 1).await.is_none());
}

/// Every `changed` for `path` within `secs`, in order of arrival (other paths
/// and other events skipped).
async fn changes_for(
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

/// A file that exists when it is watched: one write is ONE `modified`. The
/// create that a platform may replay after the arm (FSEvents replays the events
/// of the stream's start) must not read as an `added` for the file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn create_arm_write_gives_exactly_one_modified() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(&tmp, json!(["."])).await;
    std::fs::write(served(&tmp).join("f.md"), "one").unwrap();
    let mut rx = inbox(&k).await;
    call(&k, json!({"type": "watch_path", "path": "f.md"})).await;
    std::fs::write(served(&tmp).join("f.md"), "two, longer").unwrap();
    let kinds = changes_for(&mut rx, "f.md", 1).await;
    assert_eq!(kinds, vec!["modified".to_string()], "one write, one event");
}

/// An atomic save (a temp file renamed over the path) is a NEW inode: `added`,
/// once. A later open-and-close with no write changes nothing on disk, so it
/// reports nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_atomic_save_after_arm_gives_added_and_a_no_op_event_gives_nothing() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(&tmp, json!(["."])).await;
    std::fs::write(served(&tmp).join("f.md"), "one").unwrap();
    let mut rx = inbox(&k).await;
    call(&k, json!({"type": "watch_path", "path": "f.md"})).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    std::fs::write(served(&tmp).join(".f.md.tmp"), "two").unwrap();
    std::fs::rename(served(&tmp).join(".f.md.tmp"), served(&tmp).join("f.md")).unwrap();
    let kinds = changes_for(&mut rx, "f.md", 1).await;
    assert_eq!(
        kinds,
        vec!["added".to_string()],
        "an atomic save is one added"
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    // opened for writing and closed again: no byte, no stamp change
    drop(
        std::fs::OpenOptions::new()
            .write(true)
            .open(served(&tmp).join("f.md"))
            .unwrap(),
    );
    let kinds = changes_for(&mut rx, "f.md", 1).await;
    assert!(kinds.is_empty(), "a no-op event reported {kinds:?}");
}

/// A held path the watch cannot arm is refused: an error reply, no `watching`,
/// and no hold left behind. A directory that cannot be read cannot be watched
/// by inotify (its `inotify_add_watch` is EACCES); the test is Linux-only.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_watch_that_cannot_arm_is_refused() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(&tmp, json!(["."])).await;
    let locked = served(&tmp).join("locked");
    std::fs::create_dir(&locked).unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let r = call(&k, json!({"type": "watch_path", "path": "locked"})).await;
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(r["watching"].is_null(), "a watch that did not arm: {r}");
    assert!(r["error"].is_string(), "a refusal carries an error: {r}");
    let r = call(&k, json!({"type": "unwatch_path", "path": "locked"})).await;
    assert_eq!(r, json!({"watching": false, "paths": []}), "no hold left");
}

/// LETTING GO OF ONE PATH KEEPS THE OTHERS WATCHED when the watch cannot be armed anew: a held
/// folder the system gives no watch on any more stands for every such failure. The watch that
/// stands goes on; it ended, with no word to whoever held the rest.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_path_let_go_leaves_the_others_watched_when_no_new_watch_is_given() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(&tmp, json!(["."])).await;
    let locked = served(&tmp).join("locked");
    for d in ["locked", "src"] {
        std::fs::create_dir_all(served(&tmp).join(d)).unwrap();
    }
    let mut rx = inbox(&k).await;
    for p in [".", "locked", "src"] {
        call(&k, json!({"type": "watch_path", "path": p})).await;
    }
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let r = call(&k, json!({"type": "unwatch_path", "path": "src"})).await;
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(r["paths"], json!([".", "locked"]), "{r}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    std::fs::write(served(&tmp).join("late.md"), "x").unwrap();
    let seen = told(&mut rx, &["late.md"], 5).await;
    assert_eq!(seen.get("late.md").map(String::as_str), Some("added"));
}

/// Moved from the e2e probe `file_clamp` (#930): `allow` is read live by `watch_path`. Two watched
/// dirs; one is dropped from `allow`: it reports nothing more while the still-exposed one keeps
/// reporting, and a watched exposed dir reports an `added`/`modified` change.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dropped_dir_goes_quiet_while_a_still_exposed_one_keeps_reporting() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(&tmp, json!(["pub", "bin"])).await;
    std::fs::create_dir_all(served(&tmp).join("pub")).unwrap();
    std::fs::create_dir_all(served(&tmp).join("bin")).unwrap();
    let mut rx = inbox(&k).await;
    for p in ["pub", "bin"] {
        let r = call(&k, json!({"type": "watch_path", "path": p})).await;
        assert_eq!(r["watching"], p, "{r}");
    }
    std::fs::write(served(&tmp).join("pub/w1.txt"), "one").unwrap();
    let ev = next_changed(&mut rx, "pub/w1.txt", 10)
        .await
        .expect("a watched exposed dir reports a change");
    assert!(
        ev["kind"] == "added" || ev["kind"] == "modified",
        "changed event shape: {ev}"
    );
    let mut patch = serde_json::Map::new();
    patch.insert("allow".into(), json!(["bin"]));
    fantastic_kernel::test_support::update(&k, &AgentId::from("fb"), patch);
    std::fs::write(served(&tmp).join("pub/w2.txt"), "hidden now").unwrap();
    std::fs::write(served(&tmp).join("bin/marker.txt"), "m").unwrap();
    // every change up to the marker's own, the still-exposed dir's report; nothing of `pub` among them
    let mut seen = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !seen.iter().any(|p: &String| p == "bin/marker.txt") {
        let left = deadline
            .checked_duration_since(tokio::time::Instant::now())
            .expect("the still-exposed watched dir keeps reporting");
        let item = tokio::time::timeout(left, rx.recv())
            .await
            .expect("the still-exposed watched dir keeps reporting")
            .unwrap();
        if item.payload["type"] == "changed" {
            seen.push(item.payload["path"].as_str().unwrap_or("").to_string());
        }
    }
    assert!(
        !seen.iter().any(|p| p == "pub/w2.txt"),
        "a watched dir dropped from `allow` reports nothing more: {seen:?}"
    );
    assert!(next_changed(&mut rx, "pub/w2.txt", 1).await.is_none());
}

/// The changes reported within `secs`, until every path of `want` was named: `{path: kind}`.
async fn told(
    rx: &mut fantastic_kernel::inbox::InboxReceiver,
    want: &[&str],
    secs: u64,
) -> std::collections::BTreeMap<String, String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
    let mut out = std::collections::BTreeMap::new();
    while !want.iter().all(|p| out.contains_key(*p)) {
        let Some(left) = deadline.checked_duration_since(tokio::time::Instant::now()) else {
            break;
        };
        let Ok(Some(item)) = tokio::time::timeout(left, rx.recv()).await else {
            break;
        };
        if item.payload["type"] == "changed" {
            let s = |k: &str| item.payload[k].as_str().unwrap_or_default().to_string();
            out.insert(s("path"), s("kind"));
        }
    }
    out
}

/// The operator's `update_agent` of the bridge: the fields as given.
async fn update(kernel: &Arc<Kernel>, mut fields: Value) -> Value {
    fields["type"] = json!("update_agent");
    fields["id"] = json!("fb");
    fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(AgentId::from("kernel_state"), fields)],
    )
    .await
    .remove(0)
    .result
}

/// THE BRIDGE'S OWN RECORD NAMES ANOTHER FOLDER: the paths held go on there. What the old
/// folder showed is `deleted`, what the new one holds is `added`; a later write in the new
/// folder is reported, and one in the old folder is not.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_moved_root_takes_the_held_paths_with_it() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(&tmp, json!(["."])).await;
    let other = tmp.path().join("other");
    std::fs::create_dir_all(other.join("src")).unwrap();
    std::fs::write(served(&tmp).join("old.md"), "x").unwrap();
    std::fs::write(other.join("new.md"), "x").unwrap();
    std::fs::write(other.join("src/deep.md"), "x").unwrap();
    let mut rx = inbox(&k).await;
    for p in [".", "src"] {
        assert_eq!(
            call(&k, json!({"type": "watch_path", "path": p})).await["watching"],
            p
        );
    }
    let r = update(&k, json!({"root": "other"})).await;
    assert_eq!(r["updated"], true, "{r}");
    let seen = told(&mut rx, &["old.md", "new.md", "src/deep.md"], 5).await;
    assert_eq!(seen.get("old.md").map(String::as_str), Some("deleted"));
    assert_eq!(seen.get("new.md").map(String::as_str), Some("added"));
    assert_eq!(seen.get("src/deep.md").map(String::as_str), Some("added"));
    tokio::time::sleep(Duration::from_millis(300)).await;
    std::fs::write(served(&tmp).join("late_old.md"), "x").unwrap();
    std::fs::write(other.join("late_new.md"), "x").unwrap();
    let seen = told(&mut rx, &["late_new.md"], 5).await;
    assert_eq!(seen.get("late_new.md").map(String::as_str), Some("added"));
    assert!(!seen.contains_key("late_old.md"), "{seen:?}");
}

/// A WIDENED `allow` reports what it now shows, a narrowed one what it hides, and a folder on
/// the way to an exposed path is watched as it is listed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_changed_allow_reports_what_it_shows_and_hides() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(&tmp, json!(["a"])).await;
    for d in ["a", "b", "c/deep"] {
        std::fs::create_dir_all(served(&tmp).join(d)).unwrap();
    }
    let mut rx = inbox(&k).await;
    let r = call(&k, json!({"type": "watch_path", "path": "."})).await;
    assert_eq!(r["watching"], ".", "{r}");
    let r = update(&k, json!({"allow": ["b", "c/deep"]})).await;
    assert_eq!(r["updated"], true, "{r}");
    let seen = told(&mut rx, &["a", "b", "c"], 5).await;
    assert_eq!(seen.get("a").map(String::as_str), Some("deleted"));
    assert_eq!(seen.get("b").map(String::as_str), Some("added"));
    assert_eq!(seen.get("c").map(String::as_str), Some("added"));
    // what is neither shown nor on the way stays unsaid
    std::fs::write(served(&tmp).join("hidden.md"), "x").unwrap();
    std::fs::create_dir_all(served(&tmp).join("b/late")).unwrap();
    call(&k, json!({"type": "watch_path", "path": "b"})).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    std::fs::write(served(&tmp).join("b/new.md"), "x").unwrap();
    let seen = told(&mut rx, &["b/new.md"], 5).await;
    assert_eq!(seen.get("b/new.md").map(String::as_str), Some("added"));
    assert!(!seen.contains_key("hidden.md"), "{seen:?}");
}

/// Each change of the holds arms a new disk watch beside the old one. A file told as `added` by
/// the old one and removed before the new one looked is told as `deleted` too (#1424).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_removed_while_the_holds_change_is_told_gone() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(&tmp, json!(["."])).await;
    std::fs::create_dir_all(served(&tmp).join("docs")).unwrap();
    let mut rx = inbox(&k).await;
    call(&k, json!({"type": "watch_path", "path": "."})).await;
    let mut lost = Vec::new();
    for i in 0..60_u64 {
        let verb = ["watch_path", "unwatch_path"][usize::from(i % 2 == 1)];
        let k2 = Arc::clone(&k);
        let change = tokio::spawn(async move {
            call(&k2, json!({"type": verb, "path": "docs"})).await;
        });
        tokio::time::sleep(Duration::from_micros(i % 20 * 150)).await;
        let name = format!("late{i}.md");
        std::fs::write(served(&tmp).join(&name), "x").unwrap();
        let came = told(&mut rx, &[name.as_str()], 3).await;
        std::fs::remove_file(served(&tmp).join(&name)).unwrap();
        // its write may be told as well, between the two
        let mut went = told(&mut rx, &[name.as_str()], 3).await;
        if went.get(&name).is_some_and(|kind| kind == "modified") {
            went = told(&mut rx, &[name.as_str()], 3).await;
        }
        if went.get(&name).map(String::as_str) != Some("deleted") {
            lost.push(format!("{i}: came {came:?} went {went:?}"));
        }
        change.await.unwrap();
    }
    assert!(lost.is_empty(), "{}: {lost:#?}", lost.len());
}
