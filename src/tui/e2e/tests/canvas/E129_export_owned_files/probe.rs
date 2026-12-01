//! E129 export_owned_files — a subtree with owned files, exported and imported (#268).
//!
//! The E125 team, with files an agent owns: `mid` has a `system_prompt_file`
//! (`prompts/mid.md`) and an html view (`view.bytes`); `leaf` runs on a FOLDER BUNDLE
//! (`.fantastic/bundles/e129_card/` with `bundle.yaml`, `agent.py`, `panel.html`).
//!
//! a) `user export_subtree` writes, beside `blueprint.yaml`, `mid/directive.md`,
//!    `mid/view.html` and `bundles/e129_card/{bundle.yaml,agent.py,panel.html}`, each
//!    byte for byte its source; the blueprint's header lists every code file as
//!    `# code: <path>` (the view and the bundle files, not the directive); the
//!    record holds `view.bytes_file` and no `bytes`, and `system_prompt_file` points
//!    at the copy; the folder still passes the secrets / runtime / row checks;
//! b) the kernel root's export gives the same files and blueprint;
//! c) importing without `allow_code` is refused (`code_not_allowed`, the code named)
//!    and creates nothing; with `allow_code` and `approve` the team is made under
//!    `newparent`, the export folder's files are untouched, and the new records keep
//!    the pointers (`view.bytes_file`, `system_prompt_file`).
//!
//! (The importer does not write the owned files into the new agents' folders: that
//! is documented as "not yet" in docs/subtrees.md, so the files compared are the
//! export folder's.)

use fantastic_e2e::browser::export_live::{check_folder, leaf_at, team_agents, OUTSIDE, ROW, SECRET, TEAM};
use fantastic_e2e::browser::export_probe::nothing_in;
use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::rig::{Rig, FOLDER};
use fantastic_e2e::oslayer::walk;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::path::Path;
use std::time::{Duration, Instant};

pub const PROBE: Probe = Probe { id: "export_owned_files", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const BUNDLE: &str = "e129_card";
const BUNDLE_FILES: [(&str, &str); 3] = [
    ("bundle.yaml", "base: py_agent\nsentence: A card (E129).\ncommand: [python3, agent.py]\nverbs:\n  hello: {doc: Say hello., schema: {type: object}}\nrecord:\n  inherit_env: [PATH]\n"),
    ("agent.py", "import fantastic_agent as fa\n\n\ndef hello(p):\n    return {'greeting': 'E129 hello é'}\n\n\nfa.serve({'hello': hello})\n"),
    ("panel.html", "<h3>E129 panel</h3>\n<button id=h>hello</button>\n"),
];
const DIRECTIVE: &str = "You are the middle of the E129 team.\nAnswer briefly.\n";
const VIEW: &str = "<div style='color:#cde'>E129 view é</div>\n";

/// Every declared port bound to the agent it stood for, read from its `why` ("agent X field F reaches <id>"):
/// `mid` is an AI chat, which holds the reach over every agent, so a kind has several ports (`@memory_2`)
/// that no name alone maps back to an id.
fn bind_of(ports: &Value) -> Result<Value> {
    let mut out = Map::new();
    for (p, d) in ports.as_object().into_iter().flatten() {
        let why = d["why"].as_str().unwrap_or("");
        let id = why.split(" reaches ").nth(1).ok_or_else(|| format!("port {p}: no \"reaches\" in its why: {why}"))?;
        out.insert(p.clone(), json!(id.split(';').next().unwrap_or("").trim()));
    }
    Ok(Value::Object(out))
}

/// Every file under `dir`, relative and `/`-separated, sorted.
fn rel_files(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = walk(dir).into_iter().filter(|p| p.is_file()).filter_map(|p| p.strip_prefix(dir).ok().map(|r| r.to_string_lossy().replace('\\', "/"))).collect();
    v.sort();
    v
}

/// The team as the probe seeds it: `mid` an AI chat that owns a directive and a view, `leaf` on the bundle.
fn agents() -> Vec<(String, Value)> {
    let base = team_agents(None, &json!({"mid": {"system_prompt_file": "prompts/mid.md", "view": {"kind": "html", "bytes": VIEW, "calls": ["lead"]}}}), Some("newparent"));
    // `mid` is an AI chat record: `system_prompt_file` is a field of the AI record only (#651)
    let mut out: Vec<(String, Value)> = base
        .into_iter()
        .filter(|(_, rec)| rec["id"] != "leaf")
        .map(|(p, rec)| {
            // no grant fields: `mid` reaches its child `leaf`, and `lead` its subtree, by position
            if rec["id"] == "mid" {
                let mid = json!({"id": "mid", "handler_module": "ai_chat.tools", "display_name": "mid",
                    "system_prompt_file": rec["system_prompt_file"], "view": rec["view"],
                    "api_key": SECRET, "guid": "guid-mid", "history": [ROW], "rows": [{"text": ROW}]});
                (p, mid)
            } else {
                (p, rec)
            }
        })
        .collect();
    // `leaf` runs on the folder bundle
    out.push((
        leaf_at(),
        json!({"id": "leaf", "handler_module": BUNDLE, "display_name": "leaf",
               "api_key": SECRET, "guid": "guid-leaf", "history": [ROW], "rows": [{"text": ROW}]}),
    ));
    out
}

/// An operator call: the ack, then the result from the session's settle notification (#795).
async fn op(rig: &Rig, target: &str, payload: Value) -> Result<Value> {
    Ok(rig.op(target, payload).await)
}

async fn run(rig: &Rig, bdir: &Path, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let user = |payload: Value| op(rig, "user", payload);
    let root = |payload: Value| op(rig, "kernel", payload);
    let out = rig.proj.join("out").join("owned");
    let a = user(json!({"type": "export_subtree", "agent_id": "lead", "path": "out/owned"})).await?;
    info.insert("export_reply".into(), a.clone());
    r.set("a1 the export reports three agents", a["exported"] == 3 && a.get("error").is_none());
    let mut want: Vec<(String, &str)> = vec![("mid/directive.md".into(), DIRECTIVE), ("mid/view.html".into(), VIEW)];
    want.extend(BUNDLE_FILES.iter().map(|(n, t)| (format!("bundles/{BUNDLE}/{n}"), *t)));
    for (rel, text) in &want {
        let f = out.join(rel);
        r.set(&format!("a2 {rel} is there, byte for byte its source"), f.is_file() && std::fs::read(&f)? == text.as_bytes());
    }
    let listed: BTreeSet<&str> = a["files"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    r.set("a3 the reply lists the files", listed.contains("blueprint.yaml") && want.iter().all(|(rel, _)| listed.contains(rel.as_str())));
    let text = std::fs::read_to_string(out.join("blueprint.yaml")).unwrap_or_default();
    let header: Vec<&str> = text.lines().filter(|l| l.starts_with('#')).collect();
    info.insert("header".into(), json!(header));
    let code: BTreeSet<&str> = header.iter().filter_map(|l| l.strip_prefix("# code: ")).collect();
    let want_code: BTreeSet<String> = std::iter::once("mid/view.html".to_string()).chain(BUNDLE_FILES.iter().map(|(n, _)| format!("bundles/{BUNDLE}/{n}"))).collect();
    r.set("a4 the header marks every code file", code.iter().map(|s| (*s).to_string()).collect::<BTreeSet<_>>() == want_code);
    r.set("a5 and not the directive", !code.contains("mid/directive.md"));
    let doc: Value = serde_yaml::from_str(&text)?;
    let doc = if doc.is_null() { json!({}) } else { doc };
    let mid = if fantastic_e2e::value::truthy(&doc["agents"]) { doc["agents"][0]["agents"][0].clone() } else { json!({}) };
    let view = &mid["view"];
    r.set("a6 the view record holds bytes_file, no bytes", view["bytes_file"] == "mid/view.html" && view.get("bytes").is_none());
    r.set("a7 the view keeps its kind and calls", view["kind"] == "html" && view["calls"] == json!(["lead"]));
    r.set("a8 system_prompt_file points at the copy", mid["system_prompt_file"] == "mid/directive.md");
    r.set("a9 the leaf's handler is the bundle", mid["agents"][0]["handler_module"] == BUNDLE);
    for (k, v) in check_folder(&out, &rig.proj, &TEAM, OUTSIDE, None) {
        r.set(&format!("a10 folder: {k}"), v);
    }
    // b) through the root: the same files
    let b = root(json!({"type": "export_subtree", "agent_id": "lead", "path": "out/owned_root"})).await?;
    info.insert("root_reply".into(), b.clone());
    let o2 = rig.proj.join("out").join("owned_root");
    let files = rel_files(&out);
    let same = b.get("error").is_none() && rel_files(&o2) == files && files.iter().all(|f| matches!((std::fs::read(o2.join(f)), std::fs::read(out.join(f))), (Ok(x), Ok(y)) if x == y));
    r.set("b1 the root's folder holds the same files, byte for byte", same);
    // c) import
    let bind = bind_of(&doc["ports"])?;
    let refused = user(json!({"type": "import_subtree", "path": "out/owned", "parent_id": "newparent", "bind": bind, "approve": true})).await?;
    info.insert("refused".into(), refused.clone());
    r.set("c1 without allow_code the import is refused", refused["reason"] == "code_not_allowed");
    let err = match &refused["error"] {
        Value::String(s) => s.clone(),
        Value::Null => "None".to_string(),
        o => o.to_string(),
    };
    r.set("c2 and the refusal names the code files", err.contains("mid/view.html") && err.contains(&format!("bundles/{BUNDLE}/agent.py")));
    tokio::time::sleep(Duration::from_secs(1)).await;
    let base = rig.proj.join(".fantastic").join(FOLDER).join("agents").join("newparent").join("agents");
    r.set("c3 and nothing is created", nothing_in(&base));
    let done = user(json!({"type": "import_subtree", "path": "out/owned", "parent_id": "newparent", "bind": bind, "allow_code": true, "approve": true})).await?;
    info.insert("import_reply".into(), done.clone());
    let ids = done["ids"].as_object().cloned().unwrap_or_default();
    r.set("c4 with allow_code and approve three agents are made", done["imported"] == 3 && ids.len() == TEAM.len() && TEAM.iter().all(|t| ids.contains_key(*t)));
    let id = |o: &str| ids.get(o).and_then(Value::as_str).unwrap_or("?").to_string();
    let mut rec = json!({});
    let end = Instant::now() + Duration::from_secs(20);
    while Instant::now() < end && !fantastic_e2e::value::truthy(&rec) {
        rec = rig.host_record(&id("mid")).unwrap_or_else(|| json!({}));
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    info.insert("new_mid".into(), rec.clone());
    r.set("c5 the new mid keeps the pointers", rec["view"]["bytes_file"] == "mid/view.html" && rec["system_prompt_file"] == "mid/directive.md");
    let leaf = rig.host_record(&id("leaf")).unwrap_or_else(|| json!({}));
    r.set("c6 the new leaf runs on the bundle", leaf["handler_module"] == BUNDLE);
    r.set("c7 the export folder's files are untouched", want.iter().all(|(rel, t)| out.join(rel).is_file() && std::fs::read(out.join(rel)).is_ok_and(|b| b == t.as_bytes())));
    let sources = std::fs::read_to_string(rig.proj.join("prompts").join("mid.md")).is_ok_and(|s| s == DIRECTIVE) && BUNDLE_FILES.iter().all(|(n, t)| std::fs::read_to_string(bdir.join(n)).is_ok_and(|s| s == *t));
    r.set("c8 the sources are untouched", sources);
    Ok(())
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    std::fs::create_dir_all(rig.proj.join("out"))?;
    std::fs::create_dir_all(rig.proj.join("prompts"))?;
    std::fs::write(rig.proj.join("prompts").join("mid.md"), DIRECTIVE)?;
    let mut r = Checks::new();
    let mut info = Map::new();
    // the project is made by a first boot; the bundle and the team are written after it, host stopped
    rig.init(&[], &[], false).await?;
    rig.stop().await;
    let bdir = rig.proj.join(".fantastic").join("bundles").join(BUNDLE);
    std::fs::create_dir_all(&bdir)?;
    for (n, t) in BUNDLE_FILES {
        std::fs::write(bdir.join(n), t)?;
    }
    for (parent, rec) in agents() {
        rig.seed_host_agent(&parent, &rec)?;
    }
    rig.start().await?;
    let res = run(&rig, &bdir, &mut r, &mut info).await;
    rig.stop().await;
    res?;
    Ok(r.finish(&mut rig, info, 3000))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_port_binds_to_the_agent_its_why_names() {
        let b = bind_of(&json!({"@memory_2": {"why": "agent mid field memory_store_id reaches memory2; for the notes"}, "@files": {"why": "agent lead reaches files"}})).unwrap();
        assert_eq!(b, json!({"@memory_2": "memory2", "@files": "files"}));
        assert!(bind_of(&json!({"@x": {"why": "no word"}})).is_err());
    }

    #[test]
    fn the_seeded_team_has_an_ai_mid_and_a_bundle_leaf() {
        let a = agents();
        let by = |id: &str| a.iter().find(|(_, r)| r["id"] == id).map(|(_, r)| r.clone()).unwrap();
        assert_eq!(by("mid")["handler_module"], "ai_chat.tools");
        assert_eq!(by("mid")["system_prompt_file"], "prompts/mid.md");
        assert_eq!(by("leaf")["handler_module"], BUNDLE);
        assert_eq!(a.iter().filter(|(_, r)| r["id"] == "leaf").count(), 1);
        assert!(a.iter().all(|(_, r)| r.get("can_call").is_none() && r.get("callable_by").is_none()));
        assert!(a.iter().any(|(_, r)| r["id"] == "newparent"));
    }

    #[test]
    fn files_are_listed_relative_and_sorted() {
        let d = fantastic_e2e::oslayer::mkdtemp("e2e-unit-e129-").unwrap();
        std::fs::create_dir_all(d.join("b")).unwrap();
        std::fs::write(d.join("b").join("z"), "1").unwrap();
        std::fs::write(d.join("a"), "1").unwrap();
        assert_eq!(rel_files(&d), vec!["a".to_string(), "b/z".to_string()]);
        let _ = std::fs::remove_dir_all(d);
    }
}
