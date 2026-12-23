//! Issue #305: a refused or not-found path names the root and the relative form.

use super::*;
use fantastic_kernel::{Agent, Item};
use serde_json::json;

/// A disk kernel whose state folder is `tmp/s` and work folder `tmp/w`, with a
/// bridge `b_<n>` per `(name, root)`.
async fn two_folder_kernel(tmp: &tempfile::TempDir, roots: &[(&str, &str)]) -> Arc<Kernel> {
    let (s, w) = (tmp.path().join("s"), tmp.path().join("w"));
    std::fs::create_dir_all(&s).unwrap();
    std::fs::create_dir_all(&w).unwrap();
    let mut kernel = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
        state_dir: s.clone(),
        work_dir: w,
    });
    kernel
        .bundles
        .register(HANDLER_MODULE, FileBundle::default());
    let kernel = Arc::new(kernel);
    let root = Agent::new(
        AgentId::from("kernel_state"),
        None,
        None,
        Map::new(),
        s,
        false,
    );
    fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
    kernel.set_root(root);
    for (name, root) in roots {
        let r = fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(
                AgentId::from("kernel_state"),
                json!({"type": "create_agent", "parent_id": "kernel",
                       "handler_module": HANDLER_MODULE, "id": name, "root": root, "allow": ["."]}),
            )],
        )
        .await
        .remove(0)
        .result;
        assert_eq!(r["id"], *name, "{r}");
    }
    kernel
}

async fn ask(kernel: &Arc<Kernel>, to: &str, payload: Value) -> Value {
    fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(AgentId::from(to), payload)],
    )
    .await
    .remove(0)
    .result
}

fn first_line(r: &Value) -> Option<String> {
    r["lines"][0]["text"].as_str().map(str::to_string)
}

#[tokio::test]
async fn state_self_and_work_roots_resolve_by_the_rule() {
    let tmp = tempfile::TempDir::new().unwrap();
    let kernel = two_folder_kernel(
        &tmp,
        &[("in_state", "@state"), ("in_work", "."), ("mine", "@self")],
    )
    .await;
    std::fs::write(tmp.path().join("s/a.txt"), "state side\n").unwrap();
    std::fs::write(tmp.path().join("w/b.txt"), "work side\n").unwrap();
    let own = kernel.resolve_target("mine").unwrap().root_path.clone();
    std::fs::create_dir_all(&own).unwrap();
    std::fs::write(own.join("x.txt"), "own side\n").unwrap();

    let r = ask(
        &kernel,
        "in_state",
        json!({"type": "read", "path": "a.txt"}),
    )
    .await;
    assert_eq!(first_line(&r).as_deref(), Some("state side"), "{r}");
    let r = ask(&kernel, "in_work", json!({"type": "read", "path": "b.txt"})).await;
    assert_eq!(first_line(&r).as_deref(), Some("work side"), "{r}");
    let r = ask(&kernel, "in_work", json!({"type": "read", "path": "a.txt"})).await;
    assert!(
        first_line(&r).is_none(),
        "the work folder does not hold a.txt: {r}"
    );
    let r = ask(&kernel, "mine", json!({"type": "read", "path": "x.txt"})).await;
    assert_eq!(first_line(&r).as_deref(), Some("own side"), "{r}");

    let reflect = ask(&kernel, "in_state", json!({"type": "reflect"})).await;
    assert_eq!(
        reflect["root"],
        json!(fantastic_bundle::realpath(&tmp.path().join("s"))
            .unwrap()
            .display()
            .to_string())
    );
}

#[tokio::test]
async fn a_state_root_cannot_escape_the_state_folder() {
    let tmp = tempfile::TempDir::new().unwrap();
    let kernel = two_folder_kernel(&tmp, &[("out", "@state")]).await;
    // a write of such a root is refused; a record on disk may still hold one
    let mut patch = Map::new();
    patch.insert("root".into(), json!("@state/../w"));
    fantastic_kernel::test_support::update(&kernel, &AgentId::from("out"), patch);
    let reflect = ask(&kernel, "out", json!({"type": "reflect"})).await;
    let why = reflect["root_error"].as_str().unwrap_or_default();
    assert!(why.contains("escapes"), "{reflect}");
}

/// A `root` outside the work folder is refused where it is written, naming the folder it must
/// be in and how a start chooses another one; the record keeps the root it had, and an agent
/// of such a root is not made. A folder inside, written absolute or relative, is taken.
#[tokio::test]
async fn a_root_outside_the_work_folder_is_refused_at_the_write() {
    let tmp = tempfile::TempDir::new().unwrap();
    let kernel = two_folder_kernel(&tmp, &[("fb", "a")]).await;
    let outside = tmp.path().join("elsewhere");
    std::fs::create_dir_all(&outside).unwrap();
    let send = |payload: Value| {
        let kernel = Arc::clone(&kernel);
        async move { ask(&kernel, "kernel_state", payload).await }
    };
    let real = |p: &str| {
        fantastic_bundle::realpath(&tmp.path().join(p))
            .unwrap()
            .display()
            .to_string()
    };
    for root in [outside.display().to_string(), "../elsewhere".to_string()] {
        let r = send(json!({"type": "update_agent", "id": "fb", "root": root})).await;
        assert_eq!(r["reason"], "invalid_meta", "{r}");
        let why = r["error"].as_str().unwrap_or_default();
        for part in [
            real("w"),
            real("s"),
            "--workdir".into(),
            "--statedir".into(),
        ] {
            assert!(why.contains(&part), "{part} in {why}");
        }
        let r = send(json!({"type": "create_agent", "parent_id": "kernel", "handler_module": HANDLER_MODULE, "id": "other", "root": root})).await;
        assert_eq!(r["reason"], "invalid_meta", "{r}");
    }
    let kept = kernel.resolve_target("fb").expect("fb").record().meta;
    assert_eq!(kept["root"], "a", "a refused write changes nothing");
    for root in [tmp.path().join("w/b").display().to_string(), "b".into()] {
        let r = send(json!({"type": "update_agent", "id": "fb", "root": root})).await;
        assert_eq!(r["updated"], true, "{r}");
    }
}
