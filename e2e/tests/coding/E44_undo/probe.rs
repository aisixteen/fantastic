//! coding/undo — edit, then take it back with `undo`. LLM-driven.
//!
//! Why whole product: a real model edits and then reverts through the file agent's RAM undo slot, scored on the file's bytes.
//!
//! The file agent keeps ONE undo slot per path, in RAM (C2): the model edits, is
//! asked (in the same task) to revert, and must `undo`. The score is the FILE — ending
//! byte-identical to the original — plus the transcript showing BOTH organs
//! (`edit` and `undo`): an original file that was simply never touched would
//! pass the byte check alone.

use fantastic_e2e::ai::backends::{backend, Backend};
use fantastic_e2e::agentic::common::{map, Rig, Solo};
use fantastic_e2e::coding::{check, verdict_of};
use fantastic_e2e::lines;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::json;

pub const PROBE: Probe = Probe { id: "undo", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const FB: &str = "undo_fb";

const CONFIG: &str = "# service config\nhost = 127.0.0.1\nport = 8080\nworkers = 4\nlog_level = info\n";

const TASK: &str = "The editor agent `editor` edits this run's files. Step 1: in `config.txt` \
change `port = 8080` to `port = 9090` using the editor's `edit` verb \
(reflect `editor` for the shape). Step 2: the change is cancelled — put \
`config.txt` back to its pre-edit state with the editor's `undo` verb. \
When the file is restored, stop — a pass with no \
tool call ends your run.";

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let rig = Rig::open(&ctx, "coding_undo_", &[FB, "editor", "ai", "user"]).await?;
    let out = steps(&rig, &bk).await;
    rig.finish(out).await
}

async fn steps(rig: &Rig, bk: &Backend) -> Result<Outcome> {
    rig.file_agent(FB, ".", None).await?;
    rig.file_agent("editor", ".", None).await?;
    rig.write("config.txt", CONFIG)?;
    // THE HUMAN who wants the work done — the task comes FROM here.
    let can = map(&[(FB, lines::all()), ("editor", lines::all()), ("user", lines::all())]);
    let (_, transcript) = rig.solo(bk, Solo { can, record: map(&[("file_bridge_id", json!(FB))]), task: TASK, client: "undo" }).await?;
    let after = rig.read("config.txt").unwrap_or_default();
    let checks = vec![
        check("the file ends byte-identical to the original", after == CONFIG),
        check("the edit actually happened (an edit call)", transcript.contains(r#""type":"edit""#)),
        check("the revert used undo", transcript.contains(r#""type":"undo""#)),
    ];
    Ok(verdict_of(&checks, "edited, then reverted with undo", "an undo check failed"))
}
