//! What the bridge answers when the disk, the root or the kernel refuses (#1330): the
//! reason a caller gets back, and that nothing on disk, no undo slot and no view changed.

use super::*;
use fantastic_kernel::test_support::{bookkeeping, send_settled, symlink, update};
use fantastic_kernel::{Agent, Item};
use serde_json::json;

const PATCH: &str = "<<<<<<< SEARCH\nold\n=======\nnew\n>>>>>>> REPLACE\n";

/// A kernel whose bridge `fb` serves `tmp/served` and exposes everything in it.
async fn mk(tmp: &tempfile::TempDir) -> Arc<Kernel> {
    std::fs::create_dir_all(served(tmp)).unwrap();
    let mut kernel = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
        state_dir: tmp.path().join(".fantastic"),
        work_dir: tmp.path().to_path_buf(),
    });
    kernel
        .bundles
        .register(HANDLER_MODULE, FileBundle::default());
    kernel.bundles.register("stuck.tools", Stuck);
    let kernel = Arc::new(kernel);
    let root = Agent::new(
        AgentId::from("kernel_state"),
        None,
        None,
        Map::new(),
        tmp.path().join(".fantastic"),
        false,
    );
    fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
    kernel.set_root(root);
    let r = ask(
        &kernel,
        "kernel_state",
        json!({"type": "create_agent", "parent_id": "kernel", "handler_module": HANDLER_MODULE,
               "id": "fb", "root": served(tmp).display().to_string(), "allow": ["."]}),
    )
    .await;
    assert_eq!(r["id"], "fb", "{r}");
    kernel
}

async fn ask(k: &Arc<Kernel>, to: &str, payload: Value) -> Value {
    send_settled(k, vec![Item::new(AgentId::from(to), payload)])
        .await
        .remove(0)
        .result
}

fn served(tmp: &tempfile::TempDir) -> PathBuf {
    tmp.path().join("served")
}

/// The names in `dir`, sorted: what a failed call may have left behind.
fn names(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    out.sort();
    out
}

fn text(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap()
}

fn transport(r: &Value) {
    assert_eq!(r["reason"], "transport_error", "{r}");
    assert!(r["error"].as_str().is_some_and(|e| !e.is_empty()), "{r}");
}

// ─── a root outside the running dir ─────────────────────────────

/// A record on disk may hold a root that escapes the running dir: every path verb answers
/// the clamp's own text, and nothing in the folder it names is read or touched.
#[tokio::test]
async fn every_path_verb_refuses_an_escaping_root_and_touches_nothing() {
    let tmp = tempfile::TempDir::new().unwrap();
    let outside = tmp.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("a.txt"), "old\n").unwrap();
    let work = tempfile::TempDir::new_in(tmp.path()).unwrap();
    let k = mk(&work).await;
    let mut patch = Map::new();
    patch.insert("root".into(), json!("../outside"));
    update(&k, &AgentId::from("fb"), patch);
    for payload in [
        json!({"type": "list"}),
        json!({"type": "list", "path": "a.txt"}),
        json!({"type": "read", "path": "a.txt"}),
        json!({"type": "write", "path": "a.txt", "bytes": "new\n"}),
        json!({"type": "append", "path": "a.txt", "bytes": "new\n"}),
        json!({"type": "edit", "edits": [{"path": "a.txt"}], "bytes": PATCH}),
        json!({"type": "undo", "path": "a.txt"}),
        json!({"type": "read_stream", "path": "a.txt"}),
        json!({"type": "write_stream", "path": "a.txt", "truncate": true}),
        json!({"type": "delete", "path": "a.txt"}),
        json!({"type": "rename", "old_path": "a.txt", "new_path": "b.txt"}),
        json!({"type": "mkdir", "path": "d"}),
        json!({"type": "watch_path", "path": "."}),
        json!({"type": "watch_path", "path": "a.txt"}),
        json!({"type": "unwatch_path", "path": "a.txt"}),
        json!({"type": "open_view", "kind": "file", "path": "a.txt"}),
    ] {
        let r = ask(&k, "fb", payload.clone()).await;
        assert_eq!(
            r,
            json!({
                "error": "fs: root '../outside' escapes the running dir",
                "reason": "transport_error",
            }),
            "{payload}"
        );
    }
    // a path that is wrong whatever the root is stays the caller's argument
    let r = ask(
        &k,
        "fb",
        json!({"type": "open_view", "kind": "file", "path": "/a.txt"}),
    )
    .await;
    assert_eq!(
        (&r["reason"], &r["arg"]),
        (&json!("bad_arg"), &json!("path")),
        "{r}"
    );
    assert_eq!(names(&outside), ["a.txt"]);
    assert_eq!(text(&outside.join("a.txt")), "old\n");
}

/// The two stream halves refuse such a root themselves, whoever calls them: no chunk
/// comes back, so a leg cannot take the refusal for an empty read.
#[test]
fn the_stream_halves_refuse_an_escaping_root() {
    let root: Result<PathBuf, String> = Err("no such root".into());
    let want = json!({"error": "no such root", "reason": "transport_error"});
    let id = AgentId::from("fb");
    let (r, chunk) = read_stream_reply(&id, &root, &args(json!({"path": "a"})));
    assert_eq!((r, chunk), (want.clone(), None));
    let r = write_stream_reply(&root, &args(json!({"path": "a"})), Some(b"x"), false);
    assert_eq!(r, want);
}

// ─── the disk refuses ───────────────────────────────────────────

/// An offset no file can be read or written at is the disk's refusal: no chunk back, and
/// the file keeps its bytes.
#[tokio::test]
async fn a_stream_offset_the_disk_refuses_leaves_the_file_as_it_was() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = mk(&tmp).await;
    let file = served(&tmp).join("a.bin");
    std::fs::write(&file, "bytes").unwrap();
    let at = u64::MAX;
    let out = send_settled(
        &k,
        vec![Item::new(
            AgentId::from("fb"),
            json!({"type": "read_stream", "path": "a.bin", "offset": at}),
        )],
    )
    .await
    .remove(0);
    transport(&out.result);
    assert!(out.body.is_none(), "a refused read carries no chunk");
    let r = send_settled(
        &k,
        vec![Item::new(
            AgentId::from("fb"),
            json!({"type": "write_stream", "path": "a.bin", "offset": at}),
        )
        .with_binary_key("bytes", b"x".to_vec())],
    )
    .await
    .remove(0)
    .result;
    transport(&r);
    assert_eq!(text(&file), "bytes");
}

/// A document verb over a folder: the disk refuses the write, the folder keeps what is in
/// it, no temp file is left and no undo slot is made.
#[tokio::test]
async fn a_write_over_a_folder_fails_and_leaves_no_trace() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = mk(&tmp).await;
    std::fs::create_dir(served(&tmp).join("dir")).unwrap();
    std::fs::write(served(&tmp).join("dir/in.txt"), "in").unwrap();
    for verb in ["write", "append"] {
        let r = ask(&k, "fb", json!({"type": verb, "path": "dir", "bytes": "x"})).await;
        transport(&r);
        assert_eq!(names(&served(&tmp)), ["dir"], "{verb}");
        assert_eq!(text(&served(&tmp).join("dir/in.txt")), "in", "{verb}");
        let u = ask(&k, "fb", json!({"type": "undo", "path": "dir"})).await;
        assert_eq!(u["reason"], "not_found", "{verb}: {u}");
    }
}

/// A folder moved into itself: the disk refuses, and both names are as they were.
#[tokio::test]
async fn a_rename_the_disk_refuses_moves_nothing() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = mk(&tmp).await;
    std::fs::create_dir(served(&tmp).join("dir")).unwrap();
    std::fs::write(served(&tmp).join("dir/in.txt"), "in").unwrap();
    let r = ask(
        &k,
        "fb",
        json!({"type": "rename", "old_path": "dir", "new_path": "dir/sub"}),
    )
    .await;
    transport(&r);
    assert!(r.get("new_path").is_none(), "{r}");
    assert_eq!(names(&served(&tmp)), ["dir"]);
    assert_eq!(names(&served(&tmp).join("dir")), ["in.txt"]);
}

/// A name that leaves the root and comes back in through a link outside it: `delete`
/// refuses, and neither the link nor the file it leads to goes.
#[test]
fn a_delete_through_a_link_outside_the_root_removes_nothing() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = served(&tmp);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("a.txt"), "a").unwrap();
    symlink(root.join("a.txt"), tmp.path().join("back")).unwrap();
    let r = delete_reply(
        &fantastic_bundle::realpath(&root),
        &args(json!({"path": "../back"})),
        false,
    );
    transport(&r);
    assert!(tmp.path().join("back").is_symlink());
    assert_eq!(text(&root.join("a.txt")), "a");
}

/// A failure in the middle of an edit's commit: the document already written gets its old
/// text back, the reply names both, and no undo slot remembers the edit.
#[tokio::test]
async fn an_edit_that_fails_half_way_restores_what_it_wrote() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = mk(&tmp).await;
    // the name fits the disk's 255, the temp file's beside it does not
    let long = "n".repeat(250);
    for name in ["a.txt", long.as_str()] {
        std::fs::write(served(&tmp).join(name), "old\n").unwrap();
    }
    let r = ask(
        &k,
        "fb",
        json!({"type": "edit", "bytes": format!("{PATCH}{PATCH}"),
               "edits": [{"path": "a.txt", "hunks": 1}, {"path": long, "hunks": 1}]}),
    )
    .await;
    transport(&r);
    assert_eq!(r["restored"], json!(["a.txt"]), "{r}");
    assert_eq!(r["failed_path"], json!(long), "{r}");
    assert!(r.get("edited").is_none(), "{r}");
    for name in ["a.txt", long.as_str()] {
        assert_eq!(text(&served(&tmp).join(name)), "old\n", "{name}");
        let u = ask(&k, "fb", json!({"type": "undo", "path": name})).await;
        assert_eq!(u["reason"], "not_found", "{name}: {u}");
    }
    assert_eq!(names(&served(&tmp)), ["a.txt", long.as_str()]);
}

/// An undo the disk refuses keeps its slot: once the way is free, the same undo works.
#[tokio::test]
async fn a_failed_undo_keeps_its_slot() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = mk(&tmp).await;
    let file = served(&tmp).join("a.txt");
    std::fs::write(&file, "first").unwrap();
    let w = ask(
        &k,
        "fb",
        json!({"type": "write", "path": "a.txt", "bytes": "second"}),
    )
    .await;
    assert!(w["version"].is_string(), "{w}");
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    let undo = json!({"type": "undo", "path": "a.txt"});
    transport(&ask(&k, "fb", undo.clone()).await);
    assert!(file.is_dir());
    std::fs::remove_dir(&file).unwrap();
    let r = ask(&k, "fb", undo).await;
    assert_eq!(r["undone"], true, "{r}");
    assert_eq!(text(&file), "first");
}

/// A file this user may not read: every verb that must read it first refuses, and an undo
/// keeps its slot. A user the permission bits do not bind (root reads anything) cannot be
/// refused so: there the test says so and checks nothing.
#[cfg(unix)]
#[tokio::test]
async fn an_unreadable_file_is_refused_by_every_text_verb_and_kept() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::TempDir::new().unwrap();
    let k = mk(&tmp).await;
    let file = served(&tmp).join("a.txt");
    std::fs::write(&file, "first\n").unwrap();
    let w = ask(
        &k,
        "fb",
        json!({"type": "write", "path": "a.txt", "bytes": "old\n"}),
    )
    .await;
    assert!(w["version"].is_string(), "{w}");
    let bits = |m: u32| {
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(m)).unwrap();
    };
    bits(0o000);
    if std::fs::read(&file).is_ok() {
        bits(0o644);
        eprintln!("not checked: the permission bits do not bind this user");
        return;
    }
    let mut replies = Vec::new();
    for payload in [
        json!({"type": "read", "path": "a.txt"}),
        json!({"type": "read_stream", "path": "a.txt"}),
        json!({"type": "write", "path": "a.txt", "bytes": "new\n"}),
        json!({"type": "append", "path": "a.txt", "bytes": "new\n"}),
        json!({"type": "edit", "edits": [{"path": "a.txt"}], "bytes": PATCH}),
        json!({"type": "undo", "path": "a.txt"}),
    ] {
        replies.push((payload["type"].clone(), ask(&k, "fb", payload).await));
    }
    bits(0o644);
    for (verb, r) in replies {
        assert_eq!(r["reason"], "transport_error", "{verb}: {r}");
        assert!(
            r["error"].as_str().unwrap().contains("Permission denied"),
            "{verb}: {r}"
        );
        assert!(r.get("version").is_none(), "{verb}: {r}");
    }
    assert_eq!(text(&file), "old\n");
    let r = ask(&k, "fb", json!({"type": "undo", "path": "a.txt"})).await;
    assert_eq!(r["undone"], true, "{r}");
    assert_eq!(text(&file), "first\n");
}

// ─── a call that cannot wait for another's answer ───────────────

/// The kernel's own bookkeeping run cannot wait for another agent's settle: a verb that
/// needs one is refused there, and no copy, write, relay or view is made.
#[tokio::test]
async fn a_verb_that_must_wait_is_refused_in_a_bookkeeping_run() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = mk(&tmp).await;
    std::fs::write(served(&tmp).join("a.txt"), "old\n").unwrap();
    std::fs::create_dir(served(&tmp).join("dir")).unwrap();
    std::fs::write(served(&tmp).join("dir/in.txt"), "in").unwrap();
    for (id, kind, path) in [("fv", "file", "a.txt"), ("dv", "folder", "dir")] {
        let r = ask(
            &k,
            "fb",
            json!({"type": "open_view", "kind": kind, "path": path, "id": id}),
        )
        .await;
        assert_eq!(r["created"], true, "{r}");
    }
    let children = |id: &str| k.resolve_target(id).unwrap().child_ids().len();
    let views = children("fb");
    for (to, payload) in [
        (
            "fb",
            json!({"type": "pump", "source_path": "a.txt", "sink_path": "copy.txt"}),
        ),
        (
            "fb",
            json!({"type": "open_view", "kind": "file", "path": "dir/in.txt"}),
        ),
        ("fv", json!({"type": "read"})),
        ("fv", json!({"type": "write", "bytes": "new\n"})),
        ("fv", json!({"type": "watch"})),
        ("dv", json!({"type": "list"})),
        ("dv", json!({"type": "read_stream", "path": "dir/in.txt"})),
        ("dv", json!({"type": "reveal", "path": "in.txt"})),
    ] {
        let agent = k.resolve_target(to).unwrap();
        let out = bookkeeping(&k, &agent, payload.clone()).await;
        assert_eq!(out.result["reason"], "bad_arg", "{payload}: {}", out.result);
        assert!(out.body.is_none(), "{payload}");
    }
    assert_eq!(names(&served(&tmp)), ["a.txt", "dir"], "no copy was made");
    assert_eq!(text(&served(&tmp).join("a.txt")), "old\n");
    assert_eq!(children("fb"), views, "no view was made");
    let r = ask(&k, "fv", json!({"type": "reflect"})).await;
    assert_eq!(r["watching"], false, "{r}");
    // the view is none the worse for it: its next watch starts the relay
    let r = ask(&k, "fv", json!({"type": "watch"})).await;
    assert_eq!(r["relayed"], false, "{r}");
}

/// A view's `watch` refused before it is sent (a bookkeeping run cannot wait for the
/// bridge) leaves no relay inbox behind: a change pushed for that view finds no queue.
#[tokio::test]
async fn a_watch_refused_before_it_is_sent_leaves_no_relay_inbox() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = mk(&tmp).await;
    std::fs::write(served(&tmp).join("a.txt"), "old\n").unwrap();
    let r = ask(
        &k,
        "fb",
        json!({"type": "open_view", "kind": "file", "path": "a.txt", "id": "fv"}),
    )
    .await;
    assert_eq!(r["created"], true, "{r}");
    let view = k.resolve_target("fv").unwrap();
    let out = bookkeeping(&k, &view, json!({"type": "watch"})).await;
    assert_eq!(out.result["reason"], "bad_arg", "{}", out.result);
    let change = json!({"type": "changed", "path": "a.txt", "kind": "modified"});
    assert!(
        !views::deliver(&k, "fv", change),
        "the refused watch left its relay inbox"
    );
}

// ─── views and pumps whose other end misbehaves ─────────────────

/// `reveal` names a path inside its folder: one that climbs out is refused with the view's
/// own path, and one with no path is told which argument is wrong.
#[tokio::test]
async fn reveal_refuses_a_path_that_climbs_out_of_its_folder() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = mk(&tmp).await;
    std::fs::create_dir(served(&tmp).join("dir")).unwrap();
    std::fs::write(served(&tmp).join("secret.txt"), "s").unwrap();
    let r = ask(
        &k,
        "fb",
        json!({"type": "open_view", "kind": "folder", "path": "dir", "id": "dv"}),
    )
    .await;
    assert_eq!(r["created"], true, "{r}");
    let r = ask(&k, "dv", json!({"type": "reveal", "path": "../secret.txt"})).await;
    assert_eq!(r["reason"], "unauthorized", "{r}");
    assert_eq!(r["path"], "../secret.txt", "{r}");
    assert!(r["error"].as_str().unwrap().contains("'dir'"), "{r}");
    let r = views::dispatch(
        &k,
        &views::Relays::default(),
        &AgentId::from("dv"),
        views::FOLDER,
        verbs::Call::Dynamic(fantastic_kernel::verbs::DynCall {
            name: "reveal".into(),
            args: json!({}),
        }),
    )
    .await;
    assert_eq!(
        (&r["reason"], &r["arg"]),
        (&json!("bad_arg"), &json!("path")),
        "{r}"
    );
}

/// A source that never moves on, and a bridge that answers with no reply at all.
struct Stuck;

fantastic_kernel::stand_in_verbs!(stuck_verbs {
    ReadStream "read_stream" { path: String, offset: Option<u64>, length: Option<u64> },
    Read "read" { path: String, offset: Option<u64>, limit: Option<u64> }
});

#[async_trait]
impl Handler for Stuck {
    type Call = stuck_verbs::Call;
    fn name(&self) -> &str {
        "stuck"
    }
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        stuck_verbs::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    async fn handle(
        &self,
        _id: &AgentId,
        _call: Self::Call,
        _kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        Ok(None)
    }
    async fn handle_binary(
        &self,
        _id: &AgentId,
        call: Self::Call,
        _body: Option<Blob>,
        _kernel: &Arc<Kernel>,
    ) -> Result<(Reply, Option<Blob>), BundleError> {
        // two bytes at 0, then the same place again: never the end
        Ok(match call {
            stuck_verbs::Call::ReadStream(_) => (
                Some(json!({"next_offset": 2, "eof": false})),
                Some(Blob::key("bytes", b"ab".to_vec())),
            ),
            _ => (None, None),
        })
    }
}

async fn stuck(k: &Arc<Kernel>) {
    let r = ask(
        k,
        "kernel_state",
        json!({"type": "create_agent", "parent_id": "fb", "handler_module": "stuck.tools",
               "id": "stuck"}),
    )
    .await;
    assert_eq!(r["id"], "stuck", "{r}");
}

/// A source that hands out chunks and never moves on would be pumped forever: the pump
/// stops at the first repeat and names the source and the place.
#[tokio::test]
async fn a_pump_from_a_source_that_makes_no_progress_stops() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = mk(&tmp).await;
    stuck(&k).await;
    let r = ask(
        &k,
        "fb",
        json!({"type": "pump", "source": "stuck", "source_path": "x", "sink_path": "copy"}),
    )
    .await;
    assert_eq!(
        r,
        json!({
            "error": "pump: source 'stuck' made no progress at offset 2",
            "reason": "transport_error",
        })
    );
    assert_eq!(text(&served(&tmp).join("copy")), "abab");
}

/// A bridge that settles with no reply is told as such, never as an empty document.
#[tokio::test]
async fn a_view_whose_bridge_gives_no_reply_says_so() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = mk(&tmp).await;
    std::fs::write(served(&tmp).join("a.txt"), "a").unwrap();
    stuck(&k).await;
    let r = ask(
        &k,
        "fb",
        json!({"type": "open_view", "kind": "file", "path": "a.txt", "id": "fv"}),
    )
    .await;
    assert_eq!(r["created"], true, "{r}");
    let mut patch = Map::new();
    patch.insert("bridge".into(), json!("stuck"));
    update(&k, &AgentId::from("fv"), patch);
    fantastic_kernel::test_support::grant(&k, "fv", "stuck", json!({"call": ["read"]}));
    let r = ask(&k, "fv", json!({"type": "read"})).await;
    assert_eq!(
        r,
        json!({
            "error": "stuck read: the send did not settle with a reply",
            "reason": "transport_error",
            "bridge": "stuck",
        })
    );
}

/// A view whose record names no bridge has nothing to send to: the refusal names the field.
#[tokio::test]
async fn a_view_that_names_no_bridge_says_which_field_is_empty() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = mk(&tmp).await;
    std::fs::create_dir(served(&tmp).join("dir")).unwrap();
    let r = ask(
        &k,
        "fb",
        json!({"type": "open_view", "kind": "folder", "path": "dir", "id": "dv"}),
    )
    .await;
    assert_eq!(r["created"], true, "{r}");
    let mut patch = Map::new();
    patch.insert("bridge".into(), json!(""));
    update(&k, &AgentId::from("dv"), patch);
    let r = ask(&k, "dv", json!({"type": "list"})).await;
    assert_eq!(
        (&r["reason"], &r["arg"]),
        (&json!("bad_arg"), &json!("bridge")),
        "{r}"
    );
    assert!(r.get("files").is_none(), "{r}");
}

/// A disk that does not answer holds up the call that asked it, and no other: with one
/// thread for every agent, a bridge that waits on the disk still answers the next call.
#[cfg(unix)]
#[tokio::test]
async fn a_disk_that_does_not_answer_holds_up_no_other_call() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = mk(&tmp).await;
    let stuck = fantastic_fs::test_support::Stuck::at(served(&tmp).join("stuck"));
    let k2 = Arc::clone(&k);
    let waits = tokio::spawn(async move {
        ask(
            &k2,
            "fb",
            json!({"type": "write_stream", "path": "stuck", "truncate": true}),
        )
        .await
    });
    tokio::task::yield_now().await;
    let r = ask(&k, "fb", json!({"type": "list", "path": "."})).await;
    assert!(r["files"].is_array(), "{r}");
    assert!(!waits.is_finished(), "the write did not wait on the disk");
    assert!(stuck.free(), "the answer came only once the disk did");
    waits.await.unwrap();
}
