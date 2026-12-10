//! coding/program_tests — the model runs the tests, FIXES the bug, proves green.
//!
//! Why whole product: a real model runs pytest behind an exec_bridge, fixes a real off-by-one with `edit` and the probe reruns the suite.
//!
//! Two organs COMPOSED, LLM-driven: pytest behind an exec_bridge allowlist (C20)
//! and the file agent's `edit` (C2). The fixture ships a program with a real off-by-one
//! and a suite that catches it; the task is the coder loop itself — run, read the
//! failure, fix the PROGRAM (not the test), rerun to green. Scored by the probe
//! rerunning the suite at the end + reading the program, plus transcript checks
//! that both organs ran.

use fantastic_e2e::ai::backends::{backend, Backend};
use fantastic_e2e::browser::dev_surface::re_escape;
use fantastic_e2e::agentic::common::{map, Rig, Solo};
use fantastic_e2e::coding::{check, verdict_of};
use fantastic_e2e::lines;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::pyexec::python;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::json;

pub const PROBE: Probe = Probe { id: "program_tests", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const RUNNER: &str = "runner";
const FB: &str = "edit_fb";

const PROG_BUGGY: &str = "def inc(x):\n    return x + 2  # BUG: off by one\n";
const TEST: &str = "from prog import inc\n\n\ndef test_inc():\n    assert inc(1) == 2\n";

const TASK: &str = "This run's working dir holds `prog.py` and `test_prog.py`. The command \
runner `runner` runs the test suite (reflect it: its description names the exact \
allowed command; start a job, poll {type:'status', job_id}, read its output with \
{type:'tail', job_id}). The suite \
currently FAILS. Run it, read the failure, then fix the bug IN `prog.py` \
— never touch `test_prog.py` — using the editor agent `editor`'s \
`edit` verb (reflect it for the shape). Rerun the suite until \
it passes. When it is green, end your run by calling done — emit {\"name\":\"done\",\"arguments\":{}}.";

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let rig = Rig::open(&ctx, "coding_pytest_", &[RUNNER, FB, "editor", "ai", "user"]).await?;
    let out = steps(&rig, &bk).await;
    rig.finish(out).await
}

async fn steps(rig: &Rig, bk: &Backend) -> Result<Outcome> {
    let interp = python()?.display().to_string();
    rig.write("prog.py", PROG_BUGGY)?;
    rig.write("test_prog.py", TEST)?;
    rig.file_agent(FB, ".", None).await?;
    rig.file_agent("editor", ".", None).await?;
    let allowed = format!("{} -m pytest .*", re_escape(&interp));
    rig.exec_agent(RUNNER, &rig.cwd(), std::slice::from_ref(&allowed), &lines::runs(&[&allowed], ""), None).await?;
    // THE HUMAN who wants the work done — the task comes FROM here.
    let can = map(&[(RUNNER, lines::all()), (FB, lines::all()), ("editor", lines::all()), ("user", lines::all())]);
    let (_, transcript) = rig.solo(bk, Solo { can, record: map(&[("file_bridge_id", json!(FB))]), task: TASK, client: "fix" }).await?;
    // TRUTH, recomputed by the probe: the suite as it stands NOW.
    let final_run = tokio::process::Command::new(&interp)
        .args(["-m", "pytest", "test_prog.py", "-q"])
        .current_dir(&rig.work)
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .output()
        .await?; // the returncode IS the measurement
    let checks = vec![
        check("the suite is green now", final_run.status.code() == Some(0)),
        check("the fix is in the PROGRAM", rig.read("prog.py").unwrap_or_default().contains("x + 1")),
        check("the test was never touched", rig.read("test_prog.py").as_deref() == Some(TEST)),
        check("the runner organ ran", transcript.contains("pytest") && transcript.contains(RUNNER)),
        check("the edit organ made the fix", transcript.contains(r#""type":"edit""#)),
    ];
    Ok(verdict_of(&checks, "run → read failure → fix → green: the coder loop, model-driven", "a program_tests check failed"))
}
