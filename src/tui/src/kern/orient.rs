//! The state folder's `readme.md`, rewritten from the live values at every boot.
//!
//! What it says about the tree is READ with calls (the root's `reflect`, the MCP config
//! bridge's `reflect`), and the file is WRITTEN with a call to the persistence bridge's `write`
//! (the root's `store_id`): the shell touches no file. Every call is the operator's, answered
//! in its continuation; nothing waits.

use std::path::Path;

use serde_json::{json, Value};

use fantastic_host::Host;

/// `- <id> (<handler_module>) <display name>` for each child of node `id` in the reflected
/// `tree`, sorted.
fn children_of(tree: &Value, id: &str) -> Vec<String> {
    fn find<'a>(n: &'a Value, id: &str) -> Option<&'a Value> {
        if n["id"].as_str() == Some(id) {
            return Some(n);
        }
        n["children"].as_array()?.iter().find_map(|c| find(c, id))
    }
    let mut rows: Vec<String> = find(tree, id)
        .and_then(|n| n["children"].as_array())
        .map(|kids| {
            kids.iter()
                .map(|a| {
                    let handler = a["handler_module"].as_str().unwrap_or_default();
                    let name = a["display_name"].as_str().unwrap_or_default();
                    format!(
                        "- `{}` ({handler}) {name}",
                        a["id"].as_str().unwrap_or_default()
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    rows.sort();
    rows
}

/// The readme's text from the live values.
fn body_of(tree: &Value, root: &str, mcp: &str, state: &Path, work: &Path) -> String {
    // `prompt.md` is in the state folder itself: its view's `path` on the `store` bridge
    let prompt = state.join(crate::kern::prompt::FILE).display().to_string();
    let bin = std::env::current_exe()
        .map_or_else(|_| "fantastic".to_string(), |p| p.display().to_string());
    let mut body = crate::text(
        "readme.head",
        &[
            ("state", &state.display().to_string()),
            ("work", &work.display().to_string()),
            ("prompt", &prompt),
            ("mcp", mcp),
            ("bin", &bin),
        ],
    );
    body.push('\n');
    for r in children_of(tree, root) {
        body.push_str(&r);
        body.push('\n');
    }
    body
}

/// (Re)write `<state>/readme.md` from the live values, on every boot: the two folders, the
/// state layout, where `prompt.md` and `.mcp.json` are, how to reach the running kernel, and
/// the main agents. Each call is answered in its continuation; a trouble is logged when its
/// call settles. A root naming no store is the one answer at once.
pub async fn write_readme(h: &Host, state: &Path, work: &Path) -> Result<(), String> {
    let Some(store) = h.store_id() else {
        return Err(crate::text("readme.no_store", &[]));
    };
    let (state, work) = (state.to_path_buf(), work.to_path_buf());
    let host = h.clone();
    h.operator_then(
        &h.root,
        json!({"type": "reflect", "tree": "all", "detail": "full"}),
        move |out| async move {
            let tree = out.result["tree"].clone();
            let host2 = host.clone();
            let write = move |mcp: String| async move {
                let body = body_of(&tree, host2.root.as_str(), &mcp, &state, &work);
                host2
                    .operator_then(
                        &store,
                        json!({"type": "write", "path": "readme.md", "bytes": body}),
                        |out| async move {
                            if let Some(e) = out.result.get("error").and_then(Value::as_str) {
                                tracing::warn!("readme.md: {e}");
                            }
                        },
                    )
                    .await;
            };
            // the bridge the mcp leg names (`file_bridge_id`)
            let bridge = match crate::kern::mcp_config::leg_and_bridge(&host) {
                Ok((_, b)) if host.kernel.exists(&b) => b,
                Ok((_, b)) => return write(crate::text("readme.no_bridge", &[("b", &b)])).await,
                Err(e) => return write(format!("({e})")).await,
            };
            host.operator_then(
                &bridge.clone(),
                json!({"type": "reflect", "tree": "none"}),
                move |out| async move {
                    let mcp = out.result["root"].as_str().map_or_else(
                        || crate::text("readme.no_root", &[("bridge", &bridge)]),
                        |d| {
                            Path::new(d)
                                .join(crate::kern::mcp_config::FILE)
                                .display()
                                .to_string()
                        },
                    );
                    write(mcp).await;
                },
            )
            .await;
        },
    )
    .await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_readme_lists_the_children_of_the_root_from_the_reflected_tree() {
        let tree = json!({"id": "kernel", "children": [
            {"id": "web", "handler_module": "web.tools", "display_name": "web", "children": [
                {"id": "mcp", "handler_module": "web_mcp.tools", "display_name": "mcp", "children": []},
            ]},
            {"id": "store", "handler_module": "file_bridge.tools", "display_name": "store", "children": []},
        ]});
        let body = body_of(
            &tree,
            "kernel",
            "/s/.mcp.json",
            Path::new("/s"),
            Path::new("/w"),
        );
        assert!(
            body.contains("- `store` (file_bridge.tools) store"),
            "{body}"
        );
        assert!(body.contains("- `web` (web.tools) web"), "{body}");
        assert!(body.contains("`/s/.mcp.json`"), "{body}");
        assert!(
            !body.contains("- `mcp`"),
            "only the root's own children: {body}"
        );
    }

    /// The readme is written whatever the MCP config's state is: it names the file, or why
    /// there is none.
    #[tokio::test]
    async fn the_readme_names_the_mcp_config_or_why_there_is_none() {
        use crate::kern::scripted::{host, Scripted};
        use fantastic_host::find::MCP_LEG;
        const BRIDGE: &str = "file_bridge.tools";
        let store = ("store", BRIDGE, json!({}));
        let leg = ("leg", MCP_LEG, json!({"file_bridge_id": "cfg"}));
        let cfg = ("cfg", BRIDGE, json!({}));
        let file = Path::new("/s/cfg").join(".mcp.json").display().to_string();
        for (tag, agents, root, says) in [
            (
                "no-leg",
                vec![store.clone()],
                json!({}),
                "(the tree holds no `web_mcp.tools` agent)",
            ),
            (
                "no-bridge",
                vec![store.clone(), leg.clone()],
                json!({}),
                "(the `cfg` agent is missing)",
            ),
            (
                "no-root",
                vec![store.clone(), leg.clone(), cfg.clone()],
                json!({}),
                "(the `cfg` agent has no root)",
            ),
            (
                "named",
                vec![store, leg, cfg],
                json!({"root": "/s/cfg"}),
                file.as_str(),
            ),
        ] {
            let (bridge, asked) = Scripted::new(json!({"reflect": root}));
            let (h, dir) = host(
                &format!("readme-{tag}"),
                json!({"store_id": "store"}),
                &agents,
                vec![(BRIDGE, bridge)],
            );
            let done = write_readme(&h, Path::new("/s"), Path::new("/w")).await;
            assert_eq!(done, Ok(()));
            drop(h);
            let calls = asked.all().await;
            let written: Vec<_> = calls.iter().filter(|c| c.1["type"] == "write").collect();
            let [(to, p)] = written.as_slice() else {
                panic!("{tag}: written once: {calls:?}");
            };
            assert_eq!((to.as_str(), &p["path"]), ("store", &json!("readme.md")));
            let body = p["bytes"].as_str().unwrap();
            assert!(body.contains(&format!("- `.mcp.json`: `{says}`")), "{body}");
            assert!(body.contains("- `store` (file_bridge.tools)"), "{body}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[tokio::test]
    async fn a_root_with_no_store_has_no_readme() {
        let (h, dir) = crate::kern::scripted::host("readme-none", json!({}), &[], vec![]);
        let e = write_readme(&h, &dir, &dir).await.unwrap_err();
        assert!(e.contains("no `store_id`"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
