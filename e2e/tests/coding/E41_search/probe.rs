//! coding/search — the model FINDS a fact with the search organ. LLM-driven.
//!
//! Why whole product: a real model finds a token minted at test time in a tree it is never shown, using grep behind an exec_bridge, and records it in a file.
//!
//! One organ, precisely: `grep` behind an exec_bridge allowlist. The token's value
//! is minted at test time and hidden in a tree the model is never shown, so the
//! answer CANNOT come from weights or from the task text — only by actually
//! searching. Memory is FILES: the found value is recorded in `found.md` through
//! the file agent's `write`. Scored on that file + a transcript check that the
//! searcher leg ran.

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

pub const PROBE: Probe = Probe { id: "search", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const XID: &str = "searcher";
const ED: &str = "notes";

const TASK: &str = "Somewhere under the `src/` directory of this run's working dir, one file \
contains a line `SECRET_TOKEN=<value>`. You cannot read the tree \
directly — the command runner `searcher` is your search organ: reflect it \
(its description names the commands it may run), and use `grep` (start a job, then poll \
{type:'status', job_id} until it ends, read its output with \
{type:'tail', job_id}) to find that line. Then, using \
the file agent `notes`, write a file `found.md` whose content is \
just the VALUE (not the whole line). Then stop — a pass with no tool \
call ends your run.";

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let rig = Rig::open(&ctx, "coding_search_", &[XID, ED, "ai", "user"]).await?;
    let out = steps(&rig, &bk).await;
    rig.finish(out).await
}

async fn steps(rig: &Rig, bk: &Backend) -> Result<Outcome> {
    let token = format!("zx_{}", token_hex(4)); // minted NOW — unguessable
    rig.write("src/a.txt", "nothing here\n")?;
    rig.write("src/sub/c.cfg", &format!("# generated\nSECRET_TOKEN={token}\n"))?;
    rig.create(json!({"parent_id": "rest", "id": ED, "handler_module": "file_bridge.tools", "allow": ["."], "root": ".",
                      "description": "This run's files."}))
        .await?;
    rig.exec_agent(XID, &rig.cwd(), &["grep .*".into(), "find .*".into()], &lines::runs(&["grep .*", "find .*"], ""), None).await?;
    // THE HUMAN who wants the work done — the task comes FROM here.
    let (_, transcript) = rig
        .solo(bk, Solo { can: map(&[(XID, lines::all()), (ED, lines::all()), ("user", lines::all())]), record: map(&[("file_bridge_id", json!(ED))]), task: TASK, client: "search" })
        .await?;
    let content = rig.read("found.md").unwrap_or_default();
    let note = format!("  (want {}, file {})", quote_str(&json!(token)), quote_str(&json!(content)));
    let checks = vec![
        check(format!("the minted value was found and recorded{note}"), content.contains(&token)),
        check(format!("the search organ ran (grep on the leg){note}"), transcript.contains("grep") && transcript.contains(XID)),
    ];
    Ok(verdict_of(&checks, "found by SEARCHING — the value never left the tree", "a search check failed"))
}
