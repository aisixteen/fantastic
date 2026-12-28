//! THE PROJECT'S MCP CONFIG — `.mcp.json`, in the folder of its own bridge
//! (`<state>/agents/web/agents/mcp/agents/mcp_config/`), kept by the
//! `mcp` leg itself (owner 2026-10-08; inside the state folder: a project is never
//! polluted). A coding CLI points at it (`claude --mcp-config <that file>`;
//! `<state>/readme.md` names the path) to find THIS kernel:
//! `mcpServers.fantastic = {command: <this binary>, args: [mcp]}`. Only the `mcp`
//! agent writes that file, through its own bridge (`fantastic-web-mcp`: on its
//! boot, read → set its entry → write if changed, every other server kept).
//!
//! Both records are the blueprint's: the coding CLI's leg (found by its bundle), which names its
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
        return done(Err(crate::text(
            "leg.no_bridge",
            &[("leg", &leg.to_string()), ("bridge", &bridge.to_string())],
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

/// The coding CLI's leg (found by its bundle, `web_mcp.tools`, #920) and the bridge its
/// record names (`file_bridge_id`, [`fantastic_web_mcp::CONFIG_BRIDGE_FIELD`]), or why there
/// is none.
pub fn leg_and_bridge(h: &Host) -> Result<(String, String), String> {
    let leg = fantastic_host::find::one(&h.kernel, fantastic_host::find::MCP_LEG)?;
    let field = fantastic_web_mcp::CONFIG_BRIDGE_FIELD;
    let bridge = h
        .kernel
        .resolve_target(&leg)
        .ok_or_else(|| crate::text("leg.gone", &[("leg", &leg.to_string())]))?
        .record()
        .meta
        .get(field)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| {
            crate::text(
                "leg.unnamed",
                &[("leg", &leg.to_string()), ("field", &field.to_string())],
            )
        })?;
    Ok((leg, bridge))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fantastic_kernel::AgentId;
    use serde_json::Map;

    /// #920: the leg is the coding CLI's leg found by its bundle, and the bridge is the one
    /// it names in `file_bridge_id`; a leg naming none is said by the field.
    #[tokio::test]
    async fn the_bridge_is_the_one_the_leg_found_by_bundle_names() {
        let dir = std::env::temp_dir().join(format!("fc-mcp-config-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let h = crate::kern::web::canvas_tree_tests::harness(&dir);
        assert!(leg_and_bridge(&h)
            .unwrap_err()
            .contains("no `web_mcp.tools` agent"));
        fantastic_kernel::test_support::register(
            &h.kernel,
            fantastic_kernel::Agent::new(
                AgentId::from("leg2"),
                Some(fantastic_web_mcp::HANDLER_MODULE.to_string()),
                Some(AgentId::from("kernel")),
                Map::new(),
                dir.join(".fantastic"),
                false,
            ),
        );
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

    /// The check after the leg's boot: no leg, no bridge and a write that failed are each
    /// said; a leg that reports no error is fine.
    #[tokio::test]
    async fn a_config_that_could_not_be_written_is_said() {
        use crate::kern::scripted::{host, Scripted};
        use fantastic_host::{cps::run, find::MCP_LEG};
        let leg = ("leg", MCP_LEG, json!({"file_bridge_id": "cfg"}));
        let bridge = ("cfg", "file_bridge.tools", json!({}));
        let failed = json!({"mcp_config_error": "read only"});
        for (tag, agents, reflect, want) in [
            (
                "none",
                vec![],
                json!({}),
                Err("the tree holds no `web_mcp.tools` agent"),
            ),
            (
                "no-bridge",
                vec![leg.clone()],
                json!({}),
                Err("`leg`'s bridge `cfg` is not in the tree"),
            ),
            (
                "failed",
                vec![leg.clone(), bridge.clone()],
                failed,
                Err(".mcp.json: read only"),
            ),
            ("fine", vec![leg, bridge], json!({"id": "leg"}), Ok(())),
        ] {
            let (stand_in, _) = Scripted::new(json!({"reflect": reflect}));
            let (h, dir) = host(
                &format!("mcp-config-{tag}"),
                json!({}),
                &agents,
                vec![(MCP_LEG, stand_in)],
            );
            let got = run(|d| check(&h, d)).await;
            assert_eq!(got, want.map_err(str::to_string), "{tag}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}
