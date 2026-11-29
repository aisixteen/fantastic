//! Shared pieces of the export/import e2e tests (#268): a three-level team of real, key-free
//! host agents seeded under the root view's backend folder, the checks every export folder
//! must pass, and the record comparison a round trip needs (`_lib/export_live.py`).
//!
//! The team is `lead` > `mid` > `leaf` (exec bridges: they load without a model):
//!   - `lead` holds one line, OUTSIDE the subtree, on `files` (it must become a port);
//!   - `mid` holds no line (it reaches `leaf` by position);
//!   - `leaf` holds a line on `lead` (outside `leaf`'s own tree, inside the team: it must stay an id);
//!   - every record carries something that must NOT reach the folder: a key value, a runtime
//!     field, row text and (when asked) an absolute path.

use super::rig::FOLDER;
use regex::Regex;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

/// The key value no export may carry.
pub const SECRET: &str = "sk-e2e-SECRET";
/// The row text no export may carry.
pub const ROW: &str = "the e2e conversation row";
/// The team's ids, top first.
pub const TEAM: [&str; 3] = ["lead", "mid", "leaf"];
/// The outside agent the team reaches (the project's own file bridge).
pub const OUTSIDE: &str = "files";

/// Where `lead` lives: under the root view's backend folder.
#[must_use]
pub fn lead_at() -> String {
    FOLDER.to_string()
}

/// Where `mid` lives: under `lead`.
#[must_use]
pub fn mid_at() -> String {
    format!("{FOLDER}/agents/lead")
}

/// Where `leaf` lives: under `mid`.
#[must_use]
pub fn leaf_at() -> String {
    format!("{}/agents/mid", mid_at())
}

/// A real exec bridge record: loads with no model and no key; `extra` merged over.
#[must_use]
pub fn exec(agent_id: &str, extra: &Value) -> Value {
    let mut r = json!({
        "id": agent_id, "handler_module": "exec_bridge.tools", "cwd": ".", "inherit_env": ["*"], "shell": "login", "allowed": ["^echo e2e$"],
        "api_key": SECRET, "guid": format!("guid-{agent_id}"), "started_at": "2026-01-01T00:00:00Z",
        "history": [ROW], "rows": [{"text": ROW}],
    });
    merge(&mut r, extra);
    r
}

fn merge(into: &mut Value, extra: &Value) {
    if let (Some(m), Some(e)) = (into.as_object_mut(), extra.as_object()) {
        for (k, v) in e {
            m.insert(k.clone(), v.clone());
        }
    }
}

/// The three records. `abs_path`: an absolute path put on `lead` (it must become a port);
/// `extra`: per-id fields merged over.
#[must_use]
pub fn team_records(abs_path: Option<&str>, extra: &Value) -> [(String, Value); 3] {
    let ex = |id: &str| extra.get(id).cloned().unwrap_or_else(|| json!({}));
    let mut lead = exec("lead", &json!({"display_name": "lead", "can": {OUTSIDE: {"call": ["list"]}}}));
    if let Some(p) = abs_path {
        lead["workdir"] = json!(p);
    }
    merge(&mut lead, &ex("lead"));
    let mut mid = exec("mid", &json!({"display_name": "mid"}));
    merge(&mut mid, &ex("mid"));
    let mut leaf = exec("leaf", &json!({"display_name": "leaf", "can": {"lead": {"call": ["run"]}}, "description": "the bottom of the team"}));
    merge(&mut leaf, &ex("leaf"));
    [("lead".into(), lead), ("mid".into(), mid), ("leaf".into(), leaf)]
}

/// The team (and an empty `newparent` an import goes under) as `Rig::init(host_agents=…)`
/// takes them: `(parent folder, record)`, seeded while the host is stopped.
#[must_use]
pub fn team_agents(abs_path: Option<&str>, extra: &Value, parent_name: Option<&str>) -> Vec<(String, Value)> {
    let [(_, lead), (_, mid), (_, leaf)] = team_records(abs_path, extra);
    let mut out = vec![(lead_at(), lead), (mid_at(), mid), (leaf_at(), leaf)];
    if let Some(p) = parent_name {
        out.push((FOLDER.to_string(), exec(p, &json!({"display_name": p}))));
    }
    out
}

/// A record without what a blueprint never carries (runtime state, keys, rows).
#[must_use]
pub fn strip(rec: &Value) -> Value {
    const DROP: [&str; 18] = [
        "parent_id", "guid", "pid", "version", "rows", "history", "cache", "usage", "created_at", "updated_at", "ts", "last_error", "error", "agents", "api_key", "token", "secret", "password",
    ];
    let tail = Regex::new(r"(_error|_at|_ts)$").expect("a valid pattern");
    let m: Map<String, Value> = rec
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(k, _)| !DROP.contains(&k.as_str()) && !k.starts_with("last_") && !tail.is_match(k))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    Value::Object(m)
}

/// Every `(entry, depth)` of the blueprint's nested `agents:` lists.
#[must_use]
pub fn walk(agents: &Value, depth: usize) -> Vec<(Value, usize)> {
    let mut out = Vec::new();
    for a in agents.as_array().into_iter().flatten() {
        out.push((a.clone(), depth));
        out.extend(walk(&a["agents"], depth + 1));
    }
    out
}

/// A folder's `blueprint.yaml` (`{}` when empty).
///
/// # Errors
/// Unreadable or not YAML.
pub fn load_blueprint(folder: &Path) -> crate::Result<Value> {
    let v: Value = serde_yaml::from_str(&std::fs::read_to_string(folder.join("blueprint.yaml"))?)?;
    Ok(if v.is_null() { json!({}) } else { v })
}

/// Every file under a folder, sorted.
#[must_use]
pub fn every_file(folder: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = crate::oslayer::walk(folder).into_iter().filter(|p| p.is_file()).collect();
    v.sort();
    v
}

/// The checks an export folder must pass; each name -> held, in order.
#[must_use]
pub fn check_folder(folder: &Path, proj: &Path, ids: &[&str; 3], outside: &str, abs_path: Option<&str>) -> Vec<(String, bool)> {
    let mut r: Vec<(String, bool)> = Vec::new();
    let mut put = |k: &str, v: bool| r.push((k.to_string(), v));
    put("blueprint.yaml exists", folder.join("blueprint.yaml").is_file());
    // a parse error is a failed check
    let doc = load_blueprint(folder).unwrap_or_else(|_| json!({}));
    put("blueprint parses to a map with agents", doc.is_object() && crate::value::truthy(&doc["agents"]));
    let entries = walk(&doc["agents"], 0);
    let by_id: std::collections::HashMap<&str, (&Value, usize)> = entries.iter().filter_map(|(e, d)| e["id"].as_str().map(|i| (i, (e, *d)))).collect();
    put("the three agents are all there", ids.iter().all(|i| by_id.contains_key(i)));
    put("nested three levels deep, in order", ids.iter().enumerate().all(|(n, i)| by_id.get(i).is_some_and(|(_, d)| *d == n)));
    put("no parent_id anywhere", entries.iter().all(|(e, _)| e.get("parent_id").is_none()));
    let ports = doc["ports"].as_object().cloned().unwrap_or_default();
    let null = json!({});
    let lead = by_id.get(ids[0]).map_or(&null, |(e, _)| *e);
    let leaf = by_id.get(ids[2]).map_or(&null, |(e, _)| *e);
    put("the inside line is by id (leaf's line on lead)", leaf["can"].get(ids[0]).is_some());
    // no boot code writes lines: lead's one line is exactly the outside port
    let at = format!("@{outside}");
    let lead_can: Vec<&String> = lead["can"].as_object().into_iter().flat_map(|m| m.keys()).collect();
    put("the outside line is a declared port @<id>, the only key of lead's can", lead_can.len() == 1 && *lead_can[0] == at && ports.contains_key(&at));
    let runtime = Regex::new(r"^(guid|history|rows)$|_at$").expect("a valid pattern");
    put("no runtime field in a record", entries.iter().all(|(e, _)| e.as_object().into_iter().flat_map(|m| m.keys()).all(|k| !runtime.is_match(k))));
    let blob: String = every_file(folder).iter().map(|p| String::from_utf8_lossy(&std::fs::read(p).unwrap_or_default()).into_owned()).collect::<Vec<_>>().join("\n");
    put("no key value in any file", !blob.contains(SECRET) && !blob.contains("api_key"));
    put("no row text in any file", !blob.contains(ROW));
    put(
        "no absolute project path in any file",
        !blob.contains(&proj.to_string_lossy().to_string()) && abs_path.is_none_or(|a| !blob.contains(a)),
    );
    r
}

/// The names of the checks that did not hold.
#[must_use]
pub fn failed(checks: &[(String, bool)]) -> Vec<String> {
    checks.iter().filter(|(_, v)| !v).map(|(k, _)| k.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_team_nests_three_levels_and_each_record_carries_what_must_not_leak() {
        let t = team_agents(Some("/abs/path"), &json!({"mid": {"description": "m"}}), Some("newparent"));
        assert_eq!(t.len(), 4);
        assert_eq!(t[0].0, FOLDER);
        assert_eq!(t[2].0, format!("{FOLDER}/agents/lead/agents/mid"));
        assert_eq!(t[0].1["workdir"], "/abs/path");
        assert_eq!(t[1].1["description"], "m");
        assert!(t.iter().all(|(_, r)| r["api_key"] == SECRET && r["history"][0] == ROW));
        assert_eq!(t[3].1["id"], "newparent");
    }

    #[test]
    fn strip_drops_runtime_state_keys_and_rows() {
        let s = strip(&exec("x", &json!({"description": "d", "last_pass": 1, "made_at": 2})));
        assert_eq!(s, json!({"id": "x", "handler_module": "exec_bridge.tools", "cwd": ".", "inherit_env": ["*"], "shell": "login", "allowed": ["^echo e2e$"], "description": "d"}));
    }

    #[test]
    fn a_good_export_folder_passes_every_check_and_a_leaky_one_names_them() {
        let d = crate::oslayer::mkdtemp("e2e-unit-export-").unwrap();
        let proj = d.join("proj");
        let good = "agents:\n  - id: lead\n    handler_module: exec_bridge.tools\n    can: {'@files': {call: [list]}}\n    agents:\n      - id: mid\n        handler_module: exec_bridge.tools\n        agents:\n          - id: leaf\n            handler_module: exec_bridge.tools\n            can: {lead: {call: [run]}}\nports:\n  '@files': {kind: file_bridge}\n";
        let f = d.join("out");
        std::fs::create_dir_all(&f).unwrap();
        std::fs::write(f.join("blueprint.yaml"), good).unwrap();
        let c = check_folder(&f, &proj, &TEAM, OUTSIDE, None);
        assert_eq!(failed(&c), Vec::<String>::new(), "{c:?}");
        std::fs::write(f.join("blueprint.yaml"), format!("{good}# {SECRET}\n")).unwrap();
        assert_eq!(failed(&check_folder(&f, &proj, &TEAM, OUTSIDE, None)), vec!["no key value in any file".to_string()]);
        let _ = std::fs::remove_dir_all(d);
    }
}
