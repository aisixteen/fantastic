//! coding/grep_glob — C3 as COMMANDS: glob + grep-with-matches, composed. LLM-driven.
//!
//! Why whole product: a real model composes `glob` and `grep` through an exec_bridge allowlist; the score is the exact answer from the files on disk.
//!
//! Search is a command, not a verb: the OS already ships
//! glob and grep, so the organ is an `exec_bridge` allowlist, exactly like E41 —
//! this test adds what E41 does not drive: the GLOB is load-bearing. The marker
//! appears in THREE files, but only the `*.cfg` hit counts (the others are named
//! decoys), and the answer must carry the LINE NUMBER — so an unfiltered grep, a
//! guessed path, or a read without line numbers all fail the exact-match score.

use fantastic_e2e::ai::backends::{backend, Backend};
use fantastic_e2e::ai::proxy::quote_str;
use fantastic_e2e::agentic::common::{map, Rig, Solo};
use fantastic_e2e::coding::{check, verdict_of};
use fantastic_e2e::fixtures::token_hex;
use fantastic_e2e::lines;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::json;

pub const PROBE: Probe = Probe { id: "grep_glob", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const XID: &str = "searcher";
const FB: &str = "gg_fb";

const TASK: &str = "Somewhere under this run's working tree, configuration files (`*.cfg`) \
hide a line containing the marker `SECRET_MARKER`. The SAME marker also \
appears in files of OTHER types — those are decoys; only a `*.cfg` hit \
counts. The searcher `searcher` runs commands (reflect it: its description names what is \
allowed — `grep` supports `-rn` and `--include`; `find` exists too; \
start a job with {type:'start', command, args}, poll {type:'status', \
job_id}, read its output with {type:'tail', job_id}). Find the one real \
hit and record it — write a file \
`found.md` through the editor `notes` whose entire content is exactly \
`<relative path>:<line number>` of the marker line (as grep -rn prints \
it, without the line text). Then end your run by calling done — emit {\"name\":\"done\",\"arguments\":{}}\
.";

/// The tree: one REAL hit in a nested .cfg, two decoys in other types. Everything about the
/// location is minted at run time — the answer cannot come from weights or the task text.
fn plant(rig: &Rig) -> Result<(String, usize)> {
    let marker = "SECRET_MARKER";
    let token = token_hex(4);
    let real_dir = format!("services/unit_{}", &token[..4]);
    let n = usize::from(u8::from_str_radix(&token_hex(1), 16)?) % 9 + 3;
    let filler: Vec<String> = (0..n).map(|i| format!("option_{i} = {}", token_hex(2))).collect();
    let line_no = filler.len() + 1;
    let real = format!("{real_dir}/gateway_{}.cfg", &token[4..]);
    rig.write(&real, &format!("{}\n{marker} = enabled_{token}\n", filler.join("\n")))?;
    rig.write("docs/notes.txt", &format!("draft: {marker} mentioned here, ignore\n"))?;
    rig.write("web/index.md", &format!("# {marker}\nnothing real\n"))?;
    Ok((real, line_no))
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let rig = Rig::open(&ctx, "coding_gg_", &[XID, FB, "notes", "ai", "user"]).await?;
    let out = steps(&rig, &bk).await;
    rig.finish(out).await
}

async fn steps(rig: &Rig, bk: &Backend) -> Result<Outcome> {
    let (real_path, line_no) = plant(rig)?;
    rig.file_agent(FB, ".", None).await?;
    rig.file_agent("notes", ".", None).await?;
    rig.exec_agent(XID, &rig.cwd(), &["grep .*".into(), "find .*".into()], &lines::runs(&["grep .*", "find .*"], ""), None).await?;
    // THE HUMAN who wants the work done — the task comes FROM here.
    let can = map(&[(XID, lines::all()), ("notes", lines::all()), ("user", lines::all())]);
    let (_, transcript) = rig.solo(bk, Solo { can, record: map(&[("file_bridge_id", json!(FB))]), task: TASK, client: "gg" }).await?;
    let content = rig.read("found.md").map_or_else(|| "<missing>".to_string(), |t| t.trim().to_string());
    let want = format!("{real_path}:{line_no}");
    let note = format!("  (got {}, want {})", quote_str(&json!(content)), quote_str(&json!(want)));
    let checks = vec![
        check(format!("the exact cfg hit, path AND line{note}"), content == want || content == format!("./{want}")),
        check(format!("the searcher organ ran{note}"), transcript.contains("grep") && transcript.contains(XID)),
        check(format!("the glob was real (the decoys were not the answer){note}"), !content.contains("notes.txt:") && !content.contains("index.md:")),
    ];
    Ok(verdict_of(&checks, "globbed to *.cfg, grepped with line numbers, recorded the one real hit", "a grep_glob check failed"))
}
