//! E130 import_twice — a blueprint imported twice (#269).
//!
//! a) a hand-written blueprint `bp/` (squad > scout, lead; `lead` holds lines on `scout`
//!    and `@memory`) and a second store `memory2` to bind, both under `canvas_root`;
//! b) `import_subtree` WITHOUT `approve` under `team_home`, `@memory` bound to `memory2`:
//!    `approval_required`, 3 agents, fresh `*_1` ids, `reaches` and `ports` named, and the
//!    agent count UNCHANGED (a preview creates nothing);
//! c) the same call with `approve: true`: 3 imported, `*_1` ids, the parents right on disk,
//!    the new lead holds lines on scout_1 and memory2; no target's record changes
//!    (scout_1 holds no line, memory2's reflect is byte-equal);
//! d) imported again under the same parent: `*_2` ids, copy 1 untouched; a field edited on
//!    copy 1 leaves copy 2 as it was (two independent copies);
//! e) with `bind` omitted the call is refused `unbound_ports`, naming `@memory (memory)` and
//!    `pass bind`; nothing is created.
//!
//! The Rust twin of `probe.py` (#779 wave 5b). `test.yaml` still runs the Python probe
//! until the canvas phase validates this one; run it by hand with
//! `fantastic-e2e probe src/tui/e2e/tests/home/E130_import_twice`.

use fantastic_e2e::browser::blueprint::{agent_ids, exists, importing, record, send, world, write_team, PARENT, STORE};
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{cut, sorted_json, truthy};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

pub const PROBE: Probe = Probe { id: "import_twice", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// lead's lines as the blueprint writes them, on the new ids
fn lines_of(scout: &str) -> Value {
    json!({scout: {"call": ["*"]}, STORE: {"call": ["append", "read"]}})
}

fn bind() -> Value {
    json!({"@memory": STORE})
}

/// `memory2`'s reflect, as bytes to compare.
async fn snap(rig: &Rig) -> String {
    sorted_json(&send(rig, STORE, json!({"type": "reflect"}), 60.0).await)
}

fn id_values(v: &Value) -> BTreeSet<String> {
    v.as_object().into_iter().flatten().map(|(_, x)| x.as_str().unwrap_or("").to_string()).collect()
}

fn set_of(ids: &[&str]) -> BTreeSet<String> {
    ids.iter().map(|s| (*s).to_string()).collect()
}

fn put(r: &mut Map<String, Value>, k: &str, v: bool) {
    r.insert(k.into(), json!(v));
}

async fn drive(rig: &mut Rig, r: &mut Map<String, Value>, info: &mut Map<String, Value>) -> Result<()> {
    rig.start().await?;
    world(rig).await?;
    write_team(rig, "bp")?;
    let before = agent_ids(rig).await;
    put(r, "a0 the parent and the store to bind exist", before.iter().any(|i| i == PARENT) && exists(rig, STORE).await);
    let store_0 = snap(rig).await;

    // b) the preview
    let pre = importing(rig, "bp", PARENT, &bind(), &json!({})).await;
    info.insert("preview".into(), pre.clone());
    put(r, "b1 the preview asks for approval", pre["approval_required"] == true);
    put(r, "b2 it plans three agents with fresh _1 ids", pre["agents"] == 3 && pre["new_ids"] == json!({"squad": "squad_1", "lead": "lead_1", "scout": "scout_1"}));
    let lead_reach = pre["reaches"].as_array().into_iter().flatten().find(|x| x["id"] == "lead_1").cloned().unwrap_or_else(|| json!({}));
    put(r, "b3 it names what lead reaches and the port", lead_reach["can"] == json!([STORE, "scout_1"]) && pre["ports"] == bind());
    put(r, "b4 it created nothing", agent_ids(rig).await == before);

    // c) approved
    let done = importing(rig, "bp", PARENT, &bind(), &json!({"approve": true})).await;
    info.insert("imported".into(), done.clone());
    put(r, "c1 three agents imported with _1 ids", done["imported"] == 3 && id_values(&done["ids"]) == set_of(&["squad_1", "lead_1", "scout_1"]));
    let mut want: Vec<String> = before.clone();
    want.extend(["squad_1", "lead_1", "scout_1"].map(String::from));
    want.sort();
    put(r, "c2 the home holds them", agent_ids(rig).await == want);
    let mut parents = Map::new();
    for i in ["squad_1", "lead_1", "scout_1"] {
        parents.insert(i.into(), record(rig, i, 10.0).await["parent_id"].clone());
    }
    info.insert("parents_1".into(), Value::Object(parents.clone()));
    put(r, "c3 parents are right on disk", Value::Object(parents) == json!({"squad_1": PARENT, "lead_1": "squad_1", "scout_1": "squad_1"}));
    let lead = record(rig, "lead_1", 10.0).await;
    info.insert("lead_1".into(), lead.clone());
    put(
        r,
        "c4 lead's lines and store point at the new ids and the bound store",
        lead["can"] == lines_of("scout_1")
            && !lead["can"].as_object().into_iter().flatten().any(|(k, _)| k.starts_with('@'))
            && lead["memory_store_id"] == STORE
            && !lead.to_string().contains("@memory"),
    );
    let scout = record(rig, "scout_1", 10.0).await;
    put(r, "c5 scout holds no line and nothing names lead_1", truthy(&scout) && !truthy(&scout["can"]) && !scout.to_string().contains("lead_1"));
    put(r, "c6 the bound store's record is unchanged", snap(rig).await == store_0);

    // d) twice: two independent copies
    let again = importing(rig, "bp", PARENT, &bind(), &json!({"approve": true})).await;
    info.insert("imported_2".into(), again.clone());
    put(r, "d1 the second import has _2 ids", again["imported"] == 3 && id_values(&again["ids"]) == set_of(&["squad_2", "lead_2", "scout_2"]));
    let now = agent_ids(rig).await;
    put(r, "d2 the first copy is still there", ["squad_1", "lead_1", "scout_1"].iter().all(|i| now.iter().any(|n| n == i)));
    put(r, "d3 the second copy is under the same parent", record(rig, "squad_2", 10.0).await["parent_id"] == PARENT);
    put(r, "d4 the second copy holds its own lines; the bound store is still unchanged", record(rig, "lead_2", 10.0).await["can"] == lines_of("scout_2") && snap(rig).await == store_0);
    let edit = send(rig, "kernel_state", json!({"type": "update_agent", "id": "lead_1", "description": "edited"}), 60.0).await;
    info.insert("edit".into(), edit);
    let end = Instant::now() + Duration::from_secs(10);
    while Instant::now() < end && record(rig, "lead_1", 1.0).await["description"] != "edited" {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    put(r, "d5 editing copy 1 changes copy 1", record(rig, "lead_1", 10.0).await["description"] == "edited");
    put(r, "d6 copy 2 is unchanged", record(rig, "lead_2", 10.0).await["description"] == "first");

    // e) the port left unbound
    let n = agent_ids(rig).await;
    let refused = importing(rig, "bp", PARENT, &json!({}), &json!({"approve": true})).await;
    info.insert("unbound".into(), refused.clone());
    let msg = refused["error"].as_str().unwrap_or("").to_string();
    put(r, "e1 an unbound port is refused", refused["reason"] == "unbound_ports" && msg.contains("@memory (memory)") && msg.contains("pass bind"));
    put(r, "e2 nothing was created", agent_ids(rig).await == n);
    Ok(())
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    let (mut r, mut info) = (Map::new(), Map::new());
    let res = drive(&mut rig, &mut r, &mut info).await;
    rig.stop().await;
    res?;
    rig.summary.insert("checks".into(), Value::Object(r.clone()));
    rig.summary.insert("info".into(), Value::Object(info.clone()));
    let failed: Vec<&str> = r.iter().filter(|(_, v)| !truthy(v)).map(|(k, _)| k.as_str()).collect();
    println!("{}", cut(&serde_json::to_string_pretty(&info)?, 3000));
    let note = format!("{}/{} pass{}", r.len() - failed.len(), r.len(), if failed.is_empty() { String::new() } else { format!(" — failed: {}", failed.join("; ")) });
    Ok(rig.finish(!r.is_empty() && failed.is_empty(), &note))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lead_holds_lines_on_its_scout_and_the_store() {
        let l = lines_of("scout_2");
        assert_eq!(l["scout_2"], json!({"call": ["*"]}));
        assert_eq!(l[STORE], json!({"call": ["append", "read"]}));
        assert_eq!(bind(), json!({"@memory": "memory2"}));
    }

    #[test]
    fn the_new_ids_are_read_as_a_set() {
        assert_eq!(id_values(&json!({"a": "x_1", "b": "y_1"})), set_of(&["y_1", "x_1"]));
        assert!(id_values(&Value::Null).is_empty());
    }
}
