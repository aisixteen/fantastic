//! E142 bounded_stop — #562: a signal stop is bounded.
//!
//! Why whole product: real SIGTERM signals are sent to the kernel process with a call in flight, and exit codes, the lock and the run file are read.
//!
//! A stub model never answers, so a call is in flight at the stop (a `complete` sent to the
//! provider, `ai_provider`: a chat completes through its provider).
//! a) SIGTERM: the kernel's clean stop runs (waits the quiet period), exits 0 inside
//!    the 15 s grace, the lock and the run file gone.
//! b) SIGTERM, then, once a call is refused (the stop has begun), SIGTERM again: the second
//!    exits 1 at once, lock and run file gone.

use fantastic_e2e::browser::canvas::tail_of;
use fantastic_e2e::browser::host_proc::Proc;
use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::mocks::{Mock, Plan, DONE};
use fantastic_e2e::oslayer::read_lossy;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::process::Stdio;
use tokio::process::Command;
use std::time::{Duration, Instant};

pub const PROBE: Probe = Probe { id: "bounded_stop", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// The `complete` the sender puts in flight at the provider.
fn complete() -> Value {
    json!({"target": "ai_provider", "payload": {"type": "complete", "rid": "r562", "model": "stub", "knobs": {"max_tokens": 4096},
                                                 "messages": [{"role": "user", "content": "hello"}]}})
}

/// `fantastic send` of a call to the provider, then wait (60 s) until the stub has seen a POST past `n`.
async fn in_flight(rig: &Rig, stub: &Mock, n: usize) -> Result<Proc> {
    let out = std::fs::OpenOptions::new().create(true).append(true).open(rig.art.join("send.log"))?;
    let err = out.try_clone()?;
    let mut cmd = Command::new(&rig.binary);
    cmd.arg("send").arg(complete().to_string()).current_dir(&rig.proj).envs(rig.env()).stdin(Stdio::null()).stdout(out).stderr(err);
    let p = Proc::spawn(&mut cmd)?;
    // the stub's own arrivals wake the read; 60 s is the guard
    stub.until(|m| m.posts() > n, Duration::from_secs(60)).await;
    Ok(p)
}

/// The `mcp` leg's lines `held`, plus a line to call `complete` on the provider.
fn with_complete(held: &Value) -> Value {
    let mut can = if held.is_object() { held.clone() } else { json!({}) };
    can["ai_provider"] = json!({"call": ["complete"]});
    can
}

/// A cheap call (the leg reflects itself).
fn ping() -> Value {
    json!({"target": "mcp", "payload": {"type": "reflect"}})
}

/// `fantastic send` of [`ping`] again and again, each a round trip, until one is not
/// accepted or `guard` passes: whether it was refused as draining (the stop has begun), and
/// what it said.
async fn until_refused(rig: &Rig, guard: Duration) -> Result<(bool, String)> {
    let t0 = Instant::now();
    let mut said = String::new();
    while t0.elapsed() < guard {
        let out = Command::new(&rig.binary).arg("send").arg(ping().to_string()).current_dir(&rig.proj).envs(rig.env()).stdin(Stdio::null()).output().await?;
        said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        if !out.status.success() {
            return Ok((said.contains("draining"), said));
        }
    }
    Ok((false, said))
}

async fn reap(mut p: Proc) {
    if p.wait(10.0).await.is_none() {
        p.stop().await;
    }
}

async fn run(rig: &mut Rig, stub: &Mock, senders: &mut Vec<Proc>, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let lock = rig.proj.join(".fantastic").join("lock.yaml");
    let runf = rig.proj.join(".fantastic").join("cli").join("canvas.yaml");
    // first boot creates the root AI: a chat `ai` and its provider `ai_provider` (the model's endpoint, #615)
    let args: Vec<String> = ["canvas", "--port", &rig.port.to_string(), "ai", "vllm", "-p", &stub.port().to_string()].iter().map(|s| (*s).to_string()).collect();
    let mut first = rig.launch(&args).await?;
    first.stop().await;
    rig.patch_host_agent("ai_provider", &json!({"model": "stub", "context_window": 32768, "kv_slots": 4, "kv_overflow": "evict"}))?;
    // `send` speaks as the `mcp` leg, which holds no line on the provider (#752): the
    // operator writes it one, beside the lines it holds, and its parent `web` the same
    // (a line is capped by the parent's, #842)
    for leg in ["web", "mcp"] {
        let held = rig.host_record(leg).map(|r| r["can"].clone()).ok_or("no web or mcp record")?;
        rig.patch_host_agent(leg, &json!({"can": with_complete(&held)}))?;
    }

    // a) a clean stop with a call in flight
    let mut host = rig.launch(&["canvas".to_string()]).await?;
    r.set("a0 the lock and the run file exist while it runs", lock.exists() && runf.exists());
    let n = stub.posts();
    senders.push(in_flight(rig, stub, n).await?);
    r.set("a1 the model call is in flight (a POST arrived)", stub.posts() > n);
    let t0 = Instant::now();
    host.term();
    let rc = host.wait(30.0).await.ok_or("the host did not exit in 30 s")?;
    let dt = t0.elapsed().as_secs_f64();
    info.insert("a".into(), json!({"rc": rc, "dt": (dt * 100.0).round() / 100.0}));
    r.set("a2 a clean stop exits 0", rc == 0);
    r.set("a3 it waited the quiet period", dt >= 9.0);
    r.set("a4 under the grace", dt < 15.0);
    r.set("a5 the lock is released", !lock.exists());
    r.set("a6 the run file is removed", !runf.exists());
    if let Some(s) = senders.pop() {
        reap(s).await;
    }

    // b) a second signal
    let mut host = rig.launch(&["canvas".to_string()]).await?;
    let n = stub.posts();
    senders.push(in_flight(rig, stub, n).await?);
    r.set("b0 the model call is in flight (a POST arrived)", stub.posts() > n);
    host.term();
    // the second must land after the first was taken: the kernel's own answer is the mark
    // (once its clean stop runs it drains, and a call is no longer accepted, #842)
    let taken = until_refused(rig, Duration::from_secs(10)).await?;
    info.insert("b taken".into(), json!(tail_of(&taken.1, 300)));
    r.set("b0b the first signal is taken (a call is refused)", taken.0);
    let t1 = Instant::now();
    host.term();
    let rc2 = host.wait(30.0).await.ok_or("the host did not exit in 30 s")?;
    let dt2 = t1.elapsed().as_secs_f64();
    info.insert("b".into(), json!({"rc": rc2, "dt2": (dt2 * 100.0).round() / 100.0}));
    r.set("b1 a second signal exits 1", rc2 == 1);
    r.set("b2 at once", dt2 < 3.0);
    r.set("b3 the lock is released", !lock.exists());
    r.set("b4 the run file is removed", !runf.exists());
    if let Some(s) = senders.pop() {
        reap(s).await;
    }
    Ok(())
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&["vllm"], None).await?;
    rig.make_home(None, "plug")?;
    // the stub never answers: a call is in flight at the stop
    let stub = Mock::vllm("stub").await?;
    stub.set_script(|_| (DONE.to_string(), Plan::stalled(120.0)));
    let (mut r, mut info) = (Checks::default(), Map::new());
    let mut senders: Vec<Proc> = Vec::new();
    let res = run(&mut rig, &stub, &mut senders, &mut r, &mut info).await;
    rig.stop().await;
    if !r.all() || res.is_err() {
        // the evidence of a call that never reached the model: what `send` said, what the host said last
        let sl = rig.art.join("send.log");
        println!("send.log:\n{}", if sl.exists() { tail_of(&read_lossy(&sl), 1500) } else { "(none)".to_string() });
        println!("host log (tail):\n{}", tail_of(&read_lossy(&rig.log), 1500));
    }
    drop(senders);
    stub.stop();
    res?;
    rig.summary.insert("checks".into(), r.to_value());
    rig.summary.insert("info".into(), Value::Object(info));
    Ok(rig.finish(r.all(), &r.note_all()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_leg_keeps_its_lines_and_gains_complete_on_the_provider() {
        let held = json!({"cli_credentials": {"call": ["set"]}});
        let can = with_complete(&held);
        assert_eq!(can["cli_credentials"], held["cli_credentials"]);
        assert_eq!(can["ai_provider"], json!({"call": ["complete"]}));
        assert_eq!(with_complete(&Value::Null), json!({"ai_provider": {"call": ["complete"]}}));
    }

    #[test]
    fn the_ping_is_a_reflect_of_the_leg_itself() {
        assert_eq!(ping(), json!({"target": "mcp", "payload": {"type": "reflect"}}));
    }

    #[test]
    fn the_call_in_flight_is_a_complete_to_the_provider() {
        let c = complete();
        assert_eq!(c["target"], "ai_provider");
        assert_eq!(c["payload"]["type"], "complete");
        assert_eq!(c["payload"]["knobs"]["max_tokens"], 4096);
    }
}
