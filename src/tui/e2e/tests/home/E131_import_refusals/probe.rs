//! E131 import_refusals — what `import_subtree` will not take (#269).
//!
//! Hand-written blueprint folders under the project, imported under `team_home`:
//!
//! a) `api_key: sk-planted…` on an agent, `approve: true`: refused `secret_found`; the
//!    message names `agent a: a api_key key` and `export again` and does NOT hold the key;
//!    nothing is created;
//! b) handler `py_ab12.tools` with files `s/bundle.yaml` and `s/tools.py`: refused
//!    `code_not_allowed`, the message naming the handler, `s/tools.py` and `allow_code: true`;
//!    nothing is created;
//! c) a built-in handler with a code file `x/tools.py`: refused the same way; with
//!    `allow_code: true, approve: true` it imports 1 (the refusal is the gate, not the folder);
//! d) `approve: "true"` (a string) only previews; `allow_code: "true"` is still refused;
//! e) a folder with no `blueprint.yaml`: `not_found`, naming the file;
//! f) a lead holding a line on `credentials` (bound through a port), a line the `mcp`
//!    leg does not hold: the create is refused naming the line `mcp` lacks
//!    (`credentials` is under `user`, which the leg's `import_subtree` line shows it;
//!    a writer hands out only what it holds), nothing is kept;
//! g) an import aimed outside `canvas_root` (under `files`, beside it under `user`): the
//!    leg's create line is on `canvas_root` only, and the import is checked as the leg
//!    (Q39), so the create is refused by the grant check (#792: the leg sees `files`, so
//!    the refusal names the create it lacks there) and nothing is kept.
//!
//! The Rust twin of `probe.py` (#779 wave 5b). `test.yaml` still runs the Python probe
//! until the canvas phase validates this one; run it by hand with
//! `fantastic-e2e probe src/tui/e2e/tests/home/E131_import_refusals`.

use fantastic_e2e::browser::blueprint::{agent_ids, importing, record_ids, world, write_blueprint, PARENT};
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{cut, truthy};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "import_refusals", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const KEY: &str = "sk-planted0123456789";
const CODE: &str = "agents:\n  - id: s\n    handler_module: py_ab12.tools\n";
const ONE: &str = "agents:\n  - id: x\n    handler_module: ram_store.tools\n";
const HELLO: &str = "def hello():\n    return 1\n";
/// a line outside what the importing leg holds: the leg's one line is `create` on `canvas_root`
const OUTSIDE_LINE: &str = "\
agents:
  - id: lead
    handler_module: ram_store.tools
    can: {'@credentials': {call: [get]}}
ports:
  '@credentials': {kind: credentials, why: the key it reads, used_by: [lead]}
";

fn secret() -> String {
    format!("agents:\n  - id: a\n    handler_module: ram_store.tools\n    api_key: {KEY}\n")
}

fn put(r: &mut Map<String, Value>, k: &str, v: bool) {
    r.insert(k.into(), json!(v));
}

/// `str(v.get("error", ""))`: a missing key is empty, a null is Python's `None`.
fn msg_of(v: &Value) -> String {
    match v.get("error") {
        None => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) => "None".to_string(),
        Some(other) => other.to_string(),
    }
}

async fn drive(rig: &mut Rig, r: &mut Map<String, Value>, info: &mut Map<String, Value>) -> Result<()> {
    rig.start().await?;
    world(rig).await?;
    let before = agent_ids(rig).await;
    let approve = json!({"approve": true});

    // a) a key in the blueprint
    write_blueprint(rig, "secret", &secret(), &[])?;
    let a = importing(rig, "secret", PARENT, &Value::Null, &approve).await;
    info.insert("secret".into(), a.clone());
    let msg = msg_of(&a);
    put(r, "a1 a key is refused secret_found", a["reason"] == "secret_found");
    put(r, "a2 it names the agent and the key", msg.contains("agent a: a api_key key") && msg.contains("export again"));
    put(r, "a3 the key value is never echoed", !a.to_string().contains(KEY));
    put(r, "a4 nothing was created", agent_ids(rig).await == before);

    // b) code that is not a built-in
    write_blueprint(rig, "code", CODE, &[("s/bundle.yaml", "name: s\n"), ("s/tools.py", HELLO)])?;
    let b = importing(rig, "code", PARENT, &Value::Null, &approve).await;
    info.insert("code".into(), b.clone());
    let msg = msg_of(&b);
    put(r, "b1 code is refused code_not_allowed", b["reason"] == "code_not_allowed");
    put(r, "b2 it names the handler, the file and the flag", ["py_ab12.tools", "s/tools.py", "allow_code: true"].iter().all(|w| msg.contains(w)));
    put(r, "b3 the preview is refused too (no approve)", importing(rig, "code", PARENT, &Value::Null, &json!({})).await["reason"] == "code_not_allowed");
    put(r, "b4 nothing was created", agent_ids(rig).await == before);

    // c) the gate, not the folder: a code file beside a built-in handler
    write_blueprint(rig, "withfile", ONE, &[("x/tools.py", HELLO)])?;
    let c0 = importing(rig, "withfile", PARENT, &Value::Null, &approve).await;
    put(r, "c1 a code file is refused without allow_code", c0["reason"] == "code_not_allowed" && c0["error"].to_string().contains("x/tools.py"));
    put(r, "c2 still nothing created", agent_ids(rig).await == before);
    let c1 = importing(rig, "withfile", PARENT, &Value::Null, &json!({"approve": true, "allow_code": true})).await;
    info.insert("allowed".into(), c1.clone());
    put(r, "c3 allow_code lets the same folder in", c1["imported"] == 1 && agent_ids(rig).await.iter().any(|i| i == "x_1"));

    // d) only the literal true counts
    let n = agent_ids(rig).await;
    let d1 = importing(rig, "withfile", PARENT, &Value::Null, &json!({"approve": "true", "allow_code": true})).await;
    info.insert("approve_string".into(), d1.clone());
    put(
        r,
        "d1 approve as a string is refused as bad_arg naming approve, nothing created",
        d1["reason"] == "bad_arg" && d1["arg"] == "approve" && d1.get("imported").is_none() && agent_ids(rig).await == n,
    );
    let d2 = importing(rig, "withfile", PARENT, &Value::Null, &json!({"approve": true, "allow_code": "true"})).await;
    info.insert("allow_code_string".into(), d2.clone());
    put(
        r,
        "d2 allow_code as a string is refused as bad_arg naming allow_code, nothing created",
        d2["reason"] == "bad_arg" && d2["arg"] == "allow_code" && d2.get("imported").is_none() && agent_ids(rig).await == n,
    );

    // e) no blueprint
    std::fs::create_dir(rig.proj.join("empty"))?;
    let e = importing(rig, "empty", PARENT, &Value::Null, &approve).await;
    info.insert("empty".into(), e.clone());
    put(r, "e1 a folder without blueprint.yaml is not_found", e["reason"] == "not_found" && e["error"].to_string().contains("blueprint.yaml"));
    let e2 = importing(rig, "nowhere", PARENT, &Value::Null, &approve).await;
    put(r, "e2 a missing folder is not_found", e2["reason"] == "not_found" && e2["error"].to_string().contains("blueprint.yaml"));
    put(r, "e3 nothing was created", agent_ids(rig).await == n);

    // f) a line the asker does not hold
    write_blueprint(rig, "outside", OUTSIDE_LINE, &[])?;
    let f = importing(rig, "outside", PARENT, &json!({"@credentials": "credentials"}), &approve).await;
    info.insert("outside_line".into(), f.clone());
    let msg = msg_of(&f);
    put(
        r,
        "f1 a line the leg does not hold is refused as the writer's, nothing kept",
        f["reason"] == "failed"
            && msg.contains("was not created")
            && msg.contains("'mcp' holds no call 'get' on 'credentials'")
            && msg.contains("a writer hands out only what its own can holds")
            && msg.contains("nothing was kept")
            && f.get("imported").is_none(),
    );
    put(r, "f2 nothing was created", agent_ids(rig).await == n);

    // g) an import aimed outside the user space
    // c's import (`x_1`) is saved to disk a moment after its reply: take the listing once it is there
    for _ in 0..100 {
        if record_ids(rig).iter().any(|i| i == "x_1") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let saved = record_ids(rig);
    let g = importing(rig, "withfile", "files", &Value::Null, &json!({"approve": true, "allow_code": true})).await;
    info.insert("outside_canvas_root".into(), g.clone());
    let msg = msg_of(&g);
    put(
        r,
        "g1 an import outside canvas_root is refused by the grant check, nothing kept",
        g["reason"] == "failed" && msg.contains("was not created") && msg.contains("'mcp' holds no create of 'ram_store.tools' under 'files'") && msg.contains("nothing was kept") && g.get("imported").is_none(),
    );
    // the leg cannot see `files`: the saved records on disk are the whole tree
    // (`x_1`, the import of c, shows the disk listing sees an import)
    put(r, "g2 nothing was created, under team_home or anywhere in the saved tree", agent_ids(rig).await == n && saved.iter().any(|i| i == "x_1") && record_ids(rig) == saved);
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
    fn the_planted_blueprints_parse_and_the_key_is_in_the_secret_one() {
        let s: Value = serde_yaml::from_str(&secret()).unwrap();
        assert_eq!(s["agents"][0]["api_key"], KEY);
        for t in [CODE, ONE, OUTSIDE_LINE] {
            let v: Value = serde_yaml::from_str(t).unwrap();
            assert!(v["agents"].is_array());
        }
        assert_eq!(serde_yaml::from_str::<Value>(OUTSIDE_LINE).unwrap()["ports"]["@credentials"]["used_by"], json!(["lead"]));
    }

    #[test]
    fn a_message_is_the_error_text_or_empty() {
        assert_eq!(msg_of(&json!({"error": "no"})), "no");
        assert_eq!(msg_of(&json!({})), "");
    }
}
