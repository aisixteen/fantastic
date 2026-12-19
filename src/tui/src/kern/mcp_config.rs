//! THE PROJECT'S MCP CONFIG — `.mcp.json`, in the folder of its own bridge
//! (`<state>/agents/user/agents/web/agents/mcp/agents/mcp_config/`), kept by the
//! `mcp` leg itself (owner 2026-10-08; inside the state folder: a project is never
//! polluted). A coding CLI points at it (`claude --mcp-config <that file>`;
//! `<state>/readme.md` names the path) to find THIS kernel:
//! `mcpServers.fantastic = {command: <this binary>, args: [mcp]}`. Only the `mcp`
//! agent writes that file, through its own bridge (`fantastic-web-mcp`: on its
//! boot, read → set its entry → write if changed, every other server kept).
//!
//! Both records are the blueprint's: the leg the root names (`mcp_id`), which names its
//! bridge in `file_bridge_id` + `mcp_config_file` and reaches it by position, and that
//! bridge, a WRITABLE file_bridge rooted at `@self` exposing only [`FILE`] ([`leg_and_bridge`]). The leg's boot writes the
//! file; [`check`] reports its `mcp_config_error`, if any.

use serde_json::{json, Value};

use fantastic_host::cps::Done;
use fantastic_host::Host;

/// The file, in the bridge's own folder.
pub const FILE: &str = ".mcp.json";

/// The leg's `mcp_config_error` after its boot, as an `Err`, when the write failed: its
/// `reflect` is a call (#795), and `done` gets the answer with the settle.
pub async fn check(h: &Host, done: Done<Result<(), String>>) {
    let (leg, bridge) = match leg_and_bridge(h) {
        Ok(b) => b,
        Err(e) => return done(Err(e)).await,
    };
    if !h.kernel.exists(&bridge) {
        return done(Err(format!(
            "`{leg}`'s bridge `{bridge}` is not in the tree"
        )))
        .await;
    }
    h.operator_then(
        &leg,
        json!({"type": "reflect", "tree": "none"}),
        move |out| async move {
            done(
                match out.result.get("mcp_config_error").and_then(Value::as_str) {
                    Some(e) => Err(format!("{FILE}: {e}")),
                    None => Ok(()),
                },
            )
            .await;
        },
    )
    .await;
}

/// The leg the root names (`mcp_id`) and the bridge its record names
/// (`file_bridge_id`, [`fantastic_web_mcp::CONFIG_BRIDGE_FIELD`]), or why there is none.
pub fn leg_and_bridge(h: &Host) -> Result<(String, String), String> {
    let leg = h.root_id(fantastic_host::ids::MCP)?;
    let field = fantastic_web_mcp::CONFIG_BRIDGE_FIELD;
    let bridge = h
        .kernel
        .resolve_target(&leg)
        .ok_or_else(|| format!("`{leg}` is not in the tree"))?
        .record()
        .meta
        .get(field)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| format!("`{leg}` names no `{field}`"))?;
    Ok((leg, bridge))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fantastic_kernel::AgentId;
    use serde_json::Map;

    /// #1125: the bridge is the one the leg the root names names in `file_bridge_id`; a leg
    /// naming none is said by the field.
    #[tokio::test]
    async fn the_bridge_is_the_one_the_named_leg_names() {
        let dir = std::env::temp_dir().join(format!("fc-mcp-config-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let h = crate::kern::web::canvas_tree_tests::harness(&dir);
        fantastic_kernel::test_support::update(
            &h.kernel,
            &AgentId::from("kernel"),
            Map::from_iter([(fantastic_host::ids::MCP.to_string(), json!("leg2"))]),
        );
        assert_eq!(leg_and_bridge(&h).unwrap_err(), "`leg2` is not in the tree");
        let made = fantastic_host::cps::op(&h, "kernel", json!({"type": "create_agent", "parent_id": "kernel", "id": "leg2", "handler_module": fantastic_core::HANDLER_MODULE})).await;
        assert!(made.result.get("error").is_none(), "{:?}", made.result);
        assert_eq!(
            leg_and_bridge(&h).unwrap_err(),
            "`leg2` names no `file_bridge_id`"
        );
        fantastic_kernel::test_support::update(
            &h.kernel,
            &AgentId::from("leg2"),
            Map::from_iter([("file_bridge_id".to_string(), json!("cfg2"))]),
        );
        assert_eq!(
            leg_and_bridge(&h).unwrap(),
            ("leg2".to_string(), "cfg2".to_string())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
