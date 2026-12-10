//! coding/file_edit — the model EDITS with the file agent's `edit` verb. LLM-driven.
//!
//! Why whole product: a real model edits a file through the file agent's `edit` verb, scored on every byte of the file.
//!
//! One organ, precisely: the file_bridge's `edit` verb (SEARCH/REPLACE hunks, a
//! transaction over the listed files). The task is a surgical config change; the
//! score is the FILE — the target line changed, every other line byte-identical (a
//! whole-file rewrite that happens to match would pass the diff, so the transcript
//! must also show an `edit` call — the organ, not a bypass).

use fantastic_e2e::ai::backends::{backend, Backend};
use fantastic_e2e::agentic::common::{map, Rig, Solo};
use fantastic_e2e::coding::{check, verdict_of};
use fantastic_e2e::lines;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::json;

pub const PROBE: Probe = Probe { id: "file_edit", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const FB: &str = "edit_fb";

const CONFIG: &str = "# service config\nhost = 127.0.0.1\nport = 8080\nworkers = 4\nlog_level = info\n";

fn task() -> String {
    format!(
        "The file agent `{FB}` holds this run's files. In `config.txt`, change \
`port = 8080` to `port = 9090` — and change NOTHING else. Use its `edit` \
verb (reflect `{FB}` to learn its exact shape); do NOT rewrite the whole \
file. When the edit is applied, end your run by calling done — emit {{\"name\":\"done\",\"arguments\":{{}}}}."
    )
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let rig = Rig::open(&ctx, "coding_edit_", &[FB, "ai", "user"]).await?;
    let out = steps(&rig, &bk).await;
    rig.finish(out).await
}

async fn steps(rig: &Rig, bk: &Backend) -> Result<Outcome> {
    rig.file_agent(FB, ".", None).await?;
    rig.write("config.txt", CONFIG)?;
    // THE HUMAN who wants the work done — the task comes FROM here.
    let (_, transcript) = rig
        .solo(bk, Solo { can: map(&[(FB, lines::all()), ("user", lines::all())]), record: map(&[("file_bridge_id", json!(FB))]), task: &task(), client: "edit" })
        .await?;
    let after = rig.read("config.txt").unwrap_or_default();
    let checks = vec![
        check("port changed", after.contains("port = 9090") && !after.contains("8080")),
        check("everything else byte-identical", after == CONFIG.replace("port = 8080", "port = 9090")),
        check("the EDIT organ was used, not a rewrite", transcript.contains(r#""type":"edit""#)),
    ];
    Ok(verdict_of(&checks, "a surgical edit, by the model, through the organ", "a file_edit check failed"))
}
