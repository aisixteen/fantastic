//! A RELATIVE state folder with `..` in it (`../w/../x/.fantastic`) finds its
//! store and persists records under the folded folder, not a doubled one.
//!
//! `chdir` is process-global; this binary holds exactly one test, so it owns the
//! cwd (same pattern as `relative_state_folder.rs`).

use fantastic_kernel::bootstrap::{self, BootstrapOptions};
use fantastic_kernel::{test_support, AgentId, BundleRegistry, Item};
use serde_json::json;
use std::path::Path;
use tempfile::TempDir;

#[tokio::test]
async fn a_relative_state_folder_with_dotdot_finds_its_store_and_persists() {
    let tmp = TempDir::new().unwrap();
    let work = tmp.path().join("w");
    std::fs::create_dir_all(&work).unwrap();
    std::env::set_current_dir(&work).unwrap();
    let state = Path::new("../w/../x/.fantastic");
    let mut reg = BundleRegistry::new();
    test_support::register_root_loader(&mut reg);
    test_support::register_fake_store(&mut reg, &tmp.path().join("x/.fantastic"));
    let booted = bootstrap::bootstrap(reg, BootstrapOptions::daemon(state, ".")).expect("boot");
    let kernel = booted.kernel;
    test_support::boot_root(&kernel).await;
    let made = test_support::send_settled(
        &kernel,
        vec![
            Item::new(
                AgentId::from("kernel_state"),
                json!({
                    "type": "create_agent", "parent_id": "kernel",
                    "handler_module": "file_bridge.tools", "allow": ["."],
                    "id": "store", "root": "@state",
                }),
            ),
            Item::new(
                AgentId::from("kernel_state"),
                json!({"type": "update_agent", "id": "kernel_state", "store_id": "store"}),
            ),
        ],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(made["id"], "store", "{made}");
    assert_eq!(
        fantastic_kernel::persistence::find_store(&kernel),
        Some(AgentId::from("store"))
    );
    kernel.flush_records().await;
    assert!(tmp
        .path()
        .join("x/.fantastic/agents/store/agent.yaml")
        .exists());
    assert!(!tmp.path().join("x/x").exists());
    bootstrap::shutdown(state).unwrap();
}
