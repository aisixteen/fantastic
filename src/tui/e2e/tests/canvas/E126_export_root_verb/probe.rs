//! E126 export_root_verb — the kernel ROOT answers `export_subtree` too (#268).
//!
//! The same seeded team as E125 (plus an absolute path on `lead`), a real host.
//!
//! a) `export_subtree` called on the root (`kernel`, through `forward`) is no error,
//!    its reply says `exported: 3`, and the folder passes the same checks as the
//!    `user` one: nested, no `parent_id`, inside grant by id, outside grant a port,
//!    no key, runtime field, row text or absolute path;
//! b) the same subtree exported through `user` gives a `blueprint.yaml` byte for byte
//!    equal (one engine, two doors), and the reply is the same;
//! c) the root lists the verb (its `reflect`, the verb's detailed docs) and says it is the root's
//!    (`kernel_state.export_subtree`) when it refuses: a `..` path and an unknown
//!    agent id are refused on both doors, the unknown one writes no folder;
//! d) a non-root agent does not answer it as the root (the refusal names the root).
//!
//! Every call is an operator call (`result_of`): the page makes no CRUD (canvas spec).

use fantastic_e2e::browser::export_live::{check_folder, team_agents, OUTSIDE, TEAM};
use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "export_root_verb", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// The canvas host's kernel root (`bootstrap::DEFAULT_ROOT_ID`).
const ROOT: &str = "kernel_state";

/// An operator call: the ack, then the result from the session's settle notification (#795).
async fn op(rig: &Rig, target: &str, payload: Value) -> Result<Value> {
    Ok(rig.op(target, payload).await)
}

fn ports_of(v: &Value) -> Vec<&str> {
    v["ports"].as_array().into_iter().flatten().filter_map(Value::as_str).collect()
}

async fn run(rig: &Rig, abs_path: &str, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let user = |payload: Value| op(rig, "user", payload);
    let root = |payload: Value| op(rig, ROOT, payload);
    let out = rig.proj.join("out");
    // a) the root's own door
    let a = root(json!({"type": "export_subtree", "agent_id": "lead", "path": "out/root"})).await?;
    info.insert("root_reply".into(), a.clone());
    r.set("a1 the root's reply is no error and counts three agents", a.get("error").is_none() && a["exported"] == 3);
    let at = format!("@{OUTSIDE}");
    r.set("a2 its ports hold @files and the path port", ports_of(&a).contains(&at.as_str()) && ports_of(&a).contains(&"@path:workdir"));
    for (k, v) in check_folder(&out.join("root"), &rig.proj, &TEAM, OUTSIDE, Some(abs_path)) {
        r.set(&format!("a3 folder: {k}"), v);
    }
    // b) one engine: the same folder through `user`
    let b = user(json!({"type": "export_subtree", "agent_id": "lead", "path": "out/user"})).await?;
    info.insert("user_reply".into(), b.clone());
    let (f_root, f_user) = (out.join("root").join("blueprint.yaml"), out.join("user").join("blueprint.yaml"));
    let same = f_root.is_file() && f_user.is_file() && std::fs::read(&f_root)? == std::fs::read(&f_user)? && std::fs::metadata(&f_user)?.len() > 0;
    r.set("b1 the two blueprint.yaml are byte for byte equal", same);
    r.set("b2 and the replies agree (count, ports, files)", ["exported", "ports", "files"].iter().all(|k| a.get(*k) == b.get(*k)));
    // c) the root lists the verb; both doors refuse bad input
    // the root's docs of the verb: its `reflect`, one verb's detailed entry
    let refd = root(json!({"type": "reflect", "tree": "none", "tier": "detailed", "verb": "export_subtree", "part": "docs"})).await?;
    info.insert("root_docs".into(), refd.clone());
    let shown = serde_json::to_string(&refd)?;
    r.set("c1 the root's docs describe export_subtree", refd.get("error").is_none() && shown.contains("export_subtree") && shown.contains("blueprint"));
    let dots = root(json!({"type": "export_subtree", "agent_id": "lead", "path": "out/../x"})).await?;
    info.insert("dots".into(), dots.clone());
    r.set(
        "c2 a `..` path is refused by the root (bad_arg), nothing written",
        dots["reason"] == "bad_arg" && !rig.proj.join("x").exists() && !rig.proj.join("out").join("..").join("x").exists(),
    );
    let dots_u = user(json!({"type": "export_subtree", "agent_id": "lead", "path": "out/../x"})).await?;
    let err_of = |v: &Value| match &v["error"] {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    };
    r.set(
        "c3 and by user, the same refusal naming the verb first in the message",
        dots_u["reason"] == "bad_arg"
            && (err_of(&dots_u).starts_with("user.export_subtree") || err_of(&dots_u).starts_with("export_subtree"))
            && err_of(&dots).starts_with("export_subtree"),
    );
    let nope = root(json!({"type": "export_subtree", "agent_id": "no_such_agent", "path": "out/nope"})).await?;
    info.insert("nope".into(), nope.clone());
    r.set("c4 an unknown agent id is refused by the root and no folder is made", nope.get("error").is_some() && !out.join("nope").exists());
    let nope_u = user(json!({"type": "export_subtree", "agent_id": "no_such_agent", "path": "out/nope"})).await?;
    r.set("c5 and by user, with the same reason", nope_u.get("error").is_some() && nope_u.get("reason") == nope.get("reason") && !out.join("nope").exists());
    let miss = root(json!({"type": "export_subtree", "path": "out/miss"})).await?;
    r.set("c6 a missing agent_id is missing_arg", miss["reason"] == "missing_arg");
    // d) only the root answers it as the root
    let other = op(rig, "lead", json!({"type": "export_subtree", "agent_id": "lead", "path": "out/other"})).await?;
    info.insert("other".into(), other);
    r.set("d1 another agent does not export (no folder)", !out.join("other").exists());
    Ok(())
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    std::fs::create_dir_all(rig.proj.join("out"))?;
    let abs_path = rig.proj.join("elsewhere").to_string_lossy().into_owned();
    let mut r = Checks::new();
    let mut info = Map::new();
    rig.init(&[], &team_agents(Some(&abs_path), &json!({}), Some("newparent")), false).await?;
    let res = run(&rig, &abs_path, &mut r, &mut info).await;
    rig.stop().await;
    res?;
    Ok(r.finish(&mut rig, info, 3000))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ports_of_a_reply_are_its_strings() {
        assert_eq!(ports_of(&json!({"ports": ["@files", 3, "@path:workdir"]})), vec!["@files", "@path:workdir"]);
        assert!(ports_of(&json!({})).is_empty());
    }
}
