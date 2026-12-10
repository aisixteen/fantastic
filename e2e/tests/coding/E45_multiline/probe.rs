//! coding/multiline_edit — a MULTILINE, multi-hunk edit. LLM-driven.
//!
//! Why whole product: a real model applies a multi-hunk `edit` in one all-or-nothing apply, scored on the exact bytes of the file and on the absence of a whole-file `write`.
//!
//! E40 proves a one-line swap; this proves the SEARCH/REPLACE grammar at its real
//! size: one hunk replacing a 3-line block, a second hunk elsewhere in the same
//! edit — both landing in one all-or-nothing apply. The score is the FILE (exact
//! expected bytes) plus the transcript showing `edit` and NOT a whole-file
//! `write` (a rewrite that happens to match would pass the diff alone).

use fantastic_e2e::ai::backends::{backend, Backend};
use fantastic_e2e::agentic::common::{map, Rig, Solo};
use fantastic_e2e::coding::{check, verdict_of};
use fantastic_e2e::lines;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use fantastic_e2e::ai::toolparse::extract_tool_calls;
use serde_json::json;

pub const PROBE: Probe = Probe { id: "multiline_edit", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const FB: &str = "ml_fb";

const ORIGINAL: &str = "\
def greet(name):
    msg = \"Hello, \" + name
    print(msg)
    return msg


def farewell(name):
    msg = \"Bye, \" + name
    print(msg)
    return msg
";

// The exact post-edit truth the probe asserts. The task pins the replacement
// lines verbatim, so the measurement is the ORGAN, not the model's creativity.
const EXPECTED: &str = "\
def greet(name):
    return f\"Hello, {name}!\"


def farewell(name):
    msg = \"Goodbye, \" + name
    print(msg)
    return msg
";

const TASK: &str = concat!(
    "The editor agent `editor` edits this run's files. In `hello.py`, make two ",
    "changes with ONE `edit` call (two SEARCH/REPLACE blocks):\n",
    "1) replace the entire 3-line body of `greet` so the function reads ",
    "exactly:\n",
    "def greet(name):\n",
    "    return f\"Hello, {name}!\"\n",
    "2) in `farewell`, change `\"Bye, \"` to `\"Goodbye, \"`.\n",
    "Change NOTHING else. Use the editor's `edit` verb (reflect `editor` for ",
    "the shape); do NOT rewrite the whole file with `write`. When the edit ",
    "is applied, end your run by calling done — emit {\"name\":\"done\",\"arguments\":{}}.",
);

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let rig = Rig::open(&ctx, "coding_ml_", &[FB, "editor", "ai", "user"]).await?;
    let out = steps(&rig, &bk).await;
    rig.finish(out).await
}

async fn steps(rig: &Rig, bk: &Backend) -> Result<Outcome> {
    rig.file_agent(FB, ".", None).await?;
    rig.file_agent("editor", ".", None).await?;
    rig.write("hello.py", ORIGINAL)?;
    // THE HUMAN who wants the work done — the task comes FROM here.
    let can = map(&[(FB, lines::all()), ("editor", lines::all()), ("user", lines::all())]);
    let (_, transcript) = rig.solo(bk, Solo { can, record: map(&[("file_bridge_id", json!(FB))]), task: TASK, client: "ml" }).await?;
    let after = rig.read("hello.py").unwrap_or_default();
    // dispatched calls only — the model quoting the readme's `write` example in its
    // thinking is not a rewrite
    let calls = extract_tool_calls(&transcript);
    let verb = |v: &str| calls.iter().any(|c| c.arguments["payload"]["type"] == v);
    let rewrote = verb("write");
    let checks = vec![
        check("the file is exactly the expected result", after == EXPECTED),
        check("the EDIT organ was used", verb("edit")),
        check("no whole-file rewrite", !rewrote),
    ];
    Ok(verdict_of(&checks, "two hunks, one multiline block, one atomic apply", "a multiline_edit check failed"))
}
