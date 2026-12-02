//! THE BLUEPRINT FIXTURE for the import tests (#269): E130, E131, E132 and E133 share it
//! 
//!
//! A running `fantastic canvas` in `rig.proj` is the kernel; a blueprint is a folder under
//! `rig.proj` (the verb takes paths relative to the running dir, and refuses `..`). The
//! blueprints are written by hand, the way a person edits an exported one: nesting is the
//! parent, `@memory` is a port (an outside reference the importer binds).
//!
//! ```ignore
//! let mut rig = Rig::new(&ctx.dir, false)?; rig.build(&[], None).await?; rig.make_home(None, "plug")?; rig.start().await?;
//! world(&rig).await?;                       // `team_home` (the parent) and `memory2` (a store to bind), under `canvas_root`
//! write_team(&rig, "bp")?;                  // squad > lead, scout  (lead holds lines on scout and `@memory`)
//! let reply = importing(&rig, "bp", PARENT, &json!({"@memory": "memory2"}), &json!({"approve": true})).await;
//! ```

use crate::mcp::session::{result_of_on, LEG, OPERATOR};
use super::rig::Rig;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// The landing parent.
pub const PARENT: &str = "team_home";
/// The second memory store to bind.
pub const STORE: &str = "memory2";
/// The main canvas: the `mcp` leg (`fantastic send`) holds `create` on its tree.
pub const WHERE: &str = "canvas_root";

/// The team blueprint.
pub const TEAM: &str = "agents:
  - id: squad
    handler_module: ram_store.tools
    agents:
      # scout before lead: a line names an id that already exists (an agent's
      # write of a line on a missing id is the unknown answer)
      - id: scout
        handler_module: ram_store.tools
      - id: lead
        handler_module: ram_store.tools
        description: first
        can: {scout: {call: ['*']}, '@memory': {call: [append, read]}}
        memory_store_id: '@memory'
ports:
  '@memory': {kind: memory, why: the notes it keeps, used_by: [lead]}
";

/// The same team with no port: nothing to bind.
pub const PLAIN: &str = "agents:
  - id: crew
    handler_module: ram_store.tools
    agents:
      - id: deckhand
        handler_module: ram_store.tools
      - id: mate
        handler_module: ram_store.tools
        description: first
        can: {deckhand: {call: ['*']}}
";

/// One call into the running kernel through its MCP channel, as `fantastic send` makes it
/// (the operator's; the narrow `mcp` leg's when `rig.leg`): the ack, then the item's `result` from the session's settle notification (#795).
pub async fn send(rig: &Rig, target: &str, payload: Value, timeout: f64) -> Value {
    result_of_on(&rig.proj.join(".fantastic"), if rig.leg { LEG } else { OPERATOR }, target, payload, timeout).await
}

/// Every agent of the import's landing subtree (`PARENT` and all under it), as the leg sees
/// it (`reflect tree=ids`, following `next`).
pub async fn agent_ids(rig: &Rig) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    let mut after: Option<String> = None;
    loop {
        let mut payload = json!({"type": "reflect", "tree": "ids"});
        if let Some(a) = &after {
            payload["after"] = json!(a);
        }
        let page = send(rig, PARENT, payload, 60.0).await;
        for x in page["tree"].as_array().into_iter().flatten() {
            match x {
                Value::String(s) => ids.push(s.clone()),
                Value::Object(_) if x["id"].as_str().is_some_and(|s| !s.is_empty()) => ids.push(x["id"].as_str().unwrap_or("").to_string()),
                _ => {}
            }
        }
        after = page["next"].as_str().filter(|s| !s.is_empty()).map(str::to_string);
        if after.is_none() {
            ids.sort();
            return ids;
        }
    }
}

/// Every agent record the kernel has saved, read from disk (the project's `.fantastic` and
/// the home), not through the leg: the whole tree, also where the leg's `reflect` gets the
/// unknown answer.
#[must_use]
pub fn record_ids(rig: &Rig) -> Vec<String> {
    let mut out: Vec<String> = [rig.proj.join(".fantastic"), rig.home.clone()]
        .iter()
        .flat_map(|root| crate::oslayer::walk(root))
        .filter(|f| f.file_name().is_some_and(|n| n == "agent.yaml"))
        .filter_map(|f| f.parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()))
        .collect();
    out.sort();
    out
}

/// Whether the leg reaches `agent_id`: its `reflect` is not the unknown answer.
pub async fn exists(rig: &Rig, agent_id: &str) -> bool {
    let r = send(rig, agent_id, json!({"type": "reflect"}), 60.0).await;
    crate::value::truthy(&r) && !(r["reason"] == "unknown_agent" && r["error"] == format!("no agent '{agent_id}'"))
}

/// The parent every import goes under, and a second memory store to bind; both under the
/// main canvas, where the leg's `create` line reaches.
///
/// # Errors
/// A create was refused.
pub async fn world(rig: &Rig) -> crate::Result<()> {
    for payload in [
        json!({"type": "create_agent", "handler_module": "ram_store.tools", "id": PARENT, "parent_id": WHERE}),
        json!({"type": "create_agent", "handler_module": "sqlite_store.tools", "id": STORE, "parent_id": WHERE, "path": format!("{STORE}.db")}),
    ] {
        let made = send(rig, "kernel_state", payload, 60.0).await;
        if made.get("error").is_some() {
            return Err(format!("world: create refused: {made}").into());
        }
    }
    Ok(())
}

/// A blueprint folder under the project: `blueprint.yaml` and the extra files.
///
/// # Errors
/// A file cannot be written.
pub fn write_blueprint(rig: &Rig, folder: &str, yaml_text: &str, files: &[(&str, &str)]) -> crate::Result<PathBuf> {
    let d = rig.proj.join(folder);
    std::fs::create_dir_all(&d)?;
    std::fs::write(d.join("blueprint.yaml"), yaml_text)?;
    for (name, text) in files {
        let p = d.join(name);
        std::fs::create_dir_all(p.parent().unwrap_or(&d))?;
        std::fs::write(p, text)?;
    }
    Ok(d)
}

/// [`TEAM`] under `folder`.
///
/// # Errors
/// A file cannot be written.
pub fn write_team(rig: &Rig, folder: &str) -> crate::Result<PathBuf> {
    write_blueprint(rig, folder, TEAM, &[])
}

/// `user.import_subtree`; `flags` are `approve` / `allow_code` as given (a string is sent as a string).
pub async fn importing(rig: &Rig, folder: &str, parent: &str, bind: &Value, flags: &Value) -> Value {
    let mut payload = json!({"type": "import_subtree", "path": folder, "parent_id": parent, "bind": if bind.is_null() { json!({}) } else { bind.clone() }});
    for (k, v) in flags.as_object().into_iter().flatten() {
        payload[k] = v.clone();
    }
    send(rig, "user", payload, 60.0).await
}

/// An agent's record on disk (the kernel writes it a moment after creating it), or `{}`.
pub async fn record(rig: &Rig, agent_id: &str, secs: f64) -> Value {
    let end = Instant::now() + Duration::from_secs_f64(secs);
    while Instant::now() < end {
        if let Some(rec) = rig.host_record(agent_id) {
            return rec;
        }
        // NO EVENT: the record lands on disk with no notice to the run
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    json!({})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_team_blueprints_parse_with_their_port() {
        let t: Value = serde_yaml::from_str(TEAM).unwrap();
        assert_eq!(t["agents"][0]["agents"][1]["memory_store_id"], "@memory");
        assert_eq!(t["ports"]["@memory"]["used_by"], json!(["lead"]));
        let p: Value = serde_yaml::from_str(PLAIN).unwrap();
        assert!(p.get("ports").is_none());
    }

    #[test]
    fn a_blueprint_folder_holds_its_extra_files() {
        let d = crate::oslayer::mkdtemp("e2e-unit-bp-").unwrap();
        std::fs::write(d.join("test.yaml"), "id: unit_bp\n").unwrap();
        let mut rig = Rig::new(&d, false).unwrap();
        rig.proj = d.join("proj");
        let f = write_blueprint(&rig, "bp", "agents: []\n", &[("code/x.py", "pass\n")]).unwrap();
        assert!(f.join("blueprint.yaml").is_file() && f.join("code/x.py").is_file());
        write_team(&rig, "bp2").unwrap();
        assert!(rig.proj.join("bp2/blueprint.yaml").is_file());
        let _ = std::fs::remove_dir_all(rig.art.clone());
        let _ = std::fs::remove_dir_all(d);
    }
}
