//! E125 export_import — export a subtree through a real kernel, import it back (#268).
//!
//! A real host (`fantastic canvas`), a seeded three-level team of key-free agents
//! (`lead` > `mid` > `leaf`, exec bridges) that holds a key value, runtime fields and
//! row text, and that reaches the project's `files` agent from outside the subtree.
//!
//! a) `user export_subtree {agent_id: lead, path: out/team}` writes a blueprint folder:
//!    three agents nested (no `parent_id`), the inside grant by id, the outside grant a
//!    declared port `@files`, and no key, runtime field or row text in any file;
//!    the reply says `exported: 3` and lists the port; exporting into the same
//!    (now non-empty) folder again is refused (`exists`);
//! b) `import_subtree` under `newparent` without `approve` asks for approval and creates
//!    nothing; with `approve` and the port bound to `files` it makes three agents
//!    under `newparent` with fresh ids, records equal to the originals (what a
//!    blueprint carries), the inside grant on the new ids and the port grant on `files`.
//!
//! Every call is `host_call`, the way a canvas tab reaches the host.
//!
//! The Rust twin of `probe.py` (#779 wave 5b). `test.yaml` still runs the Python probe
//! until the canvas phase validates this one; run it by hand with
//! `fantastic-e2e probe src/tui/e2e/tests/canvas/E125_export_import`.

use fantastic_e2e::browser::canvas::host_call;
use fantastic_e2e::browser::export_live::{check_folder, strip, team_agents, OUTSIDE, TEAM};
use fantastic_e2e::browser::export_probe::nothing_in;
use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::rig::{Rig, FOLDER};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::time::{Duration, Instant};

pub const PROBE: Probe = Probe { id: "export_import", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// An original record as the import should leave it: its inside grants on the new ids; the outside
/// ones (the ports) were bound back to the agents they stood for, so they are what they were.
fn mapped(rec: &Value, ids: &HashMap<String, String>) -> Value {
    let mut out = strip(rec);
    for g in ["can_call", "callable_by"] {
        if let Some(m) = out.get(g).and_then(Value::as_object).cloned() {
            out[g] = Value::Object(m.into_iter().map(|(k, v)| (ids.get(&k).cloned().unwrap_or(k), v)).collect());
        }
    }
    out
}

/// Every declared port bound to the agent it stood for: `@files` -> files, `@connector:user` -> user.
fn bind_of(ports: &[String]) -> Value {
    Value::Object(ports.iter().map(|p| (p.clone(), json!(p.split_once(':').map_or(p.as_str(), |x| x.1).trim_start_matches('@')))).collect())
}

/// The reply's `ids` as old -> new, whether a list (in team order) or a map.
fn ids_of(b: &Value) -> HashMap<String, String> {
    match &b["ids"] {
        Value::Array(a) => TEAM.iter().zip(a).map(|(o, n)| ((*o).to_string(), n.as_str().unwrap_or("").to_string())).collect(),
        Value::Object(m) => m.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string())).collect(),
        _ => HashMap::new(),
    }
}

async fn run(rig: &Rig, orig: &Map<String, Value>, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let user = |payload: Value| host_call(rig.port, "user", payload);
    // a) export
    let out = rig.proj.join("out").join("team");
    let a = user(json!({"type": "export_subtree", "agent_id": "lead", "path": "out/team"})).await?;
    info.insert("export_reply".into(), a.clone());
    r.set("a1 the export reports three agents", a["exported"] == 3 && a.get("error").is_none());
    let ports: Vec<String> = a["ports"].as_array().into_iter().flatten().filter_map(|p| p.as_str().map(str::to_string)).collect();
    let bind = bind_of(&ports);
    info.insert("bind".into(), bind.clone());
    let at = format!("@{OUTSIDE}");
    r.set("a2 the reply lists the port @files, the rest connectors", ports.contains(&at) && ports.iter().all(|p| *p == at || p.starts_with("@connector:")));
    for (k, v) in check_folder(&out, &rig.proj, &TEAM, OUTSIDE, None) {
        r.set(&format!("a3 folder: {k}"), v);
    }
    let again = user(json!({"type": "export_subtree", "agent_id": "lead", "path": "out/team"})).await?;
    info.insert("again".into(), again.clone());
    r.set("a4 exporting into the non-empty folder is refused", again["reason"] == "exists");
    // b) import
    let base = rig.proj.join(".fantastic").join(format!("{FOLDER}/agents/newparent/agents"));
    let plan = user(json!({"type": "import_subtree", "path": "out/team", "parent_id": "newparent", "bind": bind})).await?;
    info.insert("plan".into(), plan.clone());
    r.set("b1 without approve: approval is asked", plan["approval_required"] == true);
    tokio::time::sleep(Duration::from_secs(1)).await;
    r.set("b2 and nothing is created", nothing_in(&base));
    let b = user(json!({"type": "import_subtree", "path": "out/team", "parent_id": "newparent", "bind": bind, "approve": true})).await?;
    info.insert("import_reply".into(), b.clone());
    let ids = ids_of(&b);
    info.insert("ids".into(), json!(ids));
    r.set("b3 three agents imported under newparent", b["imported"] == 3 && b["parent_id"] == "newparent");
    let fresh = |o: &str, n: &str| Regex::new(&format!(r"^{}_\d+$", regex::escape(o))).is_ok_and(|re| re.is_match(n));
    r.set("b4 each has a fresh id (the _<k> suffix)", ids.len() == TEAM.len() && TEAM.iter().all(|o| ids.contains_key(*o)) && ids.iter().all(|(o, n)| fresh(o, n)));
    // the records reach the disk on the loader's debounce
    let mut recs: HashMap<String, Value> = HashMap::new();
    let end = Instant::now() + Duration::from_secs(20);
    while Instant::now() < end && recs.len() < 3 {
        recs = ids.iter().filter_map(|(o, n)| rig.host_record(n).filter(fantastic_e2e::value::truthy).map(|v| (o.clone(), v))).collect();
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    info.insert("new_records".into(), json!(recs));
    r.set("b5 the three records are persisted", recs.len() == 3);
    let mut eq = Map::new();
    let empty = json!({});
    for o in TEAM {
        let mut want = mapped(&orig[o], &ids);
        want["id"] = ids.get(o).map_or(Value::Null, |n| json!(n));
        let got = recs.get(o).unwrap_or(&empty);
        let diff: Map<String, Value> = want.as_object().into_iter().flatten().filter(|(k, v)| got.get(k.as_str()).unwrap_or(&Value::Null) != *v).map(|(k, v)| (k.clone(), v.clone())).collect();
        eq.insert(o.to_string(), Value::Object(diff));
    }
    r.set("b6 the records equal the originals (what a blueprint carries)", recs.len() == 3 && !eq.values().any(|d| d.as_object().is_some_and(|m| !m.is_empty())));
    info.insert("record_diff".into(), Value::Object(eq));
    let (lead, mid) = (recs.get("lead").unwrap_or(&empty), recs.get("mid").unwrap_or(&empty));
    let id = |o: &str| ids.get(o).cloned().unwrap_or_default();
    r.set("b7 the inside grant points at the new ids", lead["can_call"][id("mid")] == "*" && mid["can_call"][id("leaf")] == "*");
    r.set("b8 the port grant points at files", lead["can_call"][OUTSIDE] == json!(["list"]));
    let (l, m, f) = (base.join(ids.get("lead").map_or("?", String::as_str)), id("mid"), id("leaf"));
    let nested = [l.join("agent.yaml"), l.join("agents").join(&m).join("agent.yaml"), l.join("agents").join(&m).join("agents").join(&f).join("agent.yaml")];
    r.set("b9 they nest lead > mid > leaf under newparent on disk", nested.iter().all(|p| p.is_file()));
    Ok(())
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    std::fs::create_dir_all(rig.proj.join("out"))?;
    let mut r = Checks::new();
    let mut info = Map::new();
    rig.init(&[], &team_agents(None, &json!({}), Some("newparent")), false).await?;
    // the team as the booted host holds it (it adds its baseline grants): what the export is compared with
    // The baseline grants reach the disk on the loader's debounce (a slow runner: seconds):
    // read the records once every one of them carries `$self`, or the "originals" are the seed.
    let mut orig = Map::new();
    let end = Instant::now() + Duration::from_secs(30);
    while Instant::now() < end {
        orig = TEAM.iter().map(|i| ((*i).to_string(), rig.host_record(i).unwrap_or_else(|| json!({})))).collect();
        if orig.values().all(|rec| rec["can_call"].get("$self").is_some()) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let res = run(&rig, &orig, &mut r, &mut info).await;
    rig.stop().await;
    res?;
    Ok(r.finish(&mut rig, info, 3000))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ports_bind_back_to_the_agent_they_stood_for() {
        let b = bind_of(&["@files".to_string(), "@connector:user".to_string()]);
        assert_eq!(b, json!({"@files": "files", "@connector:user": "user"}));
    }

    #[test]
    fn a_mapped_record_moves_inside_grants_to_the_new_ids_and_leaves_ports() {
        let ids: HashMap<String, String> = [("mid".to_string(), "mid_1".to_string())].into();
        let rec = json!({"id": "lead", "api_key": "k", "can_call": {"mid": "*", "files": ["list"]}});
        assert_eq!(mapped(&rec, &ids), json!({"id": "lead", "can_call": {"mid_1": "*", "files": ["list"]}}));
    }

    #[test]
    fn the_ids_come_as_a_list_in_team_order_or_a_map() {
        let l = ids_of(&json!({"ids": ["a_1", "b_1", "c_1"]}));
        assert_eq!(l["mid"], "b_1");
        assert_eq!(ids_of(&json!({"ids": {"lead": "lead_2"}}))["lead"], "lead_2");
        assert!(ids_of(&json!({})).is_empty());
    }
}
