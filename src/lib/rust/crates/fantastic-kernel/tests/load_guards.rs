//! A bad snapshot is refused BEFORE the live tree is torn down.
//!
//! `Kernel::load` clears `agents` and rebuilds, so every check that can fail has
//! to run first — otherwise a hand-authored document leaves a kernel with an
//! empty tree and no root, bricked by its own recovery path.
//!
//! A parent CYCLE resolves on both ends (each `parent_id` names a record in the
//! set) and passes per-record validation, then fails mid-hydration with "could
//! not resolve N agents" — so it must be refused before the old tree is gone.

use fantastic_kernel::{Agent, AgentId, BundleRegistry, Kernel, KernelState};
use serde_json::{json, Map};
use std::sync::Arc;
use tempfile::TempDir;

fn mk() -> (TempDir, Arc<Kernel>) {
    let tmp = TempDir::new().unwrap();
    let mut kernel = Kernel::new();
    kernel.bundles = BundleRegistry::new();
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
    kernel.set_root(Arc::clone(&root));
    (tmp, kernel)
}

fn state(records: serde_json::Value) -> KernelState {
    serde_json::from_value(json!({"agents": records})).unwrap()
}

#[test]
fn a_parent_cycle_is_refused_and_nothing_is_torn_down() {
    let (_t, kernel) = mk();
    let before: Vec<String> = kernel.agent_ids().into_iter().map(|a| a.0).collect();
    let err = kernel
        .load(state(json!([
            {"id": "root", "parent_id": null, "meta": {}},
            {"id": "a", "parent_id": "b", "meta": {}},
            {"id": "b", "parent_id": "a", "meta": {}}
        ])))
        .unwrap_err();
    let msg = format!("{err:?}");
    assert!(msg.contains("unreachable"), "{msg}");
    assert!(msg.contains('a') && msg.contains('b'), "{msg}");
    // The live tree is intact.
    let after: Vec<String> = kernel.agent_ids().into_iter().map(|a| a.0).collect();
    assert_eq!(before, after);
    assert!(kernel.root().is_some());
}

#[test]
fn a_reachable_tree_loads() {
    let (_t, kernel) = mk();
    kernel
        .load(state(json!([
            {"id": "root", "parent_id": null, "meta": {}},
            {"id": "a", "parent_id": "root", "meta": {}},
            {"id": "b", "parent_id": "a", "meta": {}}
        ])))
        .expect("a reachable tree must load");
    for id in ["root", "a", "b"] {
        assert!(kernel.exists(id), "{id} missing");
    }
}

#[test]
fn an_orphan_chain_is_refused() {
    // `x -> y -> x` is a cycle; this is the other shape — a chain hanging off a
    // parent that exists but is itself unreachable.
    let (_t, kernel) = mk();
    let err = kernel
        .load(state(json!([
            {"id": "root", "parent_id": null, "meta": {}},
            {"id": "lost", "parent_id": "gone", "meta": {}},
            {"id": "gone", "parent_id": "lost", "meta": {}}
        ])))
        .unwrap_err();
    assert!(format!("{err:?}").contains("unreachable"));
}

/// THE LOAD CHECK (#918): a line is live only when every ancestor of its holder
/// holds it (the cap). A record whose line its parent does not hold is refused at
/// load, naming the record and the line.
#[test]
fn a_child_line_over_its_parents_cap_is_refused_at_load() {
    let (_t, kernel) = mk();
    let err = kernel
        .load(state(json!([
            {"id": "root", "parent_id": null, "meta": {}},
            {"id": "x", "parent_id": "root", "meta": {}},
            {"id": "g", "parent_id": "root", "can": {"x": {"call": ["ping"]}}},
            {"id": "p", "parent_id": "g", "meta": {}},
            {"id": "c", "parent_id": "p", "can": {"x": {"call": ["ping"]}}}
        ])))
        .unwrap_err();
    let msg = format!("{err}");
    assert!(
        msg.contains("record 'c'") && msg.contains("can['x']"),
        "{msg}"
    );
    assert!(
        msg.contains("over its parent's cap") && msg.contains("'p' holds no line on 'x'"),
        "{msg}"
    );
}

#[test]
fn a_line_every_ancestor_holds_loads() {
    let (_t, kernel) = mk();
    kernel
        .load(state(json!([
            {"id": "root", "parent_id": null, "meta": {}},
            {"id": "x", "parent_id": "root", "meta": {}},
            {"id": "g", "parent_id": "root", "can": {"x": {"call": ["ping", "pong"]}}},
            {"id": "p", "parent_id": "g", "can": {"x": {"call": ["ping"]}}},
            {"id": "c", "parent_id": "p", "can": {"x": {"call": ["ping"]}, "$parent": {"call": ["ping"]}}},
            {"id": "k", "parent_id": "p", "can": {"c": {"call": ["ping"]}}}
        ])))
        .expect("every line is held by every ancestor, or inside the parent's tree");
    // a wider verb than the parent holds is refused
    let err = kernel
        .load(state(json!([
            {"id": "root", "parent_id": null, "meta": {}},
            {"id": "x", "parent_id": "root", "meta": {}},
            {"id": "p", "parent_id": "root", "can": {"x": {"call": ["ping"]}}},
            {"id": "c", "parent_id": "p", "can": {"x": {"call": ["ping", "pong"]}}}
        ])))
        .unwrap_err();
    let msg = format!("{err}");
    assert!(
        msg.contains("record 'c'") && msg.contains("'pong'"),
        "{msg}"
    );
}

/// A line naming an id the document does not hold is refused at load (#918).
#[test]
fn a_line_naming_no_record_is_refused_at_load() {
    let (_t, kernel) = mk();
    let err = kernel
        .load(state(json!([
            {"id": "root", "parent_id": null, "meta": {}},
            {"id": "a", "parent_id": "root", "can": {"ghost": {"call": ["ping"]}}}
        ])))
        .unwrap_err();
    let msg = format!("{err}");
    assert!(
        msg.contains("record 'a'") && msg.contains("can['ghost'] names no agent"),
        "{msg}"
    );
}

/// Each part of a `call` + `create` target is checked at load alone: a parent
/// holding only the `call` part leaves the child's `create` part dead.
#[test]
fn a_call_and_create_pair_over_the_parents_cap_is_refused_at_load() {
    let (_t, kernel) = mk();
    let err = kernel
        .load(state(json!([
            {"id": "root", "parent_id": null, "meta": {}},
            {"id": "x", "parent_id": "root", "meta": {}},
            {"id": "p", "parent_id": "root", "can": {"x": {"call": ["ping"]}}},
            {"id": "c", "parent_id": "p", "can": {"x": {"call": ["ping"], "create": {"who": ["*"], "what": "*"}}}}
        ])))
        .unwrap_err();
    let msg = format!("{err}");
    assert!(
        msg.contains("record 'c'") && msg.contains("can['x']"),
        "{msg}"
    );
}
