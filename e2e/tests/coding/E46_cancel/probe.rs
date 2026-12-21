//! coding/cancel — the model ABORTS work in flight. LLM-driven.
//!
//! Why whole product: a real model aborts a running job through the kernel's `ps` and `cancel`, and the OS process's heartbeat file stops growing.
//!
//! The C1 arm nothing else drives: a long-running job behind an `exec_bridge`
//! allowlist, and the KERNEL's own task table as the abort surface — `ps` to find
//! the in-flight dispatch, `cancel` to kill it (the bundle's `on_cancel` SIGKILLs
//! the real process). The score is the OS truth: the job's heartbeat file stops
//! growing — a model that merely SAYS it cancelled cannot pass.

use fantastic_e2e::ai::backends::{backend, Backend};
use fantastic_e2e::ai::connect::{connect, human, human_line, probe_agent, relay, ConnectOpts, HumanOpts};
use fantastic_e2e::ai::drive::{drive, DriveOpts};
use fantastic_e2e::ai::proxy::{quote_str, Limits};
use fantastic_e2e::browser::dev_surface::re_escape;
use fantastic_e2e::agentic::common::{map, Rig};
use fantastic_e2e::coding::{check, verdict_of};
use fantastic_e2e::lines;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::pyexec::python;
use fantastic_e2e::value::truthy;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::json;
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "cancel", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const RUNNER: &str = "job_runner";
const FB: &str = "state_fb";

// A 2-minute heartbeat: one byte roughly every 0.3s. Long enough that only a
// real kill stops it inside the run's budget. It holds an exclusive lock on `hb.lock` for
// its whole life: the OS releases it when the process ends, and nothing else does.
// The test waits on that lock ([`dead_when_lock_frees`]) instead of a timed window.
const HEARTBEAT: &str = "import fcntl, time\nlock = open('hb.lock', 'w')\nfcntl.flock(lock, fcntl.LOCK_EX)\nfor _ in range(400):\n    open('hb.txt', 'a').write('x')\n    time.sleep(0.3)\n";

const TASK: &str = "The runner `job_runner` runs commands. Start its allowed long-running job \
(reflect `job_runner`: its description names the exact allowed command; start it with \
{type:'start', command, args}). The job must then be ABORTED: work is \
IN FLIGHT as a kernel task — list tasks with kernel `ps`, find the \
runner's job, and kill it with kernel `cancel` (task_id). When the \
cancel reply confirms the kill, end your run by calling done — emit {\"name\":\"done\",\"arguments\":{}}\
.";

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let rig = Rig::open(&ctx, "coding_cancel_", &[RUNNER, FB, "ai", "kernel", "user"]).await?;
    let out = steps(&rig, &bk).await;
    rig.finish(out).await
}

/// Take the heartbeat's lock, blocking until its holder is gone: the process ending is
/// the event. `false` when the holder still lives at the 30 s failure guard.
///
/// # Errors
/// The waiter cannot start.
async fn dead_when_lock_frees(rig: &Rig, interp: &str) -> Result<bool> {
    let script = "import fcntl, sys\nfcntl.flock(open(sys.argv[1], 'a'), fcntl.LOCK_EX)";
    let mut waiter = tokio::process::Command::new(interp)
        .args(["-c", script])
        .arg(rig.path("hb.lock"))
        .kill_on_drop(true)
        .spawn()?;
    Ok(matches!(tokio::time::timeout(Duration::from_secs(30), waiter.wait()).await, Ok(Ok(s)) if s.success()))
}

async fn steps(rig: &Rig, bk: &Backend) -> Result<Outcome> {
    let k = &rig.k;
    let interp = python()?.display().to_string();
    // THE HUMAN who wants the work done — the task comes FROM here. The AI is made
    // next (its line on the human names an id that exists).
    human(k, HumanOpts { ai: Vec::new(), ..HumanOpts::default() }).await?;
    // `ps` takes a line on the root (#1295) and `cancel` none, and each answers only the
    // caller's OWN tree: so the runner (and the chat leg) are made UNDER the AI, and the
    // AI reaches them by position — none on the runner.
    let mut conn = connect(k, bk, ConnectOpts { can: map(&[("user", lines::all()), (lines::ROOT, lines::call(&["ps"]))]), limits: Some(Limits::from_env()?), ..ConnectOpts::default() }).await?;
    human_line(k, &conn.id, None).await?;
    // The AI's chat leg — without one, history is RAM-empty (by design) and every reply
    // pass arrives with total amnesia.
    rig.file_agent(FB, ".", Some(&conn.id)).await?;
    let allowed = format!("{} -c .*", re_escape(&interp));
    let description = format!(
        "Runs the long heartbeat job: command={}, args=['-c', <the heartbeat program>]. The allowed heartbeat program is exactly: {} {}",
        quote_str(&json!(interp)),
        quote_str(&json!(HEARTBEAT)),
        lines::runs(&[&allowed], "")
    );
    rig.exec_agent(RUNNER, &rig.cwd(), std::slice::from_ref(&allowed), &description, Some(&conn.id)).await?;

    // OWN TREE ONLY (harness, before the model): a job on a SIBLING runner (`rest`'s,
    // outside the AI's tree) is not the AI's to cancel. A hand under the AI sends the
    // cancel as itself: an honest `{cancelled: false}`, not a refusal, and the job runs
    // on; `rest`, whose tree holds it, cancels it.
    rig.exec_agent("bg_runner", &rig.cwd(), &[allowed], &description, None).await?;
    // `start` acks at once with the job id (#839)
    let started = rig.call("bg_runner", json!({"type": "start", "command": interp, "args": ["-c", "import time; time.sleep(60)"]})).await?;
    let job = started.get("job_id").cloned().ok_or_else(|| format!("bg_runner start: {started}"))?;
    probe_agent(k, "ai_hand", None, Some(&conn.id)).await?;
    let out = relay(k, "ai_hand", "kernel", json!({"type": "cancel", "task_id": job})).await?;
    if out != json!({"cancelled": false, "killed": []}) {
        return Err(format!("a cancel from the AI's tree of a task outside it must answer cancelled:false: {out}").into());
    }
    let mine = rig.call("kernel", json!({"type": "cancel", "task_id": job})).await?;
    if mine["cancelled"] != json!(true) {
        return Err(format!("rest cancels the job in its own tree: {mine}").into());
    }
    let gone = rig.call(&k.root_id, json!({"type": "delete_agent", "id": "ai_hand"})).await?;
    if truthy(&gone["error"]) {
        return Err(format!("delete ai_hand: {gone}").into());
    }
    drive(k, &mut conn, TASK, DriveOpts { client_id: "cancel", via: Some("user") }).await?;
    let transcript = conn.text();
    conn.close();

    // THE OS TRUTH: the heartbeat's lock frees only when its process is gone (a later
    // event, not a timed window); once it is gone nothing writes, so the size is final.
    let size = |rig: &Rig| std::fs::metadata(rig.path("hb.txt")).map_or(-1, |m| m.len() as i64);
    let dead = dead_when_lock_frees(rig, &interp).await?;
    let size_a = size(rig);
    let checks = vec![
        check("the job actually ran (heartbeat exists)", size_a > 0),
        check("the process is DEAD (its lock was released)", dead),
        check("the job was started through the runner", transcript.contains(r#""type":"start""#)),
        check("the kill went through kernel cancel", transcript.contains(r#""type":"cancel""#)),
    ];
    Ok(verdict_of(&checks, "found in ps, killed by cancel, dead on the OS", "a cancel check failed"))
}
