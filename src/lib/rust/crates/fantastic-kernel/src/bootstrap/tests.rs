//! Unit tests for [`crate::bootstrap`].
use crate::outcome::Item;

use super::*;
use crate::Handler;
use async_trait::async_trait;
use serde_json::{json, Value};
use std::sync::Arc;
use tempfile::TempDir;

/// Register the ROOT LOADER. The root's `handler_module` is
/// `kernel_state.tools`, and its `boot` is what mints the guid, rehydrates the
/// ledger, starts the pump and subscribes the record writer — so a test that
/// wants any of that boots the real bundle, not a second copy of it.
fn with_loader(mut reg: BundleRegistry) -> BundleRegistry {
    crate::test_support::register_root_loader(&mut reg);
    reg
}

use crate::test_support::boot_root;

struct Noop;
#[async_trait]
impl Handler for Noop {
    type Call = crate::test_support::NoCall;
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn name(&self) -> &str {
        "noop"
    }
    fn verbs(&self) -> &'static [crate::Verb] {
        crate::test_support::no_verbs()
    }
    fn record(&self) -> &'static crate::RecordDecl {
        crate::fixture_record!()
    }
    async fn handle(
        &self,
        _id: &AgentId,
        _call: Self::Call,
        _k: &Arc<Kernel>,
    ) -> Result<crate::Reply, crate::bundle::BundleError> {
        Ok(None)
    }
}

#[test]
fn bootstrap_creates_root_on_virgin_workdir() {
    let tmp = TempDir::new().unwrap();
    let booted = bootstrap(
        with_loader(BundleRegistry::new()),
        BootstrapOptions::daemon(tmp.path().join(".fantastic"), tmp.path()),
    )
    .expect("boot");
    assert!(booted.kernel.root().is_some());
    assert_eq!(booted.kernel.root().unwrap().id.0, "kernel_state");
    assert!(tmp.path().join(".fantastic/agent.yaml").exists());
    assert!(tmp.path().join(".fantastic/lock.yaml").exists());
    shutdown(&tmp.path().join(".fantastic")).unwrap();
}

#[test]
fn bootstrap_hydrates_persisted_children() {
    let tmp = TempDir::new().unwrap();
    let store_root = tmp.path().join(".fantastic");
    let rt = tokio::runtime::Runtime::new().unwrap();
    // Boot once + wire a persistence provider + create a child. Persistence is
    // provider-routed AND debounced through the root loader's record writer now,
    // so the child only lands on disk after the loader booted and a pass ran.
    {
        let mut reg = with_loader(BundleRegistry::new());
        reg.register("noop.tools", Noop);
        crate::test_support::register_fake_store(&mut reg, &store_root);
        let booted = bootstrap(
            reg,
            BootstrapOptions::daemon(tmp.path().join(".fantastic"), tmp.path()),
        )
        .expect("boot");
        let kernel = Arc::clone(&booted.kernel);
        rt.block_on(async {
            // THE ROOT BOOTS FIRST (registration order), so the record writer
            // is subscribed before the store agent exists — which is how the
            // store persists ITSELF through itself.
            boot_root(&kernel).await;
            crate::test_support::wire_fake_store(&kernel, &store_root).await;
            let _ = crate::test_support::send_settled(&kernel, vec![Item::new(AgentId::from("kernel_state"), json!({"type":"create_agent","parent_id":"kernel","handler_module":"noop.tools","id":"child_a"}))])
                .await.remove(0).result;
            kernel.flush_records().await;
        });
        shutdown(&tmp.path().join(".fantastic")).unwrap();
    }
    // Boot again — child + store must rehydrate (the store re-discovers itself).
    let mut reg2 = with_loader(BundleRegistry::new());
    reg2.register("noop.tools", Noop);
    crate::test_support::register_fake_store(&mut reg2, &store_root);
    let booted2 = bootstrap(
        reg2,
        BootstrapOptions::daemon(tmp.path().join(".fantastic"), tmp.path()),
    )
    .expect("boot2");
    assert!(booted2
        .kernel
        .agents
        .contains_key(&AgentId::from("child_a")));
    // Both the child AND the persisted store provider rehydrate.
    assert!(booted2.loaded.contains(&AgentId::from("child_a")));
    assert!(booted2.loaded.contains(&AgentId::from("store")));
    shutdown(&tmp.path().join(".fantastic")).unwrap();
}

#[test]
fn edit_can_publishes_one_updated_event_only_when_something_changed() {
    let kernel = Kernel::new();
    kernel.register(Agent::new(
        AgentId::from("evt"),
        None,
        None,
        Map::new(),
        std::path::PathBuf::from("/nonexistent"),
        false,
    ));
    let id = AgentId::from("evt");
    let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let e2 = std::sync::Arc::clone(&events);
    let _tap = kernel.add_state_subscriber(std::sync::Arc::new(move |ev, _body| {
        if ev["kind"] == "updated" {
            e2.lock().unwrap().push(ev.clone());
        }
    }));
    kernel
        .edit_can(&id, |cb, _| {
            cb.insert("v".to_string(), json!({"call": ["*"]}));
            Ok(true)
        })
        .unwrap();
    {
        let evs = events.lock().unwrap();
        assert_eq!(evs.len(), 1, "{evs:?}");
        assert_eq!(evs[0]["agent_id"], "evt");
        assert_eq!(evs[0]["changed"], json!(["can"]));
    }
    kernel.edit_can(&id, |_, _| Ok(false)).unwrap();
    assert_eq!(
        events.lock().unwrap().len(),
        1,
        "a no-change edit publishes nothing"
    );
}

#[test]
fn edit_can_persists_every_line_across_a_restart() {
    let tmp = TempDir::new().unwrap();
    let store_root = tmp.path().join(".fantastic");
    let rt = tokio::runtime::Runtime::new().unwrap();
    {
        let mut reg = with_loader(BundleRegistry::new());
        reg.register("noop.tools", Noop);
        crate::test_support::register_fake_store(&mut reg, &store_root);
        let booted = bootstrap(
            reg,
            BootstrapOptions::daemon(tmp.path().join(".fantastic"), tmp.path()),
        )
        .expect("boot");
        let kernel = Arc::clone(&booted.kernel);
        rt.block_on(async {
            boot_root(&kernel).await;
            crate::test_support::wire_fake_store(&kernel, &store_root).await;
            let _ = crate::test_support::send_settled(&kernel, vec![Item::new(AgentId::from("kernel_state"), json!({"type":"create_agent","parent_id":"kernel","handler_module":"noop.tools","id":"child_m"}))])
                .await.remove(0).result;
            // the agents its lines name (a line naming no agent refuses the next load)
            for v in ["view_a", "view_b"] {
                let _ = crate::test_support::send_settled(&kernel, vec![Item::new(AgentId::from("kernel_state"), json!({"type":"create_agent","parent_id":"kernel","handler_module":"noop.tools","id":v}))])
                    .await.remove(0).result;
            }
            let id = AgentId::from("child_m");
            // settle the create's own write, so only the edits can make the record dirty again
            kernel.flush_records().await;
            let _ = kernel.edit_can(&id, |cb, _| {
                cb.insert("view_a".to_string(), json!({"call": ["*"]}));
                Ok(true)
            });
            let _ = kernel.edit_can(&id, |cb, _| {
                cb.insert("view_b".to_string(), json!({"call": ["*"]}));
                Ok(true)
            });
            kernel.flush_records().await;
            // on disk NOW, before any shutdown flush could persist it regardless
            fn find_record(dir: &std::path::Path) -> Option<std::path::PathBuf> {
                for e in std::fs::read_dir(dir).ok()?.flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        if p.ends_with("child_m") && p.join("agent.yaml").is_file() {
                            return Some(p.join("agent.yaml"));
                        }
                        if let Some(f) = find_record(&p) {
                            return Some(f);
                        }
                    }
                }
                None
            }
            let on_disk = find_record(&store_root)
                .map(|f| std::fs::read_to_string(f).unwrap_or_default())
                .unwrap_or_default();
            assert!(
                on_disk.contains("view_a") && on_disk.contains("view_b"),
                "the edit alone persisted both lines: {on_disk:?}"
            );
        });
        shutdown(&tmp.path().join(".fantastic")).unwrap();
    }
    let mut reg2 = with_loader(BundleRegistry::new());
    reg2.register("noop.tools", Noop);
    crate::test_support::register_fake_store(&mut reg2, &store_root);
    let booted2 = bootstrap(
        reg2,
        BootstrapOptions::daemon(tmp.path().join(".fantastic"), tmp.path()),
    )
    .expect("boot2");
    let cb = booted2
        .kernel
        .agents
        .get(&AgentId::from("child_m"))
        .expect("child_m rehydrated")
        .record()
        .meta
        .get("can")
        .cloned()
        .unwrap_or(Value::Null);
    assert_eq!(cb.get("view_a"), Some(&json!({"call": ["*"]})), "{cb}");
    assert_eq!(cb.get("view_b"), Some(&json!({"call": ["*"]})), "{cb}");
    shutdown(&tmp.path().join(".fantastic")).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_edit_can_keeps_every_line() {
    let tmp = TempDir::new().unwrap();
    let mut reg = with_loader(BundleRegistry::new());
    reg.register("noop.tools", Noop);
    let booted = bootstrap(
        reg,
        BootstrapOptions::one_shot(tmp.path().join(".fantastic"), tmp.path()),
    )
    .expect("boot");
    let kernel = Arc::clone(&booted.kernel);
    for round in 0..200 {
        let id = AgentId::from(format!("merge_{round}").as_str());
        kernel.register(Agent::new(
            id.clone(),
            Some("noop.tools".to_string()),
            None,
            Map::new(),
            tmp.path().join(format!("agent_{round}")),
            false,
        ));
        let (a, b) = (Arc::clone(&kernel), Arc::clone(&kernel));
        let (ida, idb) = (id.clone(), id.clone());
        let ta = tokio::spawn(async move {
            a.edit_can(&ida, |cb, _| {
                cb.insert("view_a".to_string(), json!({"call": ["*"]}));
                Ok(true)
            })
        });
        let tb = tokio::spawn(async move {
            b.edit_can(&idb, |cb, _| {
                cb.insert("view_b".to_string(), json!({"call": ["*"]}));
                Ok(true)
            })
        });
        ta.await.unwrap().unwrap();
        tb.await.unwrap().unwrap();
        let cb = kernel
            .agents
            .get(&id)
            .expect("agent exists")
            .record()
            .meta
            .get("can")
            .cloned()
            .unwrap_or(Value::Null);
        assert!(
            cb.get("view_a").is_some() && cb.get("view_b").is_some(),
            "round {round}: {cb}"
        );
    }
    shutdown(&tmp.path().join(".fantastic")).unwrap();
}

#[test]
fn concurrent_edit_can_persists_every_line_across_a_restart() {
    const ROUNDS: usize = 50;
    let tmp = TempDir::new().unwrap();
    let store_root = tmp.path().join(".fantastic");
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .unwrap();
    {
        let mut reg = with_loader(BundleRegistry::new());
        reg.register("noop.tools", Noop);
        crate::test_support::register_fake_store(&mut reg, &store_root);
        let booted = bootstrap(
            reg,
            BootstrapOptions::daemon(tmp.path().join(".fantastic"), tmp.path()),
        )
        .expect("boot");
        let kernel = Arc::clone(&booted.kernel);
        rt.block_on(async {
            boot_root(&kernel).await;
            crate::test_support::wire_fake_store(&kernel, &store_root).await;
            for round in 0..ROUNDS {
                let _ = crate::test_support::send_settled(&kernel, vec![Item::new(AgentId::from("kernel_state"), json!({"type":"create_agent","parent_id":"kernel","handler_module":"noop.tools","id":format!("child_{round}")}))])
                    .await.remove(0).result;
            }
            // the agents its lines name (a line naming no agent refuses the next load)
            for v in ["view_a", "view_b"] {
                let _ = crate::test_support::send_settled(&kernel, vec![Item::new(AgentId::from("kernel_state"), json!({"type":"create_agent","parent_id":"kernel","handler_module":"noop.tools","id":v}))])
                    .await.remove(0).result;
            }
            // settle the creates' own writes, so only the edits can make the records dirty again
            kernel.flush_records().await;
            for round in 0..ROUNDS {
                let barrier = Arc::new(std::sync::Barrier::new(2));
                let mut handles = Vec::new();
                for key in ["view_a", "view_b"] {
                    let k = Arc::clone(&kernel);
                    let b = Arc::clone(&barrier);
                    let id = AgentId::from(format!("child_{round}").as_str());
                    handles.push(tokio::spawn(async move {
                        b.wait();
                        k.edit_can(&id, |cb, _| {
                            cb.insert(key.to_string(), json!({"call": ["*"]}));
                            Ok(true)
                        })
                    }));
                }
                for h in handles {
                    assert!(h.await.unwrap().is_ok(), "round {round}");
                }
            }
            kernel.flush_records().await;
        });
        shutdown(&tmp.path().join(".fantastic")).unwrap();
    }
    let mut reg2 = with_loader(BundleRegistry::new());
    reg2.register("noop.tools", Noop);
    crate::test_support::register_fake_store(&mut reg2, &store_root);
    let booted2 = bootstrap(
        reg2,
        BootstrapOptions::daemon(tmp.path().join(".fantastic"), tmp.path()),
    )
    .expect("boot2");
    for round in 0..ROUNDS {
        let cb = booted2
            .kernel
            .agents
            .get(&AgentId::from(format!("child_{round}").as_str()))
            .expect("child rehydrated")
            .record()
            .meta
            .get("can")
            .cloned()
            .unwrap_or(Value::Null);
        assert_eq!(
            cb.get("view_a"),
            Some(&json!({"call": ["*"]})),
            "round {round}: {cb}"
        );
        assert_eq!(
            cb.get("view_b"),
            Some(&json!({"call": ["*"]})),
            "round {round}: {cb}"
        );
    }
    shutdown(&tmp.path().join(".fantastic")).unwrap();
}

#[test]
fn edit_can_holds_the_record_lock_while_it_edits() {
    let kernel = Kernel::new();
    kernel.register(Agent::new(
        AgentId::from("locked"),
        None,
        None,
        Map::new(),
        std::path::PathBuf::from("/nonexistent"),
        false,
    ));
    let agent = kernel
        .agents
        .get(&AgentId::from("locked"))
        .map(|e| Arc::clone(&e))
        .unwrap();
    let mut held = false;
    let r = kernel.edit_can(&AgentId::from("locked"), |cb, _| {
        // a reader or writer from outside would block here: the record is locked for the edit
        held = agent.meta.try_read().is_err();
        cb.insert("view_a".to_string(), json!({"call": ["*"]}));
        Ok(true)
    });
    assert!(r.is_ok(), "{r:?}");
    assert!(held, "the record's lock was free while the edit ran");
}

#[test]
fn a_can_edit_the_write_time_checks_refuse_writes_nothing() {
    let kernel = Kernel::new();
    kernel.register(Agent::new(
        AgentId::from("guarded"),
        None,
        None,
        Map::new(),
        std::path::PathBuf::from("/nonexistent"),
        false,
    ));
    let before = kernel
        .agents
        .get(&AgentId::from("guarded"))
        .unwrap()
        .record()
        .meta
        .get("can")
        .cloned();
    let refused = kernel.edit_can(&AgentId::from("guarded"), |cb, _| {
        cb.insert("x".to_string(), json!(5));
        Ok(true)
    });
    assert!(refused.is_err(), "{refused:?}");
    let cb = kernel
        .agents
        .get(&AgentId::from("guarded"))
        .unwrap()
        .record()
        .meta
        .get("can")
        .cloned();
    assert_eq!(cb, before, "a refused edit writes nothing");
}

#[test]
fn bootstrap_one_shot_does_not_acquire_lock() {
    let tmp = TempDir::new().unwrap();
    // First boot acquires.
    let _b1 = bootstrap(
        with_loader(BundleRegistry::new()),
        BootstrapOptions::daemon(tmp.path().join(".fantastic"), tmp.path()),
    )
    .unwrap();
    // One-shot must NOT contend with the held lock.
    let opts = BootstrapOptions::one_shot(tmp.path().join(".fantastic"), tmp.path());
    let booted = bootstrap(with_loader(BundleRegistry::new()), opts).expect("one-shot ok");
    assert!(booted.kernel.root().is_some());
    shutdown(&tmp.path().join(".fantastic")).unwrap();
}

#[test]
fn bootstrap_weak_loads_unknown_handler_modules() {
    let tmp = TempDir::new().unwrap();
    // Plant a ghost agent on disk before booting.
    let ghost = tmp.path().join(".fantastic/agents/ghost_1");
    std::fs::create_dir_all(&ghost).unwrap();
    std::fs::write(
        ghost.join("agent.yaml"),
        r#"{"id":"ghost_1","handler_module":"unknown.tools","parent_id":"kernel_state"}"#,
    )
    .unwrap();
    let booted = bootstrap(
        with_loader(BundleRegistry::new()),
        BootstrapOptions::daemon(tmp.path().join(".fantastic"), tmp.path()),
    )
    .expect("boot");
    // Skipped — ghost_1 not registered.
    assert!(!booted.kernel.agents.contains_key(&AgentId::from("ghost_1")));
    // Record still on disk for the next runtime.
    assert!(ghost.join("agent.yaml").exists());
    shutdown(&tmp.path().join(".fantastic")).unwrap();
}

/// Helper: pull the root instance guid out of a booted kernel's live root meta.
fn root_guid(booted: &BootedKernel) -> String {
    booted
        .kernel
        .root()
        .expect("root")
        .meta
        .read()
        .unwrap()
        .get("guid")
        .and_then(Value::as_str)
        .expect("root carries a guid")
        .to_string()
}

#[test]
fn boot_mints_a_32hex_guid_and_persists_it_stably() {
    let tmp = TempDir::new().unwrap();
    let store_root = tmp.path().join(".fantastic");
    let rt = tokio::runtime::Runtime::new().unwrap();
    // First boot mints the guid IN THE LOADER'S `boot` and lets the record
    // writer carry it to the store (`kernel.update` → `updated` event →
    // write_stream), which is why the store is wired before the root boots.
    let g1 = {
        let mut reg = with_loader(BundleRegistry::new());
        crate::test_support::register_fake_store(&mut reg, &store_root);
        let booted = bootstrap(
            reg,
            BootstrapOptions::daemon(tmp.path().join(".fantastic"), tmp.path()),
        )
        .expect("boot");
        let kernel = Arc::clone(&booted.kernel);
        let g = rt.block_on(async {
            crate::test_support::wire_fake_store(&kernel, &store_root).await;
            boot_root(&kernel).await;
            kernel.flush_records().await;
            root_guid(&booted)
        });
        shutdown(&tmp.path().join(".fantastic")).unwrap();
        g
    };
    assert_eq!(g1.len(), 32);
    assert!(g1
        .chars()
        .all(|c| c.is_ascii_hexdigit() && !c.is_uppercase()));
    // Guid is persisted on the root record.
    let raw = std::fs::read_to_string(tmp.path().join(".fantastic/agent.yaml")).unwrap();
    assert!(raw.contains(&g1), "guid must be persisted to agent.yaml");
    // Second boot of the SAME dir reads it back verbatim — minted ONCE.
    let g2 = {
        let mut reg = with_loader(BundleRegistry::new());
        crate::test_support::register_fake_store(&mut reg, &store_root);
        let booted = bootstrap(
            reg,
            BootstrapOptions::daemon(tmp.path().join(".fantastic"), tmp.path()),
        )
        .expect("boot2");
        let kernel = Arc::clone(&booted.kernel);
        let g = rt.block_on(async {
            boot_root(&kernel).await;
            kernel.flush_records().await;
            root_guid(&booted)
        });
        shutdown(&tmp.path().join(".fantastic")).unwrap();
        g
    };
    assert_eq!(g1, g2, "guid must be identical across boots");
}

#[test]
fn in_memory_boot_mints_an_ephemeral_guid() {
    let booted = bootstrap(
        with_loader(BundleRegistry::new()),
        BootstrapOptions::in_memory(),
    )
    .expect("boot");
    let kernel = Arc::clone(&booted.kernel);
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(boot_root(&kernel));
    let g = root_guid(&booted);
    assert_eq!(g.len(), 32);
    assert!(g
        .chars()
        .all(|c| c.is_ascii_hexdigit() && !c.is_uppercase()));
}

/// A virgin dir seeds the ROOT the loader owns — id `kernel_state`,
/// handler_module `kernel_state.tools` — and the record written is the
/// CONSTRUCTED root, which carries no lines.
#[test]
fn root_is_the_kernel_state_loader_and_the_seed_is_the_constructed_record() {
    let tmp = TempDir::new().unwrap();
    let booted = bootstrap(
        with_loader(BundleRegistry::new()),
        BootstrapOptions::daemon(tmp.path().join(".fantastic"), tmp.path()),
    )
    .expect("boot");
    let root = booted.kernel.root().expect("root");
    assert_eq!(root.id.0, "kernel_state");
    assert_eq!(root.handler_module.as_deref(), Some("kernel_state.tools"));
    let raw = std::fs::read_to_string(tmp.path().join(".fantastic/agent.yaml")).unwrap();
    let rec: Value = crate::yaml_io::load(&raw).unwrap();
    assert_eq!(rec["id"], json!("kernel_state"));
    assert_eq!(rec["handler_module"], json!("kernel_state.tools"));
    let keys: Vec<&str> = rec
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert!(
        !keys.contains(&"can"),
        "nothing is stamped on the seed: {keys:?}"
    );
    shutdown(&tmp.path().join(".fantastic")).unwrap();
}

/// The root's meta is `guid` — APPENDED by the loader's boot — beside the
/// `store_id` the test wired; nothing else is stamped.
#[test]
fn root_meta_is_the_guid_and_the_store() {
    let tmp = TempDir::new().unwrap();
    let store_root = tmp.path().join(".fantastic");
    let mut reg = with_loader(BundleRegistry::new());
    crate::test_support::register_fake_store(&mut reg, &store_root);
    let booted = bootstrap(
        reg,
        BootstrapOptions::daemon(tmp.path().join(".fantastic"), tmp.path()),
    )
    .expect("boot");
    let kernel = Arc::clone(&booted.kernel);
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        crate::test_support::wire_fake_store(&kernel, &store_root).await;
        boot_root(&kernel).await;
        kernel.flush_records().await;
    });
    let meta = kernel.root().unwrap().meta.read().unwrap().clone();
    let mut keys: Vec<&str> = meta.keys().map(String::as_str).collect();
    keys.sort_unstable();
    // the guid, and the store the test wired (`store_id`)
    assert_eq!(keys, vec!["guid", "store_id"], "{keys:?}");
    shutdown(&tmp.path().join(".fantastic")).unwrap();
}

/// A root record that is MISSING or not JSON reseeds like a virgin dir and
/// STILL hydrates the children under `agents/`.
#[test]
fn a_missing_root_record_reseeds_and_keeps_children() {
    let tmp = TempDir::new().unwrap();
    let fdir = tmp.path().join(".fantastic");
    std::fs::create_dir_all(fdir.join("agents/child_a")).unwrap();
    std::fs::write(
        fdir.join("agents/child_a/agent.yaml"),
        r#"{"id":"child_a","handler_module":"noop.tools"}"#,
    )
    .unwrap();
    let mut reg = with_loader(BundleRegistry::new());
    reg.register("noop.tools", Noop);
    let booted = bootstrap(
        reg,
        BootstrapOptions::daemon(tmp.path().join(".fantastic"), tmp.path()),
    )
    .expect("boot");
    assert_eq!(booted.kernel.root().unwrap().id.0, "kernel_state");
    assert_eq!(
        booted.loaded,
        vec![AgentId::from("child_a")],
        "children survive a reseed"
    );
    let raw = std::fs::read_to_string(fdir.join("agent.yaml")).unwrap();
    let rec: Value = crate::yaml_io::load(&raw).expect("reseeded record parses");
    assert_eq!(rec["id"], json!("kernel_state"));
    shutdown(&tmp.path().join(".fantastic")).unwrap();
}

/// A root record that is THERE but does not parse is never written over: the
/// boot refuses and the file stays as it was.
#[test]
fn an_unreadable_root_record_refuses_the_boot_and_is_left_alone() {
    let tmp = TempDir::new().unwrap();
    let fdir = tmp.path().join(".fantastic");
    std::fs::create_dir_all(&fdir).unwrap();
    std::fs::write(fdir.join("agent.yaml"), "{").unwrap();
    let Err(e) = bootstrap(
        with_loader(BundleRegistry::new()),
        BootstrapOptions::daemon(tmp.path().join(".fantastic"), tmp.path()),
    ) else {
        panic!("a corrupt root record booted");
    };
    assert!(e.to_string().contains("unreadable"), "{e}");
    assert_eq!(
        std::fs::read_to_string(fdir.join("agent.yaml")).unwrap(),
        "{"
    );
    let _ = shutdown(&tmp.path().join(".fantastic"));
}

/// A crash between a record's staging write and its rename leaves a
/// `<name>.tmp.<hex>` file: the next locked boot removes it and keeps the record.
#[test]
fn a_locked_boot_sweeps_leftover_tmp_files() {
    let tmp = TempDir::new().unwrap();
    let fdir = tmp.path().join(".fantastic");
    let child = fdir.join("agents/child_a");
    std::fs::create_dir_all(&child).unwrap();
    let body = "id: kernel_state\nhandler_module: kernel_state.tools\nguid: g-1\n";
    std::fs::write(fdir.join("agent.yaml"), body).unwrap();
    std::fs::write(fdir.join("agent.yaml.tmp.deadbeef"), "id: half").unwrap();
    std::fs::write(child.join("agent.yaml.tmp.0badf00d"), "").unwrap();
    std::fs::write(fdir.join("children.yaml.tmp.00c0ffee"), "- child_a").unwrap();
    std::fs::write(child.join("keep.txt"), "x").unwrap();
    std::fs::write(child.join("notes.tmp.md"), "mine").unwrap();
    let booted = bootstrap(
        with_loader(BundleRegistry::new()),
        BootstrapOptions::daemon(tmp.path().join(".fantastic"), tmp.path()),
    )
    .expect("boot");
    assert!(child.join("notes.tmp.md").exists());
    assert!(!fdir.join("agent.yaml.tmp.deadbeef").exists());
    assert!(!child.join("agent.yaml.tmp.0badf00d").exists());
    assert!(!fdir.join("children.yaml.tmp.00c0ffee").exists());
    assert!(child.join("keep.txt").exists());
    assert_eq!(
        std::fs::read_to_string(fdir.join("agent.yaml")).unwrap(),
        body
    );
    drop(booted);
    let _ = shutdown(&tmp.path().join(".fantastic"));
}

/// An EMPTY root record (a torn write) is as unreadable as a corrupt one: the
/// boot refuses and never reads it as an empty tree.
#[test]
fn an_empty_root_record_refuses_the_boot_and_is_left_alone() {
    let tmp = TempDir::new().unwrap();
    let fdir = tmp.path().join(".fantastic");
    std::fs::create_dir_all(&fdir).unwrap();
    std::fs::write(fdir.join("agent.yaml"), "").unwrap();
    let Err(e) = bootstrap(
        with_loader(BundleRegistry::new()),
        BootstrapOptions::daemon(tmp.path().join(".fantastic"), tmp.path()),
    ) else {
        panic!("an empty root record booted");
    };
    assert!(e.to_string().contains("unreadable"), "{e}");
    assert_eq!(
        std::fs::read_to_string(fdir.join("agent.yaml")).unwrap(),
        ""
    );
    let _ = shutdown(&tmp.path().join(".fantastic"));
}

/// THE COUNTER COMES BACK WITH THE GUID: a root record's reserved bound
/// (`next_id`) is where the next run starts, a block is reserved in memory, and
/// the load writes nothing (save → load → save is identical). There is no
/// message tape to hydrate.
#[test]
fn the_root_records_next_id_resumes_the_counter_and_the_load_writes_nothing() {
    let tmp = TempDir::new().unwrap();
    let fdir = tmp.path().join(".fantastic");
    std::fs::create_dir_all(&fdir).unwrap();
    let body = "id: kernel_state\nhandler_module: kernel_state.tools\nguid: g-1\nnext_id: 5000\n";
    std::fs::write(fdir.join("agent.yaml"), body).unwrap();
    let booted = bootstrap(
        with_loader(BundleRegistry::new()),
        BootstrapOptions::daemon(tmp.path().join(".fantastic"), tmp.path()),
    )
    .expect("boot");
    assert_eq!(booted.kernel.rows.next_id(), 5000);
    assert_eq!(
        booted.kernel.rows.id_reserved(),
        5000 + crate::rows::ID_BLOCK
    );
    assert!(
        booted.kernel.mint_id() >= 5000,
        "ids never repeat across a restart"
    );
    assert_eq!(
        std::fs::read_to_string(fdir.join("agent.yaml")).unwrap(),
        body,
        "load never edits a record"
    );
    assert!(
        !fdir.join("messages.yaml").exists(),
        "no tape is ever written"
    );
    shutdown(&tmp.path().join(".fantastic")).unwrap();
}

/// Boot is `kernel.load(read_tree(…))`, and `load` VALIDATES
/// before it builds: a record on disk with an id `create_agent` would refuse,
/// a reserved key, or a duplicate refuses the boot instead of loading as-is.
#[test]
fn bootstrap_refuses_a_tree_that_fails_validation() {
    for (dir, body, want) in [
        (
            "kernel",
            "id: kernel\n",
            "record 'kernel': load: id ",
        ),
        (
            "rp",
            "id: rp\nroot_path: /elsewhere\n",
            "record 'rp' carries reserved key(s) ['root_path'] — these are Agent constructor parameters",
        ),
        ("seven", "id: 7\n", "snapshot record missing id"),
    ] {
        let tmp = TempDir::new().unwrap();
        let at = tmp.path().join(".fantastic/agents").join(dir);
        std::fs::create_dir_all(&at).unwrap();
        std::fs::write(at.join("agent.yaml"), body).unwrap();
        let err = match bootstrap(
            with_loader(BundleRegistry::new()),
            BootstrapOptions::one_shot(tmp.path().join(".fantastic"), tmp.path()),
        ) {
            Ok(_) => panic!("{dir}: a bad tree booted"),
            Err(e) => e.to_string(),
        };
        assert!(err.contains(want), "{dir}: {err}");
    }
    // A duplicate id across two dirs.
    let tmp = TempDir::new().unwrap();
    for dir in ["one", "two"] {
        let at = tmp.path().join(".fantastic/agents").join(dir);
        std::fs::create_dir_all(&at).unwrap();
        std::fs::write(at.join("agent.yaml"), "id: twin\n").unwrap();
    }
    let err = bootstrap(
        with_loader(BundleRegistry::new()),
        BootstrapOptions::one_shot(tmp.path().join(".fantastic"), tmp.path()),
    )
    .err()
    .expect("a duplicate refuses the boot")
    .to_string();
    assert!(
        err.contains("duplicate agent id 'twin' in snapshot"),
        "{err}"
    );
}

/// `Kernel::load` reads `children_dir` off the ROOT record and every
/// agent's address follows it: hydration walks `<root>/<children_dir>/`, and a
/// child created later lands under it too.
#[test]
fn the_root_records_children_dir_places_the_whole_tree() {
    let tmp = TempDir::new().unwrap();
    let fantastic = tmp.path().join(".fantastic");
    std::fs::create_dir_all(fantastic.join("host_agents/web")).unwrap();
    std::fs::write(
        fantastic.join("agent.yaml"),
        "id: kernel_state\nhandler_module: kernel_state.tools\nchildren_dir: host_agents\n",
    )
    .unwrap();
    std::fs::write(fantastic.join("host_agents/web/agent.yaml"), "id: web\n").unwrap();
    let mut reg = with_loader(BundleRegistry::new());
    reg.register("noop.tools", Noop);
    let booted = bootstrap(
        reg,
        BootstrapOptions::one_shot(tmp.path().join(".fantastic"), tmp.path()),
    )
    .expect("boot");
    let kernel = Arc::clone(&booted.kernel);
    let web = kernel
        .agents
        .get(&AgentId::from("web"))
        .map(|e| Arc::clone(&e));
    let web = web.expect("hydrated from host_agents/");
    assert_eq!(web.root_path, fantastic.join("host_agents/web"));
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let r = crate::test_support::send_settled(
            &kernel,
            vec![Item::new(
                AgentId::from("kernel"),
                json!({"type": "create_agent", "parent_id": "web", "id": "leaf",
                       "handler_module": "noop.tools"}),
            )],
        )
        .await
        .remove(0)
        .result;
        assert_eq!(r["id"], "leaf", "{r}");
    });
    let leaf = kernel
        .agents
        .get(&AgentId::from("leaf"))
        .map(|e| e.root_path.clone());
    assert_eq!(
        leaf,
        Some(fantastic.join("host_agents/web/host_agents/leaf"))
    );
}

#[test]
fn daemon_keeps_lock_records_and_store_in_the_state_dir_given() {
    let tmp = TempDir::new().unwrap();
    let w = tmp.path().join("app");
    std::fs::create_dir_all(&w).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let mut reg = with_loader(BundleRegistry::new());
    reg.register("noop.tools", Noop);
    crate::test_support::register_fake_store(&mut reg, &w);
    let booted = bootstrap(reg, BootstrapOptions::daemon(&w, &w)).expect("boot");
    let kernel = Arc::clone(&booted.kernel);
    assert_eq!(kernel.state_dir().unwrap(), w);
    assert_eq!(kernel.work_dir().unwrap(), w);
    assert_eq!(kernel.root().unwrap().root_path, w);
    rt.block_on(async {
        boot_root(&kernel).await;
        // a RELATIVE store root resolves against the workdir: `.` IS the state dir
        let _ = crate::test_support::send_settled(&kernel, vec![Item::new(
                AgentId::from("kernel_state"),
                json!({
                    "type": "create_agent", "parent_id": "kernel",
                    "handler_module": "file_bridge.tools", "allow": ["."],
                    "id": "store", "root": ".",
                }),
            ), Item::new(AgentId::from("kernel_state"), json!({"type": "update_agent", "id": "kernel_state", "store_id": "store"}))])
            .await;
        assert_eq!(
            crate::persistence::find_store(&kernel),
            Some(AgentId::from("store"))
        );
        let _ = crate::test_support::send_settled(&kernel, vec![Item::new(AgentId::from("kernel_state"), json!({"type":"create_agent","parent_id":"kernel","handler_module":"noop.tools","id":"child_a"}))])
            .await;
        kernel.flush_records().await;
    });
    assert!(w.join("lock.yaml").is_file());
    assert!(w.join("agent.yaml").is_file());
    assert!(w.join("agents/child_a/agent.yaml").is_file());
    assert!(w.join("agents/store/agent.yaml").is_file());
    assert!(
        !w.join(".fantastic").exists(),
        "no .fantastic inside the state dir"
    );
    assert!(!tmp.path().join(".fantastic").exists());
    assert_eq!(lock::held(&w).unwrap(), Some(std::process::id()));
    shutdown(&w).unwrap();
    assert!(!w.join("lock.yaml").exists());
}

#[test]
fn the_guard_refuses_a_state_dir_that_is_the_home() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join(".fantastic");
    let err = refuse_home_as_state_dir(&home, Some(&home)).unwrap_err();
    assert_eq!(
        err.to_string(),
        format!(
            "{}: the fantastic home ({}) is never a kernel's state folder — run fantastic in a project folder",
            home.display(),
            home.display()
        )
    );
    // folded lexically: `<home>/../.fantastic` is the home too
    let odd = tmp.path().join("x/../.fantastic");
    assert!(refuse_home_as_state_dir(&odd, Some(&home)).is_err());
    // the home kernel's own state dir is `<home>/app`, never the home
    let app = home.join("app");
    refuse_home_as_state_dir(&app, Some(&home)).unwrap();
    // a project folder, and no home at all
    let proj = tmp.path().join("proj");
    refuse_home_as_state_dir(&proj.join(".fantastic"), Some(&home)).unwrap();
    refuse_home_as_state_dir(&home, None).unwrap();
}

#[test]
fn state_dir_and_work_dir_are_exactly_what_boot_was_given() {
    let tmp = TempDir::new().unwrap();
    let s = tmp.path().join("s");
    let w = tmp.path().join("w");
    std::fs::create_dir_all(&w).unwrap();
    let booted = bootstrap(
        with_loader(BundleRegistry::new()),
        BootstrapOptions::daemon(&s, &w),
    )
    .expect("boot");
    let kernel = &booted.kernel;
    assert_eq!(kernel.state_dir().unwrap(), s);
    assert_eq!(kernel.work_dir().unwrap(), w);
    assert_eq!(kernel.root().unwrap().root_path, s);
    assert!(s.join("lock.yaml").is_file());
    assert!(!w.join(".fantastic").exists());
    shutdown(&s).unwrap();
}

#[test]
fn the_defaults_keep_todays_layout() {
    let w = Path::new("/some/where");
    assert_eq!(
        state_dir_for(None, Some(w)).unwrap(),
        std::path::absolute(w).unwrap().join(".fantastic")
    );
}

#[test]
fn state_dir_for_prefers_the_statedir() {
    let got = state_dir_for(Some(Path::new("/far/s")), Some(Path::new("/w"))).unwrap();
    assert_eq!(got, std::path::absolute("/far/s").unwrap());
}

#[test]
fn state_dir_for_with_nothing_given_is_cwd_dot_fantastic() {
    assert_eq!(
        state_dir_for(None, None).unwrap(),
        std::env::current_dir().unwrap().join(".fantastic")
    );
}

/// A disk kernel on `dir`, its record writer up and its store there (wired on the first boot,
/// read back on every later one).
async fn up(dir: &std::path::Path) -> KernelResult<Arc<Kernel>> {
    let store_root = dir.join(".fantastic");
    let mut reg = with_loader(BundleRegistry::new());
    reg.register("noop.tools", Noop);
    crate::test_support::register_fake_store(&mut reg, &store_root);
    let kernel = bootstrap(reg, BootstrapOptions::daemon(&store_root, dir))?.kernel;
    boot_root(&kernel).await;
    if !kernel.exists("store") {
        crate::test_support::wire_fake_store(&kernel, &store_root).await;
    }
    Ok(kernel)
}

/// Every payload sent to the kernel by the operator, each one answered with no error.
async fn operator(kernel: &Arc<Kernel>, payloads: Vec<Value>) {
    for p in payloads {
        let out = crate::test_support::send_settled(kernel, vec![Item::new("kernel", p.clone())])
            .await
            .remove(0)
            .result;
        assert!(out.get("error").is_none(), "{p}: {out}");
    }
}

fn create(parent: &str, id: &str, can: Value) -> Value {
    json!({"type": "create_agent", "parent_id": parent, "handler_module": "noop.tools",
           "id": id, "can": can})
}

fn meta_at(kernel: &Kernel, id: &str) -> Map<String, Value> {
    kernel.resolve_target(id).expect("agent").record().meta
}

/// #1324: an agent whose LAST line goes (its target deleted, or its parent's line narrowed)
/// holds none on disk either, so the next start neither refuses the tree nor gives it back.
#[tokio::test]
async fn the_last_line_taken_away_is_gone_after_a_restart() {
    let tmp = TempDir::new().unwrap();
    let line = |t: &str| json!({ t: { "call": ["reflect"] } });
    let k = up(tmp.path()).await.expect("boot");
    operator(
        &k,
        vec![
            create("kernel", "keys", json!({})),
            create("kernel", "files", json!({})),
            create("kernel", "holder", line("keys")),
            create("kernel", "parent", line("files")),
            create("parent", "child", line("files")),
        ],
    )
    .await;
    k.flush_records().await;
    operator(
        &k,
        vec![
            json!({"type": "delete_agent", "id": "keys"}),
            json!({"type": "update_agent", "id": "parent", "can": {}}),
        ],
    )
    .await;
    k.flush_records().await;
    shutdown(&tmp.path().join(".fantastic")).unwrap();

    let k = up(tmp.path()).await.expect("the next start loads the tree");
    for id in ["holder", "parent", "child"] {
        let can = meta_at(&k, id).get("can").cloned().unwrap_or(json!({}));
        assert_eq!(can, json!({}), "{id} holds no line");
    }
    shutdown(&tmp.path().join(".fantastic")).unwrap();
}

/// #1324: the operator's line on an id that is not there works in RAM and is not on disk, so
/// the next start is not refused; it is there once an agent of that id is. A line already on
/// disk on an agent this runtime skips stays.
#[tokio::test]
async fn a_line_on_a_missing_id_does_not_refuse_the_next_start() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join(".fantastic");
    let k = up(tmp.path()).await.expect("boot");
    let lines = |ids: &[&str]| -> Value {
        let can: Map<String, Value> = ids
            .iter()
            .map(|id| (id.to_string(), json!({"call": ["reflect"]})))
            .collect();
        Value::Object(can)
    };
    operator(
        &k,
        vec![
            create("kernel", "typed", lines(&["mistyped", "later"])),
            create("kernel", "skipped", json!({})),
            create("kernel", "holder", lines(&["skipped"])),
        ],
    )
    .await;
    k.flush_records().await;
    assert_eq!(meta_at(&k, "typed")["can"], lines(&["mistyped", "later"]));
    operator(&k, vec![create("kernel", "later", json!({}))]).await;
    k.flush_records().await;
    shutdown(&state).unwrap();
    let skipped = state.join("agents/skipped/agent.yaml");
    std::fs::write(&skipped, "id: skipped\nhandler_module: gone.tools\n").unwrap();

    for _ in 0..2 {
        let k = up(tmp.path()).await.expect("the next start loads the tree");
        assert_eq!(meta_at(&k, "typed")["can"], lines(&["later"]));
        assert_eq!(meta_at(&k, "holder")["can"], lines(&["skipped"]));
        operator(
            &k,
            vec![json!({"type": "update_agent", "id": "holder", "can": lines(&["skipped", "mistyped"])})],
        )
        .await;
        k.flush_records().await;
        shutdown(&state).unwrap();
    }
}

/// #1324: an id deleted and made again before the writer removed the old folder starts from
/// its own record: nothing of the old agent's is on disk, in the same place or in another.
#[tokio::test]
async fn an_id_made_again_at_once_keeps_nothing_of_the_old_agent() {
    let tmp = TempDir::new().unwrap();
    let k = up(tmp.path()).await.expect("boot");
    let mut old = create("kernel", "same", json!({"files": {"call": ["reflect"]}}));
    old["note"] = json!("old");
    operator(
        &k,
        vec![
            create("kernel", "files", json!({})),
            old,
            create("same", "under", json!({})),
            create("kernel", "moved", json!({})),
        ],
    )
    .await;
    k.flush_records().await;
    operator(
        &k,
        vec![
            json!({"type": "delete_agent", "id": "same"}),
            json!({"type": "delete_agent", "id": "moved"}),
            json!({"type": "create_agent", "parent_id": "kernel", "handler_module": "noop.tools", "id": "same"}),
            json!({"type": "create_agent", "parent_id": "files", "handler_module": "noop.tools", "id": "moved"}),
        ],
    )
    .await;
    k.flush_records().await;
    shutdown(&tmp.path().join(".fantastic")).unwrap();

    let agents = tmp.path().join(".fantastic/agents");
    let same = std::fs::read_to_string(agents.join("same/agent.yaml")).unwrap();
    assert!(
        !same.contains("note") && !same.contains("files"),
        "the old agent's fields are on disk: {same}"
    );
    assert!(!agents.join("same/agents/under").exists());
    let k = up(tmp.path()).await.expect("the next start loads the tree");
    assert!(meta_at(&k, "same").get("can").is_none());
    assert_eq!(
        k.resolve_target("moved").unwrap().parent_id,
        Some(AgentId::from("files"))
    );
    shutdown(&tmp.path().join(".fantastic")).unwrap();
}

/// #1324: a start refused because a line names an agent whose record file cannot be read
/// names that file and why.
#[test]
fn a_refused_start_names_the_record_file_that_cannot_be_read() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join(".fantastic");
    let put = |id: &str, text: &str| {
        let dir = state.join("agents").join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("agent.yaml"), text).unwrap();
    };
    put("broken", "id: broken\nhandler_module: [noop.tools\n");
    put(
        "holder",
        "id: holder\nhandler_module: noop.tools\ncan:\n  broken:\n    call:\n      - reflect\n",
    );
    let mut reg = with_loader(BundleRegistry::new());
    reg.register("noop.tools", Noop);
    let why = bootstrap(reg, BootstrapOptions::one_shot(&state, tmp.path()))
        .err()
        .expect("a line on an agent that is not there refuses the start")
        .to_string();
    assert!(why.contains("can['broken'] names no agent"), "{why}");
    let file = std::path::Path::new("agents/broken/agent.yaml");
    assert!(why.contains(&file.display().to_string()), "{why}");
}

/// A state folder whose root runs on a bundle this runtime lacks has no tree to run: the
/// boot refuses naming the bundle, and the folder stays for a runtime that has it.
#[test]
fn a_root_whose_bundle_is_not_installed_refuses_the_boot_and_keeps_the_folder() {
    let tmp = TempDir::new().unwrap();
    let fdir = tmp.path().join(".fantastic");
    let record = "id: kernel_state\nhandler_module: other_root.tools\n";
    std::fs::create_dir_all(&fdir).unwrap();
    std::fs::write(fdir.join("agent.yaml"), record).unwrap();
    let Err(e) = bootstrap(
        with_loader(BundleRegistry::new()),
        BootstrapOptions::one_shot(&fdir, tmp.path()),
    ) else {
        panic!("a root with no bundle booted");
    };
    assert_eq!(
        e.to_string(),
        "invalid kernel snapshot: the root's bundle other_root.tools is not installed in this runtime"
    );
    assert_eq!(
        std::fs::read_to_string(fdir.join("agent.yaml")).unwrap(),
        record
    );
}
