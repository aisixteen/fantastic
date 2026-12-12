//! A RELATIVE state folder with `..` in it (`../w/../x/.fantastic`): the root
//! loader's `load_tree` reads the folded folder's DISK root record, and
//! `persist_record` writes under that folder, not a doubled one.
//!
//! `chdir` is process-global; this binary holds exactly one test, so it owns the
//! cwd (same pattern as `fantastic-kernel/tests/relative_state_folder.rs`).

use fantastic_core::{KernelStateBundle, HANDLER_MODULE};
use fantastic_kernel::bootstrap::{bootstrap, shutdown, BootstrapOptions};
use fantastic_kernel::{test_support, BundleRegistry, Item};
use serde_json::json;
use std::path::Path;
use tempfile::TempDir;

#[tokio::test]
async fn a_relative_state_folder_with_dotdot_reads_and_writes_its_own_records() {
    let tmp = TempDir::new().unwrap();
    let work = tmp.path().join("w");
    std::fs::create_dir_all(&work).unwrap();
    std::env::set_current_dir(&work).unwrap();
    let state = Path::new("../w/../x/.fantastic");
    let mut reg = BundleRegistry::new();
    reg.register(HANDLER_MODULE, KernelStateBundle::default());
    let kernel = bootstrap(reg, BootstrapOptions::daemon(state, "."))
        .expect("boot")
        .kernel;
    let root = kernel.root().expect("root").id.clone();
    let yaml = tmp.path().join("x/.fantastic/agent.yaml");
    let mut text = std::fs::read_to_string(&yaml).unwrap();
    text.push_str("display_name: on disk\n");
    std::fs::write(&yaml, text).unwrap();

    let tree = test_support::send_settled(
        &kernel,
        vec![Item::new(root.clone(), json!({"type": "load_tree"}))],
    )
    .await
    .remove(0)
    .result;
    let recs = tree["records"]
        .as_array()
        .unwrap_or_else(|| panic!("no records: {tree}"));
    assert_eq!(recs[0]["id"], "kernel_state", "{tree}");
    assert_eq!(recs[0]["display_name"], "on disk", "{tree}");

    let wrote = test_support::send_settled(
        &kernel,
        vec![Item::new(
            root,
            json!({"type": "persist_record",
                   "record": {"id": "kid", "parent_id": "kernel_state"}}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(wrote["ok"], true, "{wrote}");
    assert!(tmp
        .path()
        .join("x/.fantastic/agents/kid/agent.yaml")
        .exists());
    assert!(!tmp.path().join("x/.fantastic/.fantastic").exists());
    shutdown(state).unwrap();
}
