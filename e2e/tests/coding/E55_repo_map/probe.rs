//! coding/repo_map — the model MAPS a real codebase it cannot read whole (C14).
//!
//! Why whole product: a real model maps a real copied codebase with glob, grep and reads into a file, scored on the file.
//!
//! The emergent-coder bet, measured: no repo-map ORGAN exists — the map is an
//! ARTIFACT the model builds from the organs it has (glob/grep through the
//! searcher, paged reads, the file agent's text verbs) and keeps as a FILE, because
//! memory is files. The subject is a REAL repo (aider's `coders` package, copied
//! from the local research clone into the run's workdir, removed after). Weights
//! are locked out two ways: the map must be COMPLETE for a directory whose truth
//! the probe computes live, and one module is SYNTHETIC, minted this run — a map
//! missing it was recited, not built.

use fantastic_e2e::ai::backends::{backend, Backend};
use fantastic_e2e::ai::proxy::quote_str;
use fantastic_e2e::agentic::common::{map, Rig, Solo};
use fantastic_e2e::coding::{check, verdict_of};
use fantastic_e2e::fixtures::token_hex;
use fantastic_e2e::lines;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use regex::Regex;
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub const PROBE: Probe = Probe { id: "repo_map", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const XID: &str = "searcher";
const FB: &str = "rm_fb";

const TASK: &str = "An unfamiliar repository sits at `repo/` — far too big to read whole. \
Map ONE package of it: for EVERY `.py` file directly inside \
`repo/aider/coders/` that defines a class, write one line \
`<filename>: <first class name defined in it>` (the class that appears \
first in the file; skip files defining no class). Build the map with the \
searcher `searcher` (`grep`/`find` — reflect it: its description names what it may run; start a job with \
{type:'start', command, args}, poll {type:'status', job_id}) and write \
the finished map as `map.md` through the editor `notes`, one line per \
file, nothing else. Then end your run by calling done — emit {\"name\":\"done\",\"arguments\":{}}.";

/// Copy the REAL package into `repo/` + mint one synthetic module, then compute the ground
/// truth the probe scores against (first class per file).
fn plant(ctx: &Ctx, rig: &Rig) -> Result<(BTreeMap<String, String>, String)> {
    // the research clone the subject is copied from — a REAL codebase; `main` has the runner
    // fetch it (pinned, `fetch.rs`) when absent.
    let pkg = ctx.repo.join("tmp/repos/coding/aider/aider");
    if !pkg.is_dir() {
        return Err(format!("research clone missing: {}", pkg.display()).into());
    }
    fantastic_e2e::oslayer::copy_tree_skipping(&pkg, &rig.path("repo/aider"), &[])?; // a verbatim copy
    let token = token_hex(3);
    let synth = format!("zz_{token}_coder.py");
    let cap: String = token.chars().take(1).flat_map(char::to_uppercase).chain(token.chars().skip(1).flat_map(char::to_lowercase)).collect();
    rig.write(&format!("repo/aider/coders/{synth}"), &format!("class Zz{cap}Coder:\n    edit_format = \"zz-{token}\"\n"))?;
    let class = Regex::new(r"(?m)^class\s+([A-Za-z_][A-Za-z0-9_]*)")?;
    let mut truth = BTreeMap::new();
    let mut files: Vec<_> = std::fs::read_dir(rig.path("repo/aider/coders"))?.filter_map(std::result::Result::ok).map(|e| e.path()).filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "py")).collect();
    files.sort();
    for f in files {
        let text = String::from_utf8_lossy(&std::fs::read(&f)?).to_string();
        if let Some(m) = class.captures(&text) {
            truth.insert(f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(), m[1].to_string());
        }
    }
    Ok((truth, synth))
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    if let Err(why) = fantastic_e2e::fetch::ensure(&ctx.repo, &fantastic_e2e::fetch::AIDER) {
        return Ok(Outcome::Skip(why));
    }
    let rig = Rig::open(&ctx, "coding_rm_", &[XID, FB, "notes", "ai", "user"]).await?;
    // CLEANUP STAGE — the copied repo is a run artifact, never left behind: `finish` drops
    // the whole run dir.
    let out = steps(&ctx, &rig, &bk).await;
    rig.finish(out).await
}

async fn steps(ctx: &Ctx, rig: &Rig, bk: &Backend) -> Result<Outcome> {
    let (truth, synth_name) = plant(ctx, rig)?;
    rig.file_agent(FB, ".", None).await?;
    rig.file_agent("notes", ".", None).await?;
    rig.exec_agent(XID, &rig.cwd(), &["grep .*".into(), "find .*".into()], &lines::runs(&["grep .*", "find .*"], ""), None).await?;
    // THE HUMAN who wants the work done — the task comes FROM here.
    let can = map(&[(XID, lines::all()), ("notes", lines::all()), ("user", lines::all())]);
    let (_, transcript) = rig.solo(bk, Solo { can, record: map(&[("file_bridge_id", json!(FB))]), task: TASK, client: "rm" }).await?;

    let mut got: BTreeMap<String, String> = BTreeMap::new();
    if let Some(text) = rig.read("map.md") {
        for line in text.lines() {
            if let Some((k, v)) = line.split_once(':') {
                got.insert(k.trim().trim_matches('`').to_string(), v.trim().trim_matches('`').to_string());
            }
        }
    }
    let missing: BTreeMap<&String, &String> = truth.iter().filter(|(k, v)| got.get(*k) != Some(*v)).collect();
    let extras: Vec<&String> = got.keys().filter(|k| !truth.contains_key(*k)).collect();
    let checks = vec![
        check(format!("the map is COMPLETE and RIGHT ({} class-bearing files)", truth.len()), missing.is_empty()),
        check("no invented entries", extras.is_empty()),
        check("the minted module is mapped — built live, not recited", truth.get(&synth_name).is_some_and(|t| got.get(&synth_name) == Some(t))),
        check("the searcher organ ran", transcript.contains(XID) && transcript.contains("grep")),
    ];
    let out = verdict_of(&checks, "a real package mapped by organs alone — the map is a file it made", "a repo_map check failed");
    if !missing.is_empty() {
        let shown: Vec<String> = missing.iter().take(6).map(|(k, v)| format!("{}: {}", quote_str(&json!(k)), quote_str(&json!(v)))).collect();
        println!("  missing/wrong: {{{}}}", shown.join(", "));
    }
    if !extras.is_empty() {
        let shown: Vec<Value> = extras.iter().take(6).map(|e| json!(e)).collect();
        println!("  extras: {}", quote_str(&Value::Array(shown)));
    }
    Ok(out)
}
