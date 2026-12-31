//! Unit tests for this bundle crate.

use super::*;
use tempfile::TempDir;

// ─── the kernel_state LOADER: the root's own bundle ──────────────────
//
// The root frame (`persistence`, `guid`, `self_extension`) lives in this bundle's `reflect_root_extra`, not the
// kernel, so the texts and their tests live together here.

use fantastic_kernel::bootstrap::{bootstrap, BootstrapOptions};
use fantastic_kernel::{BundleRegistry, Item, Kernel};
use serde_json::json;
use std::sync::Arc;

/// An installed bundle that declares no verbs: the agents these tests create
/// (`create_agent` refuses a handler that is not installed).
struct Noop;

#[async_trait]
impl Handler for Noop {
    type Call = fantastic_kernel::test_support::NoCall;
    fn name(&self) -> &str {
        "noop"
    }
    fn man(&self) -> &'static str {
        "A test stand-in."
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
        _kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        Ok(Some(json!({"ok": true})))
    }
}

/// Register the loader and the bundles the tests create agents of.
fn registry() -> BundleRegistry {
    let mut reg = BundleRegistry::new();
    reg.register(HANDLER_MODULE, KernelStateBundle::default());
    reg.register("file_bridge.tools", Noop);
    reg
}

/// A disk kernel at `tmp` whose root is the real `kernel_state` loader.
fn booted(tmp: &TempDir) -> Arc<Kernel> {
    let reg = registry();
    bootstrap(
        reg,
        BootstrapOptions::daemon(tmp.path().join(".fantastic"), tmp.path()),
    )
    .expect("boot")
    .kernel
}

async fn root_reflect(kernel: &Arc<Kernel>, payload: serde_json::Value) -> serde_json::Value {
    let root = kernel.root().expect("root").id.clone();
    fantastic_kernel::test_support::send_settled(kernel, vec![Item::new(root, payload)])
        .await
        .remove(0)
        .result
}

/// The ROOT answers `reflect` with the substrate identity even though it
/// carries a handler_module, and the loader's frame is MERGED onto it.
#[tokio::test]
async fn root_with_handler_reflects_identity() {
    let tmp = TempDir::new().unwrap();
    let kernel = booted(&tmp);
    let v = root_reflect(&kernel, json!({"type": "reflect", "tree": "none"})).await;
    assert_eq!(v["id"], json!("kernel_state"));
    assert_eq!(v["handler_module"], json!("kernel_state.tools"));
    assert_eq!(
        v["sentence"],
        json!("Fantastic kernel. Everything is reachable by sending messages to agents.")
    );
    // The verbs, rendered from the declarations: the kernel's own, the loader's, and
    // the ones every agent answers.
    let verbs = v["verbs"].as_object().expect("a verbs block");
    for name in ["create_agent", "persist_record", "reflect"] {
        assert!(verbs.contains_key(name), "{name} in {v}");
    }
    // The loader's contribution, the distilled set.
    assert!(v["persistence"].is_object());
}

/// The FULL frame's key order — persistence, guid, self_extension — appended after
/// runtime/env/version.
#[tokio::test]
async fn full_root_frame_keys_come_in_a_fixed_order() {
    let tmp = TempDir::new().unwrap();
    let kernel = booted(&tmp);
    let v = root_reflect(
        &kernel,
        json!({"type": "reflect", "detail": "full", "tree": "none"}),
    )
    .await;
    let keys: Vec<&str> = v
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .filter(|k| matches!(*k, "runtime" | "env" | "version" | "persistence" | "guid"))
        .collect();
    assert_eq!(
        keys,
        vec!["runtime", "env", "version", "persistence", "guid"],
        "{keys:?}"
    );
}

/// An unknown verb on the loader is a CODED refusal, verbatim.
#[tokio::test]
async fn unknown_type_refusal_is_verbatim() {
    let tmp = TempDir::new().unwrap();
    let kernel = booted(&tmp);
    let v = root_reflect(&kernel, json!({"type": "wat"})).await;
    // the KERNEL refuses a verb the bundle does not declare, naming what it answers
    let error = v["error"].as_str().unwrap();
    assert!(
        error.starts_with("unknown verb 'wat'; kernel_state answers: boot, shutdown, load_tree, "),
        "{error}"
    );
    assert!(error.contains("load_blob, reflect"), "{error}");
    assert_eq!(v["reason"], json!("unhandled"));
    assert_eq!(v["verb"], json!("wat"));
}

/// `load_tree` reads the subtree back and `persist_record` writes one
/// agent.yaml — the explicit verb contract a session/remote loader uses.
#[tokio::test]
async fn load_tree_persist_record_round_trip() {
    let tmp = TempDir::new().unwrap();
    let kernel = booted(&tmp);
    let root = kernel.root().expect("root").id.clone();
    let wrote = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            root.clone(),
            json!({"type": "persist_record", "record": {
                "id": "noted", "handler_module": "file_bridge.tools", "parent_id": "kernel_state"
            }}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(wrote["ok"], json!(true));
    assert!(tmp
        .path()
        .join(".fantastic/agents/noted/agent.yaml")
        .exists());

    let tree = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(root.clone(), json!({"type": "load_tree"}))],
    )
    .await
    .remove(0)
    .result;
    let recs = tree["records"].as_array().expect("records");
    assert_eq!(recs[0]["id"], json!("kernel_state"));
    assert!(recs
        .iter()
        .any(|r| r["id"] == json!("noted") && r["parent_id"] == json!("kernel_state")));

    // `forget_record` removes the dir again.
    let gone = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            root,
            json!({"type": "forget_record", "id": "noted"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(gone["ok"], json!(true));
    assert!(!tmp.path().join(".fantastic/agents/noted").exists());
}

/// `persist_record` puts a NEW record last in its parent's order, `load_tree` reads
/// the children in that order (not by name), and `forget_record` takes one out.
#[tokio::test]
async fn load_tree_reads_the_children_in_the_order_persist_record_made_them() {
    let tmp = TempDir::new().unwrap();
    let kernel = booted(&tmp);
    let send = |p: serde_json::Value| root_reflect(&kernel, p);
    for id in ["zz", "aa", "mm"] {
        let r = send(json!({"type": "persist_record", "record": {
            "id": id, "handler_module": "file_bridge.tools", "parent_id": "kernel_state"
        }}))
        .await;
        assert_eq!(r["ok"], json!(true), "{r}");
    }
    // a rewrite of a record that is there keeps its place
    send(json!({"type": "persist_record", "record": {"id": "zz", "parent_id": "kernel_state"}}))
        .await;
    let ids = |tree: serde_json::Value| -> Vec<String> {
        tree["records"]
            .as_array()
            .expect("records")
            .iter()
            .filter(|r| ["zz", "aa", "mm"].contains(&r["id"].as_str().unwrap_or("")))
            .map(|r| r["id"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(
        ids(send(json!({"type": "load_tree"})).await),
        ["zz", "aa", "mm"]
    );
    send(json!({"type": "forget_record", "id": "zz"})).await;
    let order = std::fs::read_to_string(
        tmp.path()
            .join(".fantastic")
            .join(fantastic_kernel::persistence::ORDER_FILE),
    )
    .unwrap();
    assert!(!fantastic_kernel::persistence::parse_order(&order).contains(&"zz".to_string()));
    assert_eq!(ids(send(json!({"type": "load_tree"})).await), ["aa", "mm"]);
}

/// In a dir with NO order file (a tree written before the loader kept the order),
/// `persist_record` puts a new record behind the children already there.
#[tokio::test]
async fn persist_record_in_a_tree_with_no_order_file_puts_the_new_record_last() {
    let tmp = TempDir::new().unwrap();
    let kernel = booted(&tmp);
    let send = |p: serde_json::Value| root_reflect(&kernel, p);
    for id in ["zz", "aa"] {
        send(json!({"type": "persist_record", "record": {
            "id": id, "handler_module": "file_bridge.tools", "parent_id": "kernel_state"
        }}))
        .await;
    }
    std::fs::remove_file(
        tmp.path()
            .join(".fantastic")
            .join(fantastic_kernel::persistence::ORDER_FILE),
    )
    .unwrap();
    send(json!({"type": "persist_record", "record": {
        "id": "mm", "handler_module": "file_bridge.tools", "parent_id": "kernel_state"
    }}))
    .await;
    let tree = send(json!({"type": "load_tree"})).await;
    let ids: Vec<&str> = tree["records"]
        .as_array()
        .expect("records")
        .iter()
        .filter_map(|r| r["id"].as_str())
        .filter(|i| ["zz", "aa", "mm"].contains(i))
        .collect();
    assert_eq!(ids, ["aa", "zz", "mm"]);
}

/// The ROOT loader's tree is hydrated at boot, so no
/// AGENT writes it — not a sibling's record, not its own. The operator still does.
#[tokio::test]
async fn the_root_loader_refuses_record_verbs_from_an_agent() {
    let tmp = TempDir::new().unwrap();
    let kernel = booted(&tmp);
    let root = kernel.root().expect("root").id.clone();
    // NAMED grants, so the LOADER's own guard is what answers, not the gate.
    let made = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            root.clone(),
            json!({"type": "create_agent", "parent_id": root.0, "id": "someone",
                   "handler_module": "file_bridge.tools",
                   "can": {root.0.clone(): {"call": ["persist_record", "forget_record"]}}}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(made["id"], json!("someone"), "{made}");
    for payload in [
        json!({"type": "persist_record", "record": {"id": "noted", "parent_id": "kernel_state"}}),
        json!({"type": "forget_record", "id": "noted"}),
    ] {
        let out = fantastic_kernel::test_support::as_agent(AgentId::from("someone"), {
            let kernel = Arc::clone(&kernel);
            let root = root.clone();
            async move {
                fantastic_kernel::test_support::send_settled(
                    &kernel,
                    vec![Item::new(root, payload)],
                )
                .await
                .remove(0)
                .result
            }
        })
        .await;
        assert_eq!(out["reason"], json!("unauthorized"), "{out}");
        assert!(
            out["error"]
                .as_str()
                .unwrap_or("")
                .contains("only by the operator"),
            "{out}"
        );
    }
    assert!(!tmp.path().join(".fantastic/agents/noted").exists());
}

/// The blob verbs are the LOADER's now — a bare kernel verb set no longer
/// answers them, and the loader's refusals are the bare `{error}` shape.
#[tokio::test]
async fn blob_verbs_are_the_loaders_and_refuse_with_a_bare_error() {
    let tmp = TempDir::new().unwrap();
    let kernel = booted(&tmp);
    let root = kernel.root().expect("root").id.clone();
    let v = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            root.clone(),
            json!({"type": "persist_blob", "name": "x.yaml", "content": "a"}),
        )],
    )
    .await
    .remove(0)
    .result;
    // a missing argument is refused by the kernel, by name, from the declaration
    assert_eq!(
        v["error"],
        json!("persist_blob: missing argument 'agent_id'")
    );
    assert_eq!(v["reason"], json!("missing_arg"), "{v}");
    assert_eq!(v["arg"], json!("agent_id"), "{v}");

    let v = fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(
            root.clone(),
            json!({"type": "persist_blob", "agent_id": "kernel_state", "name": "agent.yaml", "content": "a"}),
        )])
        .await
        .remove(0)
        .result;
    assert_eq!(
        v["error"],
        json!("persist_blob: name must be a name other than a kernel-managed file")
    );

    let v = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            root,
            json!({"type": "load_blob", "agent_id": "kernel_state", "name": "x.yaml"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(
        v["error"],
        json!("load_blob: no store wired — persistence not available")
    );
}

/// The catalog NAME is the entry-point name (`kernel_state`), not the
/// module path: `reflect bundles=all|ids`, its `bundles_next` cursor and the AI
/// prompt all carry it.
#[test]
fn the_catalog_name_is_the_entry_point_name() {
    assert_eq!(Handler::name(&KernelStateBundle::default()), "kernel_state");
    assert_eq!(HANDLER_MODULE, "kernel_state.tools");
}

/// Build a host agent + a SESSION loader (a `kernel_state` child with a `root`
/// meta) on `kernel`, the shape a web canvas session opens.
async fn open_session(kernel: &Arc<Kernel>, sess_root: &std::path::Path) {
    let root = kernel.root().expect("root").id.clone();
    for (id, parent, extra) in [
        ("web", root.0.as_str(), json!({})),
        ("sess", "web", json!({"root": sess_root.to_string_lossy()})),
    ] {
        let mut payload = json!({
            "type": "create_agent", "parent_id": parent,
            "handler_module": HANDLER_MODULE, "id": id, "watch": false,
        });
        for (k, v) in extra.as_object().unwrap() {
            payload[k] = v.clone();
        }
        let r = fantastic_kernel::test_support::send_settled(
            kernel,
            vec![Item::new(root.clone(), payload)],
        )
        .await
        .remove(0)
        .result;
        assert_eq!(r["id"], json!(id), "{r}");
        fantastic_kernel::test_support::send_settled(
            kernel,
            vec![Item::new(AgentId::from(id), json!({"type": "boot"}))],
        )
        .await;
    }
}

/// §6–7 (`_resolve_path` and `_boot` fixes): a session loader
/// writes NO record of its own under its root, a record it persists nests
/// directly under its own root (the parent chain stops at the LOADER, not at the
/// kernel root through `web`), and after a restart `load_tree` returns it.
#[tokio::test]
async fn a_session_loader_persists_a_canvas_that_survives_a_restart() {
    let tmp = TempDir::new().unwrap();
    let sess_root = tmp.path().join(".fantastic/web/s1");

    // ── life 1 ─────────────────────────────────────────────────────────
    let kernel = booted(&tmp);
    open_session(&kernel, &sess_root).await;
    assert!(
        !sess_root.join("agent.yaml").exists(),
        "the session's record lives in the host tree only"
    );
    for (id, parent) in [("canvas", "sess"), ("term1", "canvas")] {
        let r = fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(
                AgentId::from("sess"),
                json!({"type": "persist_record", "record": {
                    "id": id, "handler_module": "canvas.tools", "parent_id": parent,
                }}),
            )],
        )
        .await
        .remove(0)
        .result;
        assert_eq!(r["ok"], json!(true), "{r}");
    }
    let canvas = sess_root.join("agents/canvas/agent.yaml");
    assert!(
        canvas.is_file(),
        "under the LOADER's root, not the host chain"
    );
    assert!(sess_root
        .join("agents/canvas/agents/term1/agent.yaml")
        .is_file());
    assert!(
        !sess_root.join("agents/web").exists(),
        "the host chain is not joined in"
    );
    kernel.shutdown().await;
    fantastic_kernel::bootstrap::shutdown(&tmp.path().join(".fantastic")).unwrap();
    drop(kernel);

    // ── life 2: a fresh kernel, the session re-opened on the same root ────
    let kernel = booted(&tmp);
    open_session(&kernel, &sess_root).await;
    let tree = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("sess"),
            json!({"type": "load_tree"}),
        )],
    )
    .await
    .remove(0)
    .result;
    let recs = tree["records"].as_array().expect("records");
    let ids: Vec<&str> = recs.iter().filter_map(|r| r["id"].as_str()).collect();
    assert_eq!(ids, ["sess", "canvas", "term1"], "{tree}");
    assert_eq!(recs[1]["parent_id"], json!("sess"));
    assert_eq!(recs[2]["parent_id"], json!("canvas"));
    kernel.shutdown().await;
    fantastic_kernel::bootstrap::shutdown(&tmp.path().join(".fantastic")).unwrap();
}

/// Records nested under a federated record.
#[path = "tests_nested_records.rs"]
mod nested_records;

/// Meta bundles: a yaml over a compiled base.
#[path = "tests_meta_bundles.rs"]
mod meta_bundles;

// ─── loud persistence ──────────────────────────────────────────────────

/// A kernel with the root loader AND the real file_bridge, NOT yet booted.
fn with_file(tmp: &TempDir) -> Arc<Kernel> {
    let mut reg = BundleRegistry::new();
    reg.register(HANDLER_MODULE, KernelStateBundle::default());
    reg.register("file_bridge.tools", fantastic_file::FileBundle::default());
    bootstrap(
        reg,
        BootstrapOptions::daemon(tmp.path().join(".fantastic"), tmp.path()),
    )
    .expect("boot")
    .kernel
}

async fn make_store(kernel: &Arc<Kernel>, extra: serde_json::Value) {
    let mut create = json!({
        "type": "create_agent", "parent_id": "kernel", "id": "store",
        "handler_module": "file_bridge.tools", "root": ".fantastic",
        "allow": ["."],
    });
    for (k, v) in extra.as_object().unwrap() {
        create[k] = v.clone();
    }
    let r = root_reflect(kernel, create).await;
    assert_eq!(r["id"], json!("store"), "{r}");
    // the root names it: the one way a loader has a store
    let r = root_reflect(
        kernel,
        json!({"type": "update_agent", "id": "kernel_state", "store_id": "store"}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
}

async fn boot_root(kernel: &Arc<Kernel>) {
    let root = kernel.root().expect("root").id.clone();
    fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(root, json!({"type": "boot"}))],
    )
    .await;
}

async fn persistence_of(kernel: &Arc<Kernel>) -> serde_json::Value {
    root_reflect(kernel, json!({"type": "reflect", "tree": "none"})).await["persistence"].clone()
}

/// The named store whose `allow` does not expose the records is reported at
/// boot: no provider, and `persistence.error` names the store and the paths.
#[tokio::test]
async fn a_store_that_does_not_expose_the_records_is_loud_at_boot() {
    let tmp = TempDir::new().unwrap();
    let kernel = with_file(&tmp);
    make_store(&kernel, json!({"allow": ["data"]})).await;
    boot_root(&kernel).await;
    let p = persistence_of(&kernel).await;
    assert_eq!(p["provider"], serde_json::Value::Null, "{p}");
    assert_eq!(p["error"]["store"], json!("store"), "{p}");
    assert!(
        p["error"]["path"].as_str().unwrap().contains("agent.yaml"),
        "{p}"
    );
}

/// A refused write is loud, and clears once a write lands again.
#[tokio::test]
async fn a_refused_write_is_loud_and_clears_when_writes_land() {
    let tmp = TempDir::new().unwrap();
    let kernel = with_file(&tmp);
    make_store(&kernel, json!({"readonly": true})).await;
    boot_root(&kernel).await;
    assert_eq!(persistence_of(&kernel).await, json!({"provider": "store"}));
    let made = root_reflect(
        &kernel,
        json!({"type": "create_agent", "parent_id": "kernel", "id": "probe",
               "handler_module": "file_bridge.tools", "allow": ["."]}),
    )
    .await;
    assert_eq!(made["id"], json!("probe"), "{made}");
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let p = persistence_of(&kernel).await;
    assert_eq!(p["provider"], serde_json::Value::Null, "{p}");
    assert_eq!(p["error"]["store"], json!("store"), "{p}");
    assert!(
        p["error"]["error"].as_str().unwrap().contains("readonly"),
        "{p}"
    );
    // the operator fixes the store; the next write (its own updated record)
    // lands and the error clears
    let mut patch = Map::new();
    patch.insert("readonly".to_string(), json!(false));
    fantastic_kernel::test_support::update(&kernel, &AgentId::from("store"), patch);
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(persistence_of(&kernel).await, json!({"provider": "store"}));
    assert!(tmp
        .path()
        .join(".fantastic/agents/store/agent.yaml")
        .exists());
}

/// The `Root(workdir, _root(agent))` clamp on every loader record verb: a
/// session loader whose `root` lies OUTSIDE the running dir raises the clamp's
/// ValueError — boot (the anchor write), `load_tree`, a `persist_record` of a
/// record that is not live and `forget_record` alike — and nothing is written or
/// removed out there. A relative `root` resolves under the running dir, never
/// the process cwd.
#[tokio::test]
async fn loader_record_verbs_are_clamped_to_the_running_dir() {
    let tmp = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    let kernel = booted(&tmp);
    let root = kernel.root().expect("root").id.clone();
    let out_root = outside.path().to_string_lossy().into_owned();
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            root.clone(),
            json!({"type": "create_agent", "parent_id": root.0, "id": "far",
                   "handler_module": HANDLER_MODULE, "watch": false, "root": out_root}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["id"], "far", "{r}");
    let escape = format!(
        "ValueError: fs: root {} escapes the running dir",
        fantastic_bundle::quote_str(&out_root)
    );
    for payload in [
        json!({"type": "load_tree"}),
        json!({"type": "persist_record", "record": {"id": "ghost", "parent_id": "far"}}),
        json!({"type": "forget_record", "id": "ghost"}),
    ] {
        let out = fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(AgentId::from("far"), payload.clone())],
        )
        .await
        .remove(0);
        assert_eq!(
            out.status,
            fantastic_kernel::Status::Failed,
            "{payload}: {out:?}"
        );
        assert_eq!(out.result["error"], json!(escape), "{payload}");
    }
    assert!(
        std::fs::read_dir(outside.path()).unwrap().next().is_none(),
        "nothing may land outside the running dir"
    );

    // A RELATIVE root resolves under the running dir.
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            root.clone(),
            json!({"type": "create_agent", "parent_id": root.0, "id": "near",
                   "handler_module": HANDLER_MODULE, "watch": false, "root": ".fantastic/near"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["id"], "near", "{r}");
    let out = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from("near"), json!({"type": "boot"}))],
    )
    .await
    .remove(0);
    assert_ne!(out.status, fantastic_kernel::Status::Failed, "{out:?}");
    assert!(!tmp.path().join(".fantastic/near/agent.yaml").exists());
    // reflect reports the root as written.
    let reflect = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from("near"), json!({"type": "reflect"}))],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(reflect["root"], ".fantastic/near");
}

/// `write_record` writes the record, and a write that fails RAISES.
#[tokio::test]
async fn persist_record_writes_the_record_and_raises_on_a_failed_write() {
    let tmp = TempDir::new().unwrap();
    let kernel = booted(&tmp);
    let root = kernel.root().expect("root").id.clone();
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            root.clone(),
            json!({"type": "persist_record", "record": {
                "id": "seeded", "handler_module": HANDLER_MODULE, "parent_id": "kernel_state"
            }}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["ok"], json!(true), "{r}");
    let dir = tmp.path().join(".fantastic/agents/seeded");
    assert!(dir.join("agent.yaml").is_file());

    // `agent.yaml` is a DIRECTORY: the atomic rename onto it fails — raised.
    std::fs::create_dir_all(tmp.path().join(".fantastic/agents/blocked/agent.yaml/x")).unwrap();
    let out = fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(
            root.clone(),
            json!({"type": "persist_record", "record": {"id": "blocked", "parent_id": "kernel_state"}}),
        )])
        .await
        .remove(0);
    assert_eq!(out.status, fantastic_kernel::Status::Failed, "{out:?}");
    assert!(
        out.result["error"].as_str().unwrap().contains("Errno"),
        "{out:?}"
    );
}

/// A session loader's `load_tree` is rooted at its LIVE record — a stale
/// `<root>/agent.yaml` left by an older build is ignored, and the children
/// under `agents/` come back parented to the loader.
#[tokio::test]
async fn load_tree_is_rooted_at_the_live_session_record() {
    let tmp = TempDir::new().unwrap();
    let kernel = booted(&tmp);
    let root = kernel.root().expect("root").id.clone();
    let sess = tmp.path().join(".fantastic/web/s9");
    std::fs::create_dir_all(sess.join("agents/canvas")).unwrap();
    std::fs::write(sess.join("agents/canvas/agent.yaml"), "id: canvas\n").unwrap();
    std::fs::write(sess.join("agent.yaml"), "id: stale\n").unwrap();
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            root.clone(),
            json!({"type": "create_agent", "parent_id": root.0, "id": "s9",
                   "handler_module": HANDLER_MODULE, "watch": false,
                   "root": sess.to_string_lossy()}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["id"], "s9", "{r}");
    let tree = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from("s9"), json!({"type": "load_tree"}))],
    )
    .await
    .remove(0)
    .result;
    let recs = tree["records"].as_array().expect("records");
    assert_eq!(recs.len(), 2, "{tree}");
    assert_eq!(recs[0]["id"], "s9", "{tree}");
    assert_eq!(recs[0]["watch"], false, "the live record: {tree}");
    assert_eq!(
        recs[1],
        json!({"id": "canvas", "parent_id": "s9"}),
        "{tree}"
    );
}

/// A state folder with `..` folds the same on both sides, so the root loader
/// reads its DISK record, not the live one.
#[tokio::test]
async fn load_tree_reads_the_disk_root_record_when_the_state_folder_has_dotdot() {
    let tmp = TempDir::new().unwrap();
    let work = tmp.path().join("w");
    std::fs::create_dir_all(&work).unwrap();
    let state = work.join("../x/.fantastic");
    let mut reg = BundleRegistry::new();
    reg.register(HANDLER_MODULE, KernelStateBundle::default());
    let kernel = bootstrap(reg, BootstrapOptions::daemon(&state, &work))
        .expect("boot")
        .kernel;
    let yaml = tmp.path().join("x/.fantastic/agent.yaml");
    let mut text = std::fs::read_to_string(&yaml).unwrap();
    text.push_str("display_name: on disk\n");
    std::fs::write(&yaml, text).unwrap();
    let tree = root_reflect(&kernel, json!({"type": "load_tree"})).await;
    let recs = tree["records"].as_array().expect("records");
    assert_eq!(recs[0]["id"], "kernel_state", "{tree}");
    assert_eq!(recs[0]["display_name"], "on disk", "{tree}");
}

/// `persist_record` runs `_guard_parent_chain` on a non-None
/// `parent_id` (a non-string is `bad_arg`), and `forget_record` with a truthy
/// non-string id is the id guard's `bad_arg`, not `missing_arg`.
#[tokio::test]
async fn loader_verbs_refuse_non_string_ids() {
    let tmp = TempDir::new().unwrap();
    let kernel = booted(&tmp);
    let root = kernel.root().expect("root").id.clone();
    for (payload, arg) in [
        (
            json!({"type": "persist_record", "record": {"id": "x1", "parent_id": 5}}),
            "record.parent_id",
        ),
        (json!({"type": "forget_record", "id": 5}), "id"),
    ] {
        let r = fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(root.clone(), payload.clone())],
        )
        .await
        .remove(0)
        .result;
        assert_eq!(r["reason"], "bad_arg", "{payload}: {r}");
        assert_eq!(r["arg"], arg, "{payload}: {r}");
    }
    assert!(!tmp.path().join(".fantastic/agents/x1").exists());
}

/// The declaration covers a missing id: the call is refused by the loader's own entry,
/// by name, before any verb fn runs.
#[tokio::test]
async fn loader_verbs_refuse_a_missing_id_by_their_declaration() {
    let tmp = TempDir::new().unwrap();
    let kernel = booted(&tmp);
    let root = kernel.root().expect("root").id.clone();
    for (payload, arg) in [
        (
            json!({"type": "persist_record", "record": {"note": "no id"}}),
            "record.id",
        ),
        (json!({"type": "persist_record"}), "record"),
        (json!({"type": "forget_record"}), "id"),
        (
            json!({"type": "persist_blob", "agent_id": "a", "name": "n"}),
            "content",
        ),
        (json!({"type": "load_blob", "agent_id": "a"}), "name"),
    ] {
        let r = fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(root.clone(), payload.clone())],
        )
        .await
        .remove(0)
        .result;
        assert_eq!(r["reason"], "missing_arg", "{payload}: {r}");
        assert_eq!(r["arg"], arg, "{payload}: {r}");
    }
    assert!(!tmp.path().join(".fantastic/agents/note").exists());
}

/// `_find_store(agent)` searches THE ADDRESSED LOADER's subtree for a
/// store rooted at ITS `_root(agent)`: a session loader with no store of its
/// own answers the blob verbs "no store wired", and a watching session loader
/// persists nothing through the ROOT's store — every record is written once.
#[tokio::test]
async fn a_session_loader_never_writes_through_the_roots_store() {
    let tmp = TempDir::new().unwrap();
    let kernel = with_file(&tmp);
    boot_root(&kernel).await;
    make_store(&kernel, json!({})).await;
    let root = kernel.root().expect("root").id.clone();
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            root.clone(),
            json!({"type": "create_agent", "parent_id": root.0, "id": "sess",
                   "handler_module": HANDLER_MODULE, "root": ".fantastic/web/s1"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["id"], "sess", "{r}");
    fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from("sess"), json!({"type": "boot"}))],
    )
    .await;
    // The blob verbs: the session loader has no store; the root has one.
    let blob =
        json!({"type": "persist_blob", "agent_id": "sess", "name": "n.yaml", "content": "x"});
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from("sess"), blob.clone())],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(
        r["error"], "persist_blob: no store wired — persistence not available",
        "{r}"
    );
    let r =
        fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(root.clone(), blob)])
            .await
            .remove(0)
            .result;
    assert_eq!(r["ok"], true, "{r}");
    // One record write per created agent — the session loader's writer found
    // no store of its own and wrote nothing. A store write is kernel bookkeeping
    // (no call row), so it is counted off the store's traffic events.
    let seen: Arc<std::sync::Mutex<Vec<Value>>> = Arc::default();
    let sink = Arc::clone(&seen);
    kernel.add_state_subscriber(Arc::new(move |ev: &Value, _body| {
        if ev["agent_id"] == "store" && ev["kind"] == "send" {
            sink.lock().unwrap().push(ev["payload"].clone());
        }
    }));
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            root.clone(),
            json!({"type": "create_agent", "parent_id": root.0, "id": "plain",
                   "handler_module": "file_bridge.tools"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["id"], "plain", "{r}");
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let writes = seen
        .lock()
        .unwrap()
        .iter()
        .filter(|p| {
            p["type"] == "write_stream"
                && p["path"]
                    .as_str()
                    .is_some_and(|p| p.starts_with("agents/plain/agent.yaml.tmp."))
        })
        .count();
    assert_eq!(writes, 1, "the record was written by more than one loader");
}

/// The loader reflect reports the root as written: with no `root` meta that is
/// the agent's own address RELATIVE to the running dir.
#[tokio::test]
async fn a_loader_without_a_root_reflects_its_relative_address() {
    let tmp = TempDir::new().unwrap();
    let kernel = booted(&tmp);
    let root = kernel.root().expect("root").id.clone();
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            root.clone(),
            json!({"type": "create_agent", "parent_id": root.0, "id": "inner",
                   "handler_module": HANDLER_MODULE, "watch": false}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["id"], "inner", "{r}");
    let reflect = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("inner"),
            json!({"type": "reflect"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(reflect["root"], "agents/inner");
}

/// For a `root` meta, reflect reports `str(Path(r))`: an ABSOLUTE
/// meta is reported absolute — even one inside the running dir — normalized the
/// way `Path` prints it (no `.` segment, no doubled or trailing separator).
#[tokio::test]
async fn a_loader_with_an_absolute_root_meta_reflects_it_as_given() {
    let tmp = TempDir::new().unwrap();
    let kernel = booted(&tmp);
    let root = kernel.root().expect("root").id.clone();
    let base = tmp.path().to_string_lossy().into_owned();
    let given = format!("{base}/./.fantastic//abs/");
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            root.clone(),
            json!({"type": "create_agent", "parent_id": root.0, "id": "abs",
                   "handler_module": HANDLER_MODULE, "watch": false, "root": given}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["id"], "abs", "{r}");
    let reflect = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from("abs"), json!({"type": "reflect"}))],
    )
    .await
    .remove(0)
    .result;
    let want = fantastic_bundle::as_posix(std::path::Path::new(&format!("{base}/.fantastic/abs")));
    assert_eq!(reflect["root"], json!(want));
}

/// With no `root` meta the reflect shows the agent's address relative to the
/// running dir; a kernel WITHOUT a running dir has none to show, and the
/// reflect RAISES (a `RuntimeError` text) instead of leaking a raw path.
#[tokio::test]
async fn a_loader_without_a_root_in_a_kernel_with_no_running_dir_raises() {
    let mut reg = BundleRegistry::new();
    reg.register(HANDLER_MODULE, KernelStateBundle::default());
    let kernel = bootstrap(reg, BootstrapOptions::in_memory())
        .expect("boot")
        .kernel;
    let root = kernel.root().expect("root").id.clone();
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            root.clone(),
            json!({"type": "create_agent", "parent_id": root.0, "id": "inner",
                   "handler_module": HANDLER_MODULE, "watch": false}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["id"], "inner", "{r}");
    let out = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("inner"),
            json!({"type": "reflect"}),
        )],
    )
    .await
    .remove(0);
    assert_eq!(out.status, fantastic_kernel::Status::Failed, "{out:?}");
    assert_eq!(
        out.result["error"],
        json!("RuntimeError: an in-memory kernel has no state folder"),
        "{out:?}"
    );

    // A `root` meta needs no running dir: it is reported as given.
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            root.clone(),
            json!({"type": "create_agent", "parent_id": root.0, "id": "absmem",
                   "handler_module": HANDLER_MODULE, "watch": false, "root": "/srv/state"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["id"], "absmem", "{r}");
    let reflect = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("absmem"),
            json!({"type": "reflect"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(reflect["root"], "/srv/state");
}

/// The loader's unknown type, as TEXT — key order is
/// part of the wire (`preserve_order`) and `Value` equality ignores it.
#[tokio::test]
async fn unknown_type_wire_shape_is_byte_exact() {
    let tmp = TempDir::new().unwrap();
    let kernel = booted(&tmp);
    let answers = "boot, shutdown, load_tree, persist_record, forget_record, persist_blob, \
                   load_blob, reflect";
    for verb in ["wat", "it's"] {
        let v = root_reflect(&kernel, json!({"type": verb})).await;
        let want = json!({
            "error": format!("unknown verb {}; kernel_state answers: {answers}",
                fantastic_bundle::quote_str(verb)),
            "reason": "unhandled",
            "hint": "reflect kernel_state tier=detailed lists each verb's arguments",
            "verb": verb,
        });
        assert_eq!(
            serde_json::to_string(&v).unwrap(),
            serde_json::to_string(&want).unwrap(),
            "{verb}"
        );
    }
    // `shutdown` is a verb this bundle declares; the record writer lands in its hook
    let v = root_reflect(&kernel, json!({"type": "shutdown"})).await;
    assert!(v.is_null(), "{v}");
}

/// A loader whose `root` is `@state/sub` keeps its records under the
/// state folder, wherever that folder is relative to the work folder.
#[tokio::test]
async fn a_loader_at_a_state_subfolder_writes_under_the_state_folder() {
    let tmp = TempDir::new().unwrap();
    let (s, w) = (tmp.path().join("far/s"), tmp.path().join("w"));
    std::fs::create_dir_all(&w).unwrap();
    let mut reg = BundleRegistry::new();
    reg.register(HANDLER_MODULE, KernelStateBundle::default());
    let kernel = bootstrap(reg, BootstrapOptions::daemon(&s, &w))
        .expect("boot")
        .kernel;
    let root = kernel.root().expect("root").id.clone();
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            root.clone(),
            json!({"type": "create_agent", "parent_id": root.0, "id": "page",
                   "handler_module": HANDLER_MODULE, "watch": false, "root": "@state/sub"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["id"], "page", "{r}");
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("page"),
            json!({"type": "persist_record", "record": {
                "id": "canvas", "handler_module": "canvas.tools", "parent_id": "page",
            }}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["ok"], json!(true), "{r}");
    assert!(s.join("sub/agents/canvas/agent.yaml").is_file());
    assert!(!w.join("sub").exists());
    kernel.shutdown().await;
    fantastic_kernel::bootstrap::shutdown(&s).unwrap();
}

/// A loader folder is checked against the state folder: a `root` that is not
/// inside it is refused, even when it is inside the work folder's parent.
#[tokio::test]
async fn a_loader_root_outside_the_state_folder_is_refused() {
    let tmp = TempDir::new().unwrap();
    let kernel = booted(&tmp);
    let root = kernel.root().expect("root").id.clone();
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            root.clone(),
            json!({"type": "create_agent", "parent_id": root.0, "id": "out",
                   "handler_module": HANDLER_MODULE, "watch": false, "root": "../out"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["id"], "out", "{r}");
    let out = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("out"),
            json!({"type": "load_tree"}),
        )],
    )
    .await
    .remove(0);
    assert_eq!(out.status, fantastic_kernel::Status::Failed, "{out:?}");
    let text = out.result["error"].as_str().unwrap_or_default();
    assert!(text.contains("escapes"), "{out:?}");
    fantastic_kernel::bootstrap::shutdown(&tmp.path().join(".fantastic")).unwrap();
}

/// The bundle's resource file loads, and every call names a key it holds with
/// exactly its parameters (#760).
#[test]
fn the_refusal_texts_match_their_calls() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let problems = fantastic_kernel::refusal::check::check_sources(&TEXTS, &root);
    assert!(problems.is_empty(), "{problems:#?}");
}

/// No refusal prose stays inline in the bundle's error calls (#760).
#[test]
fn no_refusal_prose_stays_in_the_code() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let problems = fantastic_kernel::refusal::check::inline_prose(&root);
    assert!(problems.is_empty(), "{problems:#?}");
}

/// A record that the disk does not hand over holds up `load_tree` alone: with one thread for
/// every agent, the loader still answers the next call.
#[cfg(unix)]
#[tokio::test]
async fn a_record_the_disk_does_not_hand_over_holds_up_no_other_call() {
    let tmp = TempDir::new().unwrap();
    let kernel = booted(&tmp);
    let dir = tmp.path().join(".fantastic/agents/slow");
    std::fs::create_dir_all(&dir).unwrap();
    let stuck = fantastic_fs::test_support::Stuck::at(dir.join("agent.yaml"));
    let root = kernel.root().expect("root").id.clone();
    let (k, r) = (Arc::clone(&kernel), root.clone());
    let waits = tokio::spawn(async move {
        let item = Item::new(r, json!({"type": "load_tree"}));
        fantastic_kernel::test_support::send_settled(&k, vec![item]).await
    });
    tokio::task::yield_now().await;
    let r = root_reflect(&kernel, json!({"type": "reflect"})).await;
    assert_eq!(r["id"], json!("kernel_state"), "{r}");
    assert!(!waits.is_finished(), "the load did not wait on the disk");
    assert!(stuck.free(), "the answer came only once the disk did");
    waits.await.unwrap();
}

/// Records made at the same moment each take a place in their folder's order file.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn records_written_at_once_are_all_in_the_order() {
    let tmp = TempDir::new().unwrap();
    let kernel = booted(&tmp);
    let root = kernel.root().expect("root").id.clone();
    let made = (0..24).map(|i| {
        let record = json!({"id": format!("r{i}"), "handler_module": "file_bridge.tools",
                            "parent_id": "kernel_state"});
        let item = Item::new(
            root.clone(),
            json!({"type": "persist_record", "record": record}),
        );
        let k = Arc::clone(&kernel);
        tokio::spawn(
            async move { fantastic_kernel::test_support::send_settled(&k, vec![item]).await },
        )
    });
    for m in made.collect::<Vec<_>>() {
        assert_eq!(m.await.unwrap()[0].result["ok"], json!(true));
    }
    let order = std::fs::read_to_string(tmp.path().join(".fantastic/children.yaml")).unwrap();
    for i in 0..24 {
        assert!(
            order.lines().any(|l| l.ends_with(&format!(" r{i}"))),
            "r{i} in {order}"
        );
    }
}

/// The view (#1464) reads this agent's reflect whole.
#[test]
fn renderer_is_declared() {
    let src = Handler::renderer(&KernelStateBundle::default(), &Map::new()).expect("a renderer");
    assert!(src.contains("export const mount = (ctx)"), "{src}");
    assert!(src.contains("args: { detail: \"full\" }"), "{src}");
}
