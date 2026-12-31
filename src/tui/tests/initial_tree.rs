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
            let can = e.get("can").cloned().unwrap_or(Value::Null);
            out.insert(id.clone(), (Some(parent.to_string()), can));
            walk(&e["agents"], &id, out);
        }
    }
    // in a line of its own, and in one that a `create` line forces on what it makes
    let text =
        include_str!("../blueprint.yaml").replace("\"@root\":", &format!("{DEFAULT_ROOT_ID}:"));
    let doc: Value = serde_yaml::from_str(&text).expect("the blueprint parses");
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

    let k = booted(
        &dir.join(".fantastic"),
        &dir,
        &[],
        None,
        None,
        fantastic_tui::done(|_| async {}),
    )
    .await
    .expect("boots");
    let booted: BTreeMap<String, (Option<String>, Value)> = k
        .agent_ids()
        .into_iter()
        .filter_map(|id| k.resolve_target(id.as_str()))
        .map(|a| {
            let r = a.record();
            (
                a.id.0.clone(),
                (
                    r.parent_id.clone(),
                    r.meta.get("can").cloned().unwrap_or(Value::Null),
                ),
            )
        })
        .collect();
    assert_eq!(booted, initial_tree());
    every_canvas_reaches_its_state(&k).await;
    stop_kernel(&k, fantastic_kernel::kernel::QUIET_TIMEOUT).await;

    std::env::set_current_dir(std::env::temp_dir()).unwrap();
    for p in [&dir, &home] {
        let _ = std::fs::remove_dir_all(p);
    }
}

/// The blueprint's canvases (`canvas.tools`) and the memory store each names.
fn canvases(doc: &Value) -> Vec<(String, String)> {
    fn walk(list: &Value, out: &mut Vec<(String, String)>) {
        for e in list.as_array().into_iter().flatten() {
            if e["handler_module"] == "canvas.tools" {
                let id = e["id"].as_str().expect("an id").to_string();
                let store = e["memory_store_id"]
                    .as_str()
                    .expect("a canvas names its memory store");
                out.push((id, store.to_string()));
            }
            walk(&e["agents"], out);
        }
    }
    let mut out = Vec::new();
    walk(&doc["agents"], &mut out);
    out
}

/// EVERY CANVAS REACHES ITS STATE ON A FRESH HOME (#1294): a canvas keeps its state in its
/// memory store (`put_bytes`/`get_bytes`, `fantastic_canvas::state`), each call its own. As
/// each canvas, a write and the read back pass its line on the store; a canvas whose line
/// lacks one logs `reading its state: '<canvas>' holds no call 'get_bytes' on 'memory'` on
/// every boot.
async fn every_canvas_reaches_its_state(k: &std::sync::Arc<fantastic_kernel::Kernel>) {
    use fantastic_kernel::{AgentId, Item};
    // in a line of its own, and in one that a `create` line forces on what it makes
    let text =
        include_str!("../blueprint.yaml").replace("\"@root\":", &format!("{DEFAULT_ROOT_ID}:"));
    let doc: Value = serde_yaml::from_str(&text).expect("the blueprint parses");
    let all = canvases(&doc);
    assert!(
        all.len() >= 2,
        "the blueprint holds the main canvas and the garage: {all:?}"
    );
    for (canvas, store) in all {
        let put = Item::new(
            AgentId::from(store.as_str()),
            serde_json::json!({"type": "put_bytes", "ref": fantastic_canvas::state::REF, "media_type": fantastic_canvas::state::MEDIA}),
        )
        .with_binary_key("data", br#"{"v":1}"#.to_vec());
        let get = Item::new(
            AgentId::from(store.as_str()),
            serde_json::json!({"type": "get_bytes", "ref": fantastic_canvas::state::REF}),
        );
        for item in [put, get] {
            let what = item.payload["type"].clone();
            let out = fantastic_kernel::test_support::as_agent(
                canvas.as_str(),
                fantastic_kernel::test_support::settled(k, vec![item]),
            )
            .await
            .remove(0);
            assert!(
                out.result.get("error").is_none(),
                "{canvas}: {what} on its store `{store}` refused: {}",
                out.result
            );
        }
    }
}

/// Why `seen` agents is too few for the fence's walk, or `None`.
fn agents_floor(seen: usize) -> Option<String> {
    (seen < MIN_AGENTS).then(|| format!("the walk read {seen} agents, fewer than {MIN_AGENTS}: a scan that reads nothing proves nothing"))
}

/// THE EMPTY-SCAN CONTROL of the fence's floor (#928): a blueprint with no agents walks none and
/// fails it; the shipped one passes.
#[test]
fn an_empty_walk_fails_the_floor() {
    let (holders, seen) = stdio_holders(&serde_json::json!({"agents": []}));
    assert!(holders.is_empty());
    assert!(agents_floor(seen).is_some_and(|m| m.starts_with("the walk read 0 agents")));
    // in a line of its own, and in one that a `create` line forces on what it makes
    let text =
        include_str!("../blueprint.yaml").replace("\"@root\":", &format!("{DEFAULT_ROOT_ID}:"));
    let doc: Value = serde_yaml::from_str(&text).expect("the blueprint parses");
    assert_eq!(agents_floor(stdio_holders(&doc).1), None);
}

/// THE STDIO FENCE: a `stdio_backend` record names the program the host runs, so only the
/// person's legs hold a create line on it (the web agent's cap, the page leg `canvas_ws`,
/// and the canvas that carries out their creates). The coding CLI's leg (`mcp`) and the
/// open sub-canvas (`canvas_garage`), where model-driven agents work, hold none.
/// The ids of the blueprint's agents that hold a create line on `stdio_backend`, and the number
/// of agents the walk read.
fn stdio_holders(doc: &Value) -> (Vec<String>, usize) {
    fn walk(list: &Value, holders: &mut Vec<String>, seen: &mut usize) {
        for e in list.as_array().into_iter().flatten() {
            *seen += 1;
            for line in e
                .get("can")
                .and_then(Value::as_object)
                .into_iter()
                .flat_map(|m| m.values())
            {
                if line["create"]["what"].get("stdio_backend.tools").is_some() {
                    holders.push(e["id"].as_str().expect("an id").to_string());
                }
            }
            walk(&e["agents"], holders, seen);
        }
    }
    let (mut holders, mut seen) = (Vec::new(), 0);
    walk(&doc["agents"], &mut holders, &mut seen);
    holders.sort();
    (holders, seen)
}

/// The fewest agents the fence's walk reads (the blueprint holds more than this today): a walk
/// that reads none finds no holder and proves nothing (#928).
const MIN_AGENTS: usize = 20;

/// THE STDIO FENCE: a `stdio_backend` record names the program the host runs, so only the
/// person's legs hold a create line on it (the web agent's cap, the page leg `canvas_ws`,
/// and the canvas that carries out their creates). The coding CLI's leg (`mcp`) and the
/// open sub-canvas (`canvas_garage`), where model-driven agents work, hold none.
#[test]
fn only_the_persons_legs_hold_a_create_line_on_stdio_backend() {
    // in a line of its own, and in one that a `create` line forces on what it makes
    let text =
        include_str!("../blueprint.yaml").replace("\"@root\":", &format!("{DEFAULT_ROOT_ID}:"));
    let doc: Value = serde_yaml::from_str(&text).expect("the blueprint parses");
    let (holders, seen) = stdio_holders(&doc);
    assert_eq!(agents_floor(seen), None);
    assert_eq!(holders, ["canvas_root", "canvas_ws", "web"]);
}

/// THE NEGATIVE CONTROL of the fence (#928): the shipped blueprint with a create line on
/// `stdio_backend` planted on the coding CLI's leg names that leg.
#[test]
fn a_planted_stdio_create_line_names_its_holder() {
    let mut doc: Value =
        serde_yaml::from_str(include_str!("../blueprint.yaml")).expect("the blueprint parses");
    let mut planted = false;
    fn plant(list: &mut Value, id: &str, done: &mut bool) {
        for e in list.as_array_mut().into_iter().flatten() {
            if e["id"] == id {
                e["can"] = serde_json::json!({"planted": {"create": {"what": {"stdio_backend.tools": {}}}}});
                *done = true;
            }
            plant(&mut e["agents"], id, done);
        }
    }
    plant(&mut doc["agents"], "mcp", &mut planted);
    assert!(planted, "the blueprint has an `mcp` agent to plant on");
    assert_eq!(
        stdio_holders(&doc).0,
        ["canvas_root", "canvas_ws", "mcp", "web"]
    );
}

/// [`boot_kernel`], its start taken: the kernel once it is up and its agents booted, or why
/// not (#920: the boot does not wait; this test is the host that takes the message).
async fn booted(
    state: &std::path::Path,
    work: &std::path::Path,
    extras: &[fantastic_tui::Extra],
    port: Option<u16>,
    bind: Option<String>,
    served: fantastic_tui::Done<Result<(), String>>,
) -> Result<std::sync::Arc<fantastic_kernel::Kernel>, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let started = fantastic_tui::done(
        move |r: Result<std::sync::Arc<fantastic_kernel::Kernel>, String>| async move {
            let _ = tx.send(r);
        },
    );
    boot_kernel(state, work, extras, port, bind, started, served).await;
    tokio::time::timeout(std::time::Duration::from_secs(120), rx)
        .await
        .expect("started (hang guard)")
        .expect("started once")
}
