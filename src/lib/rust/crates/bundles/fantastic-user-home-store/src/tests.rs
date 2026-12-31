use std::sync::Arc;

use fantastic_kernel::agent::Agent;
use fantastic_kernel::test_support::as_agent;
use fantastic_kernel::{AgentId, Item, Kernel};
use serde_json::{json, Value};

use super::*;

fn agent(id: &str, hm: Option<&str>, parent: Option<&str>, meta: Value) -> Arc<Agent> {
    Agent::new(
        AgentId::from(id),
        hm.map(str::to_string),
        parent.map(AgentId::from),
        meta.as_object().cloned().unwrap_or_default(),
        std::path::PathBuf::new(),
        false,
    )
}

fn kernel(home: &Path) -> Arc<Kernel> {
    let mut k = Kernel::new();
    k.bundles.register(
        user_store::HANDLER_MODULE,
        user_store::UserStore::new(Ok(home.to_path_buf()), home.with_file_name("project")),
    );
    let k = Arc::new(k);
    let root = agent("kernel_state", None, None, json!({"guid": "g1"}));
    fantastic_kernel::test_support::register(&k, Arc::clone(&root));
    k.set_root(root);
    // `user` reaches `home` by position (its child); `ai` holds no line on it
    for a in ["user", "ai"] {
        fantastic_kernel::test_support::register(
            &k,
            agent(a, None, Some("kernel_state"), json!({})),
        );
    }
    fantastic_kernel::test_support::register(
        &k,
        agent(
            "home",
            Some(user_store::HANDLER_MODULE),
            Some("user"),
            json!({}),
        ),
    );
    k
}

async fn call(k: &Arc<Kernel>, from: &str, p: Value) -> Value {
    let item = Item::new(AgentId::from("home"), p);
    as_agent(
        AgentId::from(from),
        fantastic_kernel::test_support::send_settled(k, vec![item]),
    )
    .await
    .remove(0)
    .result
}

fn err(v: &Value) -> &str {
    v.get("error").and_then(Value::as_str).unwrap_or("")
}

#[tokio::test]
async fn the_lines_decide_who_is_served() {
    let td = tempfile::tempdir().unwrap();
    let home = td.path().join("home");
    let k = kernel(&home);
    // a read creates nothing on the user's disk
    assert!(call(&k, "user", json!({"type": "list"})).await["locations"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(!home.exists(), "a list must not create the home dir");
    // `ai` holds no line on `home`: the kernel refuses it.
    let r = call(&k, "ai", json!({"type": "list"})).await;
    assert!(!err(&r).is_empty(), "{r}");
}

#[tokio::test]
async fn every_verb_is_checked_by_its_declaration() {
    let td = tempfile::tempdir().unwrap();
    let k = kernel(&td.path().join("home"));
    let r = call(&k, "user", json!({"type": "zzz_nope"})).await;
    assert_eq!(r["reason"], "unhandled", "{r}");
    for v in user_store::verbs::VERBS
        .iter()
        .map(|v| v.name)
        .chain(["reflect"])
    {
        assert!(err(&r).contains(v), "{v} in {r}");
    }
    for v in user_store::verbs::VERBS {
        let r = call(&k, "user", json!({"type": v.name, "zzz_unknown": 1})).await;
        assert_eq!(
            (r["reason"].as_str(), r["arg"].as_str()),
            (Some("bad_arg"), Some("zzz_unknown")),
            "{}: {r}",
            v.name
        );
    }
    // reflect renders the declared verbs
    let r = call(&k, "user", json!({"type": "reflect"})).await;
    assert_eq!(r["handler_module"], user_store::HANDLER_MODULE, "{r}");
}

/// #845: the home store is a base bundle, beside the others in the kernel workspace, so every
/// host (the CLI, the kiosk, the team app) depends on this one crate and copies none of it.
#[test]
fn the_home_store_lives_with_the_base_bundles() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let up: Vec<&str> = dir
        .ancestors()
        .skip(1)
        .take(4)
        .filter_map(|p| p.file_name()?.to_str())
        .collect();
    assert_eq!(
        up,
        ["bundles", "crates", "rust", "lib"],
        "{}",
        dir.display()
    );
}

/// A write that failed leaves no staging file, and the next write of that file lands; one
/// left by a process killed mid-write does not keep the switch from going off (#1325).
#[tokio::test]
async fn a_failed_write_does_not_block_the_next_one() {
    let td = tempfile::tempdir().unwrap();
    let home = td.path().join("home");
    let k = kernel(&home);
    let dir = home.join("fantastics/g1");
    let file = dir.join("fantastic.yaml");
    private_dirs(&home, &dir).unwrap();
    // a folder in the file's place: the rename onto it fails
    std::fs::create_dir(&file).unwrap();
    assert!(write_private(&file, b"one").is_err());
    let names = || -> Vec<String> {
        std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect()
    };
    assert_eq!(names(), ["fantastic.yaml"], "no staging file left");
    std::fs::remove_dir(&file).unwrap();
    write_private(&file, b"guid: g1\n").unwrap();
    // what a process killed mid-write leaves
    std::fs::write(dir.join("fantastic.tmp.0badf00d"), "guid").unwrap();
    let off = json!({"type": "register_home_folder", "value": false});
    let r = call(&k, "user", off).await;
    assert_eq!(r["unstored"], true, "{r}");
    assert!(!dir.exists());
}

/// The private-file helpers refuse with the path at fault, and make nothing: a folder that is
/// not there, a file where a folder goes, a folder where the file goes.
#[test]
fn the_private_helpers_name_the_path_they_failed_on() {
    let td = tempfile::tempdir().unwrap();
    let refused = |r: Value, p: &Path| {
        assert_eq!(r["reason"], BAD_ARG, "{r}");
        let start = format!("user_home_store: {}: ", p.display());
        assert!(err(&r).starts_with(&start), "{start} in {r}");
    };
    let gone = td.path().join("gone");
    refused(private(&gone, true).unwrap_err(), &gone);
    let file = gone.join("fantastic.yaml");
    refused(write_private(&file, b"guid: g1\n").unwrap_err(), &file);
    assert_eq!(read_private(&file), Ok(None), "nothing there is no failure");
    assert!(!gone.exists());

    let home = td.path().join("home");
    private_dirs(&home, &home).unwrap();
    let taken = home.join("fantastics");
    write_private(&taken, b"mine").unwrap();
    let under = taken.join("g1");
    // the level that cannot be made, or the file standing where a folder goes
    let r = private_dirs(&home, &under).unwrap_err();
    assert_eq!(r["reason"], BAD_ARG, "{r}");
    assert!(err(&r).contains(&taken.display().to_string()), "{r}");
    assert_eq!(read_private(&taken), Ok(Some(b"mine".to_vec())));

    let folder = home.join("folder.yaml");
    private_dirs(&home, &folder).unwrap();
    refused(read_private(&folder).unwrap_err(), &folder);
}

/// A home that the disk does not hand over holds up its own `list` alone.
#[cfg(unix)]
#[tokio::test]
async fn a_home_the_disk_does_not_hand_over_holds_up_no_other_call() {
    let td = tempfile::tempdir().unwrap();
    let home = td.path().join("home");
    let k = kernel(&home);
    let dir = home.join("fantastics/other");
    private_dirs(&home, &dir).unwrap();
    let stuck = fantastic_fs::test_support::Stuck::at(dir.join("fantastic.yaml"));
    let k2 = Arc::clone(&k);
    let waits = tokio::spawn(async move { call(&k2, "user", json!({"type": "list"})).await });
    tokio::task::yield_now().await;
    let r = call(&k, "user", json!({"type": "reflect"})).await;
    assert_eq!(r["handler_module"], user_store::HANDLER_MODULE, "{r}");
    assert!(!waits.is_finished(), "the list did not wait on the disk");
    assert!(stuck.free(), "the answer came only once the disk did");
    waits.await.unwrap();
}
