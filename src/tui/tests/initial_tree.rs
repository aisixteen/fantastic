//! THE BOOTED TREE IS THE INITIAL TREE (grant model v9, `initial-tree.md`): after the first
//! start of a freshly seeded folder, every agent's id, parent and `can` are exactly the
//! blueprint's, and every line passed the load's live check (#918). No code writes a line
//! or adds an agent at boot.
//!
//! Its own integration binary: the bundles clamp against the process cwd and the user home
//! is an env var, both process-global (see `boot_kernel_public.rs`).

use std::collections::BTreeMap;

use fantastic_kernel::bootstrap::DEFAULT_ROOT_ID;
use fantastic_tui::{boot_kernel, seed_dir_with, stop_kernel};
use serde_json::Value;

fn folder(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("fc-initial-tree-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// `id → (parent, can)` as the blueprint writes it: every record nested where it sits,
/// a level-one record under the kernel's root, `@root` the root's own id.
fn initial_tree() -> BTreeMap<String, (Option<String>, Value)> {
    fn walk(list: &Value, parent: &str, out: &mut BTreeMap<String, (Option<String>, Value)>) {
        for e in list.as_array().into_iter().flatten() {
            let id = e["id"].as_str().expect("an id").to_string();
            let mut can = e.get("can").cloned().unwrap_or(Value::Null);
            if let Some(m) = can.as_object_mut() {
                if let Some(v) = m.remove("@root") {
                    m.insert(DEFAULT_ROOT_ID.to_string(), v);
                }
            }
            out.insert(id.clone(), (Some(parent.to_string()), can));
            walk(&e["agents"], &id, out);
        }
    }
    let doc: Value = serde_yaml::from_str(include_str!("../blueprint.yaml")).expect("the blueprint parses");
    let mut out = BTreeMap::new();
    out.insert(DEFAULT_ROOT_ID.to_string(), (None, Value::Null));
    walk(&doc["agents"], DEFAULT_ROOT_ID, &mut out);
    out
}

/// THE SHIPPED BLUEPRINT LOADS UNDER THE STRICT CHECKS (#918): the boot's load refuses a
/// folder holding a line over its holder's parent's cap, or naming no agent, so a boot
/// that succeeds proves every seeded line lies within its ancestors' lines. And the booted
/// tree is the blueprint's, line for line: no code writes a line at boot.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_booted_tree_equals_the_initial_tree() {
    let home = folder("home");
    std::env::set_var("FANTASTIC_HOME", &home);
    let dir = folder("dir");
    assert_eq!(seed_dir_with(&dir.join(".fantastic"), &[]), Ok(true));
    std::env::set_current_dir(&dir).unwrap();

    let k = booted(&dir.join(".fantastic"), &dir, &[], None, None, fantastic_tui::done(|()| async {})).await.expect("boots");
    let booted: BTreeMap<String, (Option<String>, Value)> = k
        .agent_ids()
        .into_iter()
        .filter_map(|id| k.resolve_target(id.as_str()))
        .map(|a| {
            let r = a.record();
            (a.id.0.clone(), (r.parent_id.clone(), r.meta.get("can").cloned().unwrap_or(Value::Null)))
        })
        .collect();
    assert_eq!(booted, initial_tree());
    stop_kernel(&k).await;

    std::env::set_current_dir(std::env::temp_dir()).unwrap();
    for p in [&dir, &home] {
        let _ = std::fs::remove_dir_all(p);
    }
}

/// THE STDIO FENCE: a `stdio_backend` record names the program the host runs, so only the
/// person's legs hold a create line on it (the web agent's cap, the page leg `canvas_ws`,
/// and the canvas that carries out their creates). The coding CLI's leg (`mcp`) and the
/// open sub-canvas (`canvas_garage`), where model-driven agents work, hold none.
#[test]
fn only_the_persons_legs_hold_a_create_line_on_stdio_backend() {
    fn walk(list: &Value, holders: &mut Vec<String>) {
        for e in list.as_array().into_iter().flatten() {
            for line in e.get("can").and_then(Value::as_object).into_iter().flat_map(|m| m.values()) {
                if line["create"]["what"].get("stdio_backend.tools").is_some() {
                    holders.push(e["id"].as_str().expect("an id").to_string());
                }
            }
            walk(&e["agents"], holders);
        }
    }
    let doc: Value = serde_yaml::from_str(include_str!("../blueprint.yaml")).expect("the blueprint parses");
    let mut holders = Vec::new();
    walk(&doc["agents"], &mut holders);
    holders.sort();
    assert_eq!(holders, ["canvas_root", "canvas_ws", "web"]);
}

/// [`boot_kernel`], its start taken: the kernel once it is up and its agents booted, or why
/// not (#920: the boot does not wait; this test is the host that takes the message).
async fn booted(
    state: &std::path::Path,
    work: &std::path::Path,
    extras: &[fantastic_tui::Extra],
    port: Option<u16>,
    bind: Option<String>,
    served: fantastic_tui::Done<()>,
) -> Result<std::sync::Arc<fantastic_kernel::Kernel>, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let started = fantastic_tui::done(move |r: Result<std::sync::Arc<fantastic_kernel::Kernel>, String>| async move {
        let _ = tx.send(r);
    });
    boot_kernel(state, work, extras, port, bind, started, served).await;
    tokio::time::timeout(std::time::Duration::from_secs(120), rx).await.expect("started (hang guard)").expect("started once")
}
