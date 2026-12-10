//! E64 mcp_config — `.mcp.json` in the `mcp_config` bridge's own folder (nothing outside `.fantastic`), kept by the `mcp` leg
//! through its own writable bridge (`mcp_config`), at every boot:
//!
//! Why whole product: the launcher writes `.mcp.json` at every boot of the real binary, with another server's key order untouched, and a second boot leaves it byte-identical.
//!
//! a) a file with ANOTHER server already in it: after the first boot it also holds
//!    `mcpServers.fantastic = {command: <the binary, absolute>, args: [mcp]}`, the
//!    other server (and its key order) untouched;
//! b) a second boot leaves the file byte-identical (written only when it changed);
//! c) the leg reports no `mcp_config_error`; the bridge (root `@self`) exposes only `.mcp.json`; no `.mcp.json` at the root.

use fantastic_e2e::mcp::session::result_of;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::truthy;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::path::Path;

pub const PROBE: Probe = Probe { id: "mcp_config", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

fn other() -> Value {
    json!({"z_other": {"command": "/opt/other/bin/srv", "args": ["--stdio"], "env": {"K": "v"}}})
}

async fn drive(rig: &mut Rig, r: &mut Map<String, Value>, info: &mut Map<String, Value>) -> Result<()> {
    // the first boot writes it; then another server is put in it by hand, and
    // the next boot keeps that one and sets its own entry again
    rig.init(&[], &[], false).await?;
    // the bridge's own folder, wherever the blueprint puts it (under the `mcp` leg)
    let cfg = fantastic_e2e::oslayer::walk(&rig.proj.join(".fantastic").join("agents"))
        .into_iter()
        .find(|f| f.ends_with("mcp_config/agent.yaml"))
        .and_then(|f| f.parent().map(|d| d.join(".mcp.json")))
        .ok_or("no mcp_config bridge on disk")?;
    info.insert("cfg".into(), json!(cfg.strip_prefix(&rig.proj).unwrap_or(&cfg).to_string_lossy()));
    // the first boot's write is deferred the same way (#795): wait for the file (60 s is the failure guard)
    let written = fantastic_e2e::fswatch::until(cfg.parent().expect("a parent"), || cfg.exists(), 60.0).await;
    r.insert("written_on_first_boot".into(), json!(written));
    rig.stop().await;
    std::fs::create_dir_all(cfg.parent().expect("a parent"))?;
    // json.dumps(indent=2)
    std::fs::write(&cfg, serde_json::to_string_pretty(&json!({"mcpServers": other(), "keep": 1}))?)?;
    rig.start().await?;
    // the leg's boot writes the file after its own reply (a deferred settle, #795), so
    // `start` returning does not mean it is written: wait on the file until it holds an
    // entry for this server (60 s is the failure guard, not a delay)
    let dir = cfg.parent().expect("a parent").to_path_buf();
    let has_entry = || {
        std::fs::read_to_string(&cfg).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).is_some_and(|d| d["mcpServers"].get("fantastic").is_some())
    };
    fantastic_e2e::fswatch::until(&dir, has_entry, 60.0).await;
    let doc: Value = serde_json::from_str(&std::fs::read_to_string(&cfg)?)?;
    info.insert("file".into(), doc.clone());
    let servers = doc["mcpServers"].as_object().cloned().unwrap_or_default();
    let fan = servers.get("fantastic").cloned().unwrap_or_else(|| json!({}));
    let command = fan["command"].as_str().unwrap_or("");
    let binary = rig.binary.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    r.insert(
        "entry".into(),
        json!(fan["args"] == json!(["mcp"]) && Path::new(command).is_absolute() && Path::new(command).file_name().is_some_and(|n| n.to_string_lossy() == binary)),
    );
    r.insert("other_kept".into(), json!(servers.get("z_other") == Some(&other()["z_other"]) && doc["keep"] == 1 && servers.keys().next().map(String::as_str) == Some("z_other")));
    let before = std::fs::read(&cfg)?;
    rig.stop().await;
    rig.start().await?;
    // the ack, then the result from the session's settle notification (#795); the
    // file is read after the leg has answered, not right after `start`
    let mut refl = result_of(&rig.proj.join(".fantastic"), "mcp", json!({"type": "reflect", "tree": "none"}), 60.0).await;
    r.insert("unchanged_on_reboot".into(), json!(std::fs::read(&cfg)? == before));
    if refl.get("error").is_some() && refl.as_object().map_or(0, Map::len) == 1 {
        refl = json!({});
    }
    let leg: Map<String, Value> = ["file_bridge_id", "mcp_config_file", "mcp_config_error"].iter().map(|k| ((*k).to_string(), refl[*k].clone())).collect();
    info.insert("leg".into(), Value::Object(leg));
    r.insert("no_error".into(), json!(truthy(&refl) && !truthy(&refl["mcp_config_error"])));
    let b = fantastic_e2e::oslayer::walk(&rig.proj.join(".fantastic").join("agents"))
        .into_iter()
        .find(|f| f.ends_with("mcp_config/agent.yaml"))
        .map_or_else(|| json!({}), |f| fantastic_e2e::browser::canvas::yaml_or_empty(&f));
    // nothing is created outside `.fantastic` (owner 2026-10-12: no pollution)
    let mut outside: Vec<String> = std::fs::read_dir(&rig.proj)?.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n != ".fantastic").collect();
    outside.sort();
    r.insert("nothing_outside_fantastic".into(), json!(outside.is_empty()));
    info.insert("outside".into(), json!(outside));
    r.insert("bridge_only_file".into(), json!(b["allow"] == json!([".mcp.json"]) && b["root"] == "@self" && !truthy(&b["readonly"])));
    Ok(())
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    std::fs::create_dir_all(&rig.proj)?;
    let (mut r, mut info) = (Map::new(), Map::new());
    let res = drive(&mut rig, &mut r, &mut info).await;
    rig.stop().await;
    res?;
    let ok = r.values().all(truthy);
    let failed: Vec<&str> = r.iter().filter(|(_, v)| !truthy(v)).map(|(k, _)| k.as_str()).collect();
    rig.summary.insert("checks".into(), Value::Object(r.clone()));
    rig.summary.insert("info".into(), Value::Object(info));
    let note = if ok { "all checks pass".to_string() } else { format!("failed: {}", failed.join(", ")) };
    Ok(rig.finish(ok, &note))
}
