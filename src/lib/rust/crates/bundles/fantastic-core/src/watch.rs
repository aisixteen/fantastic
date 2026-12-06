//! THE DEV WATCHER (owner, 2026-10-08): a change under a folder bundle
//! (`bundles/<name>/` on the state store) takes effect at once. It is the ROOT
//! loader's own watch, made from its boot, the way an agent watches a file in its
//! own boot: the loader watches `bundles/` on its discovered store
//! ([`fantastic_kernel::persistence::find_store`]) from ITS identity.
//!
//! EVENT-DRIVEN: the store pushes `changed {path, kind}` from the disk's own events.
//! Not recursive: `bundles` is watched (a folder added) and so is each bundle's own
//! folder. A NEW folder (`added`) is watched, and loaded unless its bundle is
//! already loaded; a file change in a bundle's folder reloads that bundle
//! ([`crate::reload_bundle`]). A burst (an editor's save) is taken together: after
//! the first event, what else arrives within [`SETTLE`]. Nothing runs while nothing
//! changes.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use fantastic_kernel::agent::Agent;
use fantastic_kernel::{AgentId, Item, Kernel};
use serde_json::{json, Value};

use crate::folders::{BUNDLES_DIR, BUNDLE_FILE};
use crate::verbs;

/// A burst of events (one save) is taken together within this.
const SETTLE: Duration = Duration::from_millis(150);

/// The bundle a changed path belongs to, and whether it is the bundle's folder
/// itself rather than a file in it. `None` for anything else, or a name no
/// bundle folder may have.
fn bundle_of(path: &str) -> Option<(String, bool)> {
    let rest = path
        .trim_start_matches("./")
        .strip_prefix(BUNDLES_DIR)?
        .trim_start_matches('/');
    let mut parts = rest.split('/');
    let name = parts.next().filter(|n| !n.is_empty())?;
    let mut chars = name.chars();
    let first = chars.next()?;
    let ok = (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if !ok {
        return None;
    }
    Some((name.to_string(), parts.next().is_none()))
}

/// Watch `path` on `store`; a refusal is logged when the call settles.
async fn watch_path(kernel: &Arc<Kernel>, store: &AgentId, path: String) {
    let item = Item::new(store.clone(), json!({"type": "watch_path", "path": path}));
    let ack = kernel
        .call(item, {
            let path = path.clone();
            move |out| async move {
                if let Some(e) = out.result.get("error").and_then(Value::as_str) {
                    eprintln!("  [bundle watch] {path}: {e}");
                }
            }
        })
        .await;
    if let Some(e) = ack.result.get("error").and_then(Value::as_str) {
        eprintln!("  [bundle watch] {path}: {e}");
    }
}

/// Start the root loader's watch of `bundles/` on its store. Called from the
/// root's boot; a loader that is not the root, or has no store, watches nothing.
pub(crate) async fn start(agent: &Arc<Agent>, kernel: &Arc<Kernel>) {
    if agent.parent_id.is_some() {
        return;
    }
    let Some(store) = fantastic_kernel::persistence::find_store(kernel) else {
        return;
    };
    let Ok(dir) = crate::loader_root(kernel, agent) else {
        return;
    };
    let Ok(root) = crate::clamp(kernel, &dir) else {
        return;
    };
    let inbox = AgentId::from(format!("{}/bundle_watch", agent.id.as_str()));
    let mut rx = kernel.ensure_inbox(&inbox);
    if let Some(denial) = kernel.watch(&store, inbox.clone()).await {
        kernel.remove_inbox(&inbox);
        eprintln!(
            "  [bundle watch] {}: {}",
            store.as_str(),
            fantastic_kernel::refusal::error_text(&denial).unwrap_or_default()
        );
        return;
    }
    let (k, me) = (Arc::clone(kernel), Arc::clone(agent));
    kernel.spawn_task(&agent.id, "bundle_watch", async move {
        watch_path(&k, &store, BUNDLES_DIR.to_string()).await;
        for n in folders_of(&root) {
            watch_path(&k, &store, format!("{BUNDLES_DIR}/{n}")).await;
        }
        while let Some(first) = rx.recv().await {
            // the burst: this event and every one within SETTLE
            let mut items = vec![first];
            tokio::time::sleep(SETTLE).await;
            while let Some(more) = rx.try_recv() {
                items.push(more);
            }
            let mut reload: BTreeSet<String> = BTreeSet::new();
            for it in &items {
                let p = &it.payload;
                if p.get("type").and_then(Value::as_str) != Some("changed") {
                    continue;
                }
                let Some(path) = p.get("path").and_then(Value::as_str) else {
                    continue;
                };
                let Some((name, is_folder)) = bundle_of(path) else {
                    continue;
                };
                if !root.join(BUNDLES_DIR).join(&name).is_dir() {
                    continue; // removed: nothing to load
                }
                if is_folder {
                    // only a NEW folder: watched, and loaded unless it already is
                    if p.get("kind").and_then(Value::as_str) == Some("added") {
                        watch_path(&k, &store, format!("{BUNDLES_DIR}/{name}")).await;
                        if !k.bundles.is_folder(&name) {
                            reload.insert(name);
                        }
                    }
                    continue;
                }
                // python's bytecode cache, written when an instance first runs
                // its code: not an edit
                if path.split('/').any(|c| c == "__pycache__") {
                    continue;
                }
                reload.insert(name);
            }
            for name in reload {
                // a folder with no `bundle.yaml` yet is one being written: its
                // `bundle.yaml` arriving is the event
                if !root.join(BUNDLES_DIR).join(&name).join(BUNDLE_FILE).is_file() {
                    continue;
                }
                match crate::reload_bundle(&me, verbs::ReloadBundle { name: name.clone() }, &k).await {
                    Ok(r) => {
                        if let Some(e) = r.get("error").and_then(Value::as_str) {
                            eprintln!("  [bundle watch] {name}: reload: {e}");
                        }
                    }
                    Err(e) => eprintln!("  [bundle watch] {name}: reload: {e}"),
                }
            }
        }
    });
}

/// The bundle folders under `<root>/bundles/` now.
fn folders_of(root: &std::path::Path) -> Vec<String> {
    std::fs::read_dir(root.join(BUNDLES_DIR))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().to_str().map(str::to_string))
        .filter(|n| bundle_of(&format!("{BUNDLES_DIR}/{n}")).is_some())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_of_reads_paths_relative_to_the_store() {
        assert_eq!(bundle_of("bundles/board/renderer.js"), Some(("board".to_string(), false)));
        assert_eq!(bundle_of("bundles/board"), Some(("board".to_string(), true)));
        assert_eq!(bundle_of("bundles"), None);
        assert_eq!(bundle_of("prompt.md"), None);
    }
}
