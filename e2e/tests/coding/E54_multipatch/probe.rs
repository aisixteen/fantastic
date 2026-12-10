//! coding/multipatch — the edit TRANSACTION across files. LLM-driven (C2).
//!
//! Why whole product: a real model must make a two-file edit in one transactional `edit` call, scored on both files on disk and on the transcript.
//!
//! A coordinated rename spanning two files — the kind of edit where a half-applied
//! state is a broken program. The model must make BOTH changes with ONE `edit`
//! call (`edits` array over one hunk blob); the score is both files exact plus the
//! transcript showing a single transactional call, not two independent edits.

use fantastic_e2e::ai::backends::{backend, Backend};
use fantastic_e2e::agentic::common::{map, Rig, Solo};
use fantastic_e2e::coding::{check, verdict_of};
use fantastic_e2e::ai::toolparse::extract_tool_calls;
use fantastic_e2e::lines;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::json;

pub const PROBE: Probe = Probe { id: "multipatch", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const FB: &str = "mp_fb";

const LIB: &str = "def make_widget(size):\n    return {'size': size}\n";
const APP: &str = "from lib import make_widget\n\nw = make_widget(3)\n";

const LIB_AFTER: &str = "def build_widget(size):\n    return {'size': size}\n";
const APP_AFTER: &str = "from lib import build_widget\n\nw = build_widget(3)\n";

const TASK: &str = "The editor agent `editor` edits this run's files. Rename the function \
`make_widget` to `build_widget` EVERYWHERE it appears: its definition in \
`lib.py` and both uses in `app.py`. A half-renamed state is a broken \
program, so make ALL the changes with ONE `edit` call — the edit verb \
is a TRANSACTION over an `edits` array (reflect `editor` for the exact \
shape). Change nothing else. When the edit is applied, end your run by calling done — emit {\"name\":\"done\",\"arguments\":{}}.";

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let rig = Rig::open(&ctx, "coding_mp_", &[FB, "editor", "ai", "user"]).await?;
    let out = steps(&rig, &bk).await;
    rig.finish(out).await
}

async fn steps(rig: &Rig, bk: &Backend) -> Result<Outcome> {
    rig.file_agent(FB, ".", None).await?;
    rig.file_agent("editor", ".", None).await?;
    rig.write("lib.py", LIB)?;
    rig.write("app.py", APP)?;
    // THE HUMAN who wants the work done — the task comes FROM here.
    let can = map(&[(FB, lines::all()), ("editor", lines::all()), ("user", lines::all())]);
    let (_, transcript) = rig.solo(bk, Solo { can, record: map(&[("file_bridge_id", json!(FB))]), task: TASK, client: "mp" }).await?;
    let calls = extract_tool_calls(&transcript);
    let verb = |v: &str| calls.iter().any(|c| c.arguments["payload"]["type"] == v);
    let checks = vec![
        check("lib.py is exactly the expected result", rig.read("lib.py").as_deref() == Some(LIB_AFTER)),
        check("app.py is exactly the expected result", rig.read("app.py").as_deref() == Some(APP_AFTER)),
        check("ONE transactional call (an `edits` array crossed the wire)", calls.iter().any(|c| c.arguments["payload"]["edits"].is_array())),
        check("no whole-file rewrite", !verb("write")),
    ];
    Ok(verdict_of(&checks, "one transaction, two files, coordinated and atomic", "a multipatch check failed"))
}
