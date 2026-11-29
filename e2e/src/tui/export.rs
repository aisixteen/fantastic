//! The export tests' team (#268): three real, key-free host agents, and the checks every
//! export folder must pass.
//!
//! The team is `lead` > `mid` > `leaf` (exec bridges: they load without a model):
//! * `lead` holds one line, OUTSIDE the subtree, on `files` (it must become a port);
//! * `mid` holds no line (it reaches `leaf` by position);
//! * `leaf` holds a line on `lead` (outside `leaf`'s own tree, inside the team: it must
//!   stay an id);
//! * every record carries something that must NOT reach the folder: a key value, a
//!   runtime field, row text and (when asked) an absolute path.

use regex::Regex;
use serde_json::{json, Map, Value};
use std::path::Path;

/// A key value no export may carry.
pub const SECRET: &str = "sk-e2e-SECRET";
/// Row text no export may carry.
pub const ROW: &str = "the e2e conversation row";
/// The team, top to bottom.
pub const TEAM: [&str; 3] = ["lead", "mid", "leaf"];
/// The canvas's backend folder on the host (`canvas_root`, under `user`).
pub const FOLDER: &str = "agents/user/agents/canvas_root";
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

/// A real exec bridge record: loads with no model and no key.
fn exec(id: &str, extra: &[(&str, Value)]) -> Value {
    let mut m = Map::new();
    for (k, v) in [
        ("id", json!(id)),
        ("handler_module", json!("exec_bridge.tools")),
        ("cwd", json!(".")),
        ("inherit_env", json!(["*"])),
        ("shell", json!("login")),
        ("allowed", json!(["^echo e2e$"])),
        ("api_key", json!(SECRET)),
        ("guid", json!(format!("guid-{id}"))),
        ("started_at", json!("2026-01-01T00:00:00Z")),
        ("history", json!([ROW])),
        ("rows", json!([{"text": ROW}])),
    ] {
        m.insert(k.into(), v);
    }
    for (k, v) in extra {
        m.insert((*k).into(), v.clone());
    }
    Value::Object(m)
}

/// The three records. `abs_path`: an absolute path put on `lead` (it must become a port).
#[must_use]
pub fn team_records(abs_path: Option<&str>) -> [Value; 3] {
    let mut lead: Vec<(&str, Value)> = vec![("display_name", json!("lead")), ("can", json!({OUTSIDE: {"call": ["list"]}}))];
    if let Some(p) = abs_path {
        lead.push(("workdir", json!(p)));
    }
    [
        exec("lead", &lead),
        exec("mid", &[("display_name", json!("mid"))]),
        exec(
            "leaf",
            &[("display_name", json!("leaf")), ("can", json!({"lead": {"call": ["run"]}})), ("description", json!("the bottom of the team"))],
        ),
    ]
}

/// The team (and an empty `parent_name` an import goes under) as `(parent folder, record)`.
#[must_use]
pub fn team_agents(abs_path: Option<&str>, parent_name: Option<&str>) -> Vec<(String, Value)> {
    let [lead, mid, leaf] = team_records(abs_path);
    let mut out = vec![(lead_at(), lead), (mid_at(), mid), (leaf_at(), leaf)];
    if let Some(n) = parent_name {
        out.push((FOLDER.to_string(), exec(n, &[("display_name", json!(n))])));
    }
    out
}

/// Every `(entry, depth)` of the blueprint's nested `agents:` lists.
#[must_use]
pub fn walk(agents: &Value, depth: i64) -> Vec<(Value, i64)> {
    let mut out = Vec::new();
    for a in agents.as_array().into_iter().flatten() {
        out.push((a.clone(), depth));
        out.extend(walk(&a["agents"], depth + 1));
    }
    out
}

fn has(container: &Value, key: &str) -> bool {
    match container {
        Value::Object(m) => m.contains_key(key),
        Value::Array(a) => a.iter().any(|x| x == key),
        _ => false,
    }
}

/// The checks an export folder must pass; each name and whether it held.
#[must_use]
pub fn check_folder(folder: &Path, proj: &Path, ids: [&str; 3], outside: &str, abs_path: Option<&str>) -> Vec<(String, bool)> {
    let mut r: Vec<(String, bool)> = Vec::new();
    let mut put = |k: &str, v: bool| r.push((k.to_string(), v));
    let bp = folder.join("blueprint.yaml");
    put("blueprint.yaml exists", bp.is_file());
    // a parse error is a failed check
    let doc = crate::mcp::disk::read_yaml(&bp).unwrap_or_else(|_| json!({}));
    put("blueprint parses to a map with agents", doc.is_object() && crate::value::truthy(&doc["agents"]));
    let entries = walk(&doc["agents"], 0);
    let by_id: Vec<(&str, &Value, i64)> = entries.iter().filter_map(|(e, d)| e["id"].as_str().map(|i| (i, e, *d))).collect();
    let find = |i: &str| by_id.iter().rev().find(|(x, _, _)| *x == i);
    put("the three agents are all there", ids.iter().all(|i| find(i).is_some()));
    put(
        "nested three levels deep, in order",
        ids.iter().enumerate().all(|(n, i)| find(i).map_or(-1, |(_, _, d)| *d) == n as i64),
    );
    put("no parent_id anywhere", entries.iter().all(|(e, _)| e.get("parent_id").is_none()));
    let ports = crate::value::or_empty(&doc["ports"]);
    let empty = json!({});
    let lead = find(ids[0]).map_or(&empty, |(_, e, _)| *e);
    let leaf = find(ids[2]).map_or(&empty, |(_, e, _)| *e);
    put("the inside line is by id (leaf's line on lead)", has(&crate::value::or_empty(&leaf["can"]), ids[0]));
    // no boot code writes lines: lead's one line is exactly the outside port
    let at = format!("@{outside}");
    let lead_can: Vec<String> = lead["can"].as_object().map(|m| m.keys().cloned().collect()).unwrap_or_default();
    put("the outside line is a declared port @<id>, the only key of lead's can", lead_can == [at.clone()] && has(&ports, &at));
    let runtime = Regex::new(r"^(guid|history|rows)$|_at$").expect("a fixed pattern");
    put(
        "no runtime field in a record",
        entries.iter().all(|(e, _)| e.as_object().is_none_or(|m| m.keys().all(|k| !runtime.is_match(k)))),
    );
    let blob: String = crate::mcp::disk::files_under(folder)
        .iter()
        .map(|p| String::from_utf8_lossy(&std::fs::read(p).unwrap_or_default()).to_string())
        .collect::<Vec<_>>()
        .join("\n");
    put("no key value in any file", !blob.contains(SECRET) && !blob.contains("api_key"));
    put("no row text in any file", !blob.contains(ROW));
    put(
        "no absolute project path in any file",
        !blob.contains(&proj.display().to_string()) && abs_path.is_none_or(|a| !blob.contains(a)),
    );
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_team_sits_three_deep_and_carries_what_must_not_leave() {
        let t = team_agents(Some("/abs/path"), Some("newparent"));
        assert_eq!(t.len(), 4);
        assert_eq!(t[1].0, "agents/user/agents/canvas_root/agents/lead");
        assert_eq!(t[2].0, "agents/user/agents/canvas_root/agents/lead/agents/mid");
        assert_eq!(t[0].1["workdir"], "/abs/path");
        assert_eq!(t[0].1["api_key"], SECRET);
        assert_eq!(t[2].1["can"]["lead"]["call"][0], "run");
    }

    #[test]
    fn a_good_export_folder_passes_and_a_leaky_one_fails() {
        let d = crate::oslayer::mkdtemp("e2e-unit-export-").unwrap();
        let proj = d.join("proj");
        let out = d.join("out");
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(
            out.join("blueprint.yaml"),
            "ports: {'@files': {}}\nagents:\n- id: lead\n  can: {'@files': {call: [list]}}\n  agents:\n  - id: mid\n    agents:\n    - id: leaf\n      can: {lead: {call: [run]}}\n",
        )
        .unwrap();
        let got = check_folder(&out, &proj, TEAM, OUTSIDE, None);
        let failed: Vec<&str> = got.iter().filter(|(_, v)| !*v).map(|(k, _)| k.as_str()).collect();
        assert!(failed.is_empty(), "{failed:?}");
        assert_eq!(got.len(), 11);
        std::fs::write(out.join("extra.txt"), format!("x {SECRET}")).unwrap();
        let got = check_folder(&out, &proj, TEAM, OUTSIDE, None);
        assert!(!got.iter().find(|(k, _)| k == "no key value in any file").unwrap().1);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
