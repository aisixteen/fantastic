//! kernel/drain_lock — one kernel per directory, and the operator's graceful stop.
//! NO MODEL.
//!
//! Why whole product: a second kernel process in the same directory exits non-zero naming the first's pid, and the stop verbs are the operator's; locks and processes are OS facts.
//!
//! The PACKAGED rust host, every call over `web_rest`:
//!
//!   1. THE LOCK: `.fantastic/lock.yaml` names the serving kernel's pid; a second
//!      kernel started in the same directory exits non-zero naming that pid, and the
//!      first keeps serving;
//!   2. THE PROCESS VERBS ARE THE OPERATOR'S: `shutdown_agents` and `kernel_stop`
//!      over REST (the `rest` leg is an agent) are each answered
//!      `{reason: not_allowed, error: "<verb>: operator only"}`, and the kernel
//!      keeps serving;
//!   3. THE OPERATOR'S STOP (SIGTERM: drain, then a graceful shutdown) with a call
//!      in flight: new work is refused `{reason:"draining"}` while the process
//!      drains, the control surface (`ps`, `reflect`) still answers and `ps` lists
//!      the call, the call is cancelled at the quiesce limit and its REST caller
//!      gets the settlement, the process exits 0, the port closes, the lock
//!      releases (the next boot of the directory serves);
//!   4. A STALE LOCK — a `lock.yaml` naming a DEAD pid — does not block a boot, nor
//!      does one naming a LIVE pid that holds no lock (this probe's own);
//!   5. A call cancelled in flight is an unacked dead letter in its originator's
//!      `ledger`, and `ack_deadletter` retires it; then the SIGTERM stop with a call
//!      in flight again settles its caller and exits 0.

use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel, KernelSpec};
use fantastic_e2e::kernel_fx::poll;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{short, truthy};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use serde_json::{json, Value};
use std::path::Path;
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "drain_lock", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// Every wait below that does not span a stop.
const BOUND: Duration = Duration::from_secs(60);

/// A SIGTERM stop lets the call in flight run up to the kernel's quiesce limit (15 s, #1153)
/// before it cancels it, and the whole stop fits the kernel's 120 s budget: the waits that span
/// a stop are bounded past that.
const STOP_BOUND: Duration = Duration::from_secs(130);

async fn port_open(port: u16) -> bool {
    tokio::time::timeout(Duration::from_secs(2), tokio::net::TcpStream::connect(("127.0.0.1", port)))
        .await
        .is_ok_and(|r| r.is_ok())
}

fn lock_pid(work: &Path) -> Option<i64> {
    let t = std::fs::read_to_string(work.join(".fantastic/lock.yaml")).ok()?;
    let v: Value = serde_yaml::from_str(&t).ok()?;
    v["pid"].as_i64()
}

fn write_lock(work: &Path, pid: i64) -> Result<()> {
    std::fs::write(work.join(".fantastic/lock.yaml"), serde_yaml::to_string(&json!({"pid": pid}))?)?;
    Ok(())
}

/// A pid that WAS a process and is not one now.
fn dead_pid() -> Result<i64> {
    let mut p = std::process::Command::new(std::env::current_exe()?)
        .arg("probe")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    let pid = i64::from(p.id());
    p.wait()?;
    Ok(pid)
}

async fn boot(spec: &KernelSpec, work: &Path, c: &mut Checks, tag: &str) -> Result<HostKernel> {
    let hk = HostKernel::boot(spec, work).await?;
    let r = hk.send("rest", json!({"type": "reflect"})).await?;
    c.need(r["id"] == "rest", format!("{tag}: the kernel boots and answers"));
    Ok(hk)
}

async fn started(hk: &HostKernel) -> Result<i64> {
    Ok(hk.send("slow", json!({"type": "started"})).await?["started"].as_i64().unwrap_or(0))
}

/// Wait until the `slow` call is running, and return its task id.
async fn running_task(hk: &HostKernel, before: i64) -> Result<Option<i64>> {
    poll(Duration::from_secs(10), Duration::from_millis(50), || async { Ok((started(hk).await? > before).then_some(())) }).await?;
    let ps = hk.send("kernel", json!({"type": "ps"})).await?;
    Ok(ps["tasks"].as_array().into_iter().flatten()
        .find(|t| t["agent"] == "slow" && t["verb"] == "slow")
        .and_then(|t| t["id"].as_i64()))
}

/// The operator's stop with a call in flight: SIGTERM, watched through the drain
/// until the process exits.
async fn sigterm_with_call(hk: &mut HostKernel, c: &mut Checks, tag: &str) -> Result<()> {
    let before = started(hk).await?;
    let pid = hk.pid().ok_or("no kernel pid")?;
    let (out, ()) = {
        let h: &HostKernel = hk;
        let bg = h.send_timeout("slow", json!({"type": "slow"}), STOP_BOUND);
        let watch = async {
            let tid = running_task(h, before).await.unwrap_or(None);
            c.need(tid.is_some(), format!("{tag}: a slow call is in flight (task {})", tid.map_or("None".into(), |t| t.to_string())));
            oslayer::stop_group(pid);
            let refused = poll(BOUND, Duration::from_millis(50), || async {
                let r = h.send_timeout("w", json!({"type": "work"}), Duration::from_secs(5)).await;
                Ok(r.is_ok_and(|r| r["reason"] == "draining").then_some(()))
            })
            .await
            .unwrap_or(None)
            .is_some();
            c.need(refused, format!("{tag}: while draining, new work is refused {{reason: draining}}"));
            if refused {
                if let Ok(ps) = h.send_timeout("kernel", json!({"type": "ps"}), Duration::from_secs(5)).await {
                    let tasks = ps["tasks"].as_array().cloned().unwrap_or_default();
                    c.need(
                        tasks.iter().any(|t| t["id"].as_i64() == tid && tid.is_some()),
                        format!("{tag}: while draining, `ps` answers and lists the call in flight ({} tasks)", tasks.len()),
                    );
                } else {
                    c.need(false, format!("{tag}: while draining, `ps` answers and lists the call in flight (0 tasks)"));
                }
                // the guid is the operator's, so the answer is checked by its id
                let rf = h.send_timeout("kernel", json!({"type": "reflect", "tree": "none"}), Duration::from_secs(5)).await;
                let rf = rf.map_or(Value::Null, |r| r.data);
                c.need(rf["id"] == h.root_id.as_str(), format!("{tag}: while draining, the root's reflect answers: {}", short(&rf, 120)));
            }
        };
        let (out, ()) = tokio::join!(bg, watch);
        (out, ())
    };
    let out = out.map_or_else(|e| json!({"transport_error": e.to_string()}), |r| r.data);
    c.need(out == json!({"cancelled": true}), format!("{tag}: the in-flight call's REST caller gets the settlement: {out}"));
    stopped(hk, c, tag).await
}

async fn stopped(hk: &mut HostKernel, c: &mut Checks, tag: &str) -> Result<()> {
    let rc = hk.wait_exit(STOP_BOUND).await?;
    c.need(rc == Some(0), format!("{tag}: the process exits 0 (got {})", rc.map_or("None".into(), |r| r.to_string())));
    c.need(!port_open(hk.port).await, format!("{tag}: the port is closed"));
    Ok(())
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &name)?;
    let work = oslayer::mkdtemp("e2e-drain-")?;
    let mut c = Checks::new();
    let mut stray: Vec<std::process::Child> = Vec::new();
    let out = steps(&spec, &work, &mut c, &mut stray).await;
    for p in &mut stray {
        if matches!(p.try_wait(), Ok(None)) {
            oslayer::kill_group(p.id());
            let _ = p.wait();
        }
    }
    let _ = std::fs::remove_dir_all(&work);
    out?;
    Ok(c.outcome(&ctx.runtime))
}

async fn steps(spec: &KernelSpec, work: &Path, c: &mut Checks, stray: &mut Vec<std::process::Child>) -> Result<()> {
    // 1 · the lock
    let mut hk = boot(spec, work, c, "first boot").await?;
    for aid in ["slow", "w"] {
        hk.create(json!({"parent_id": "rest", "handler_module": "slow_probe.tools", "id": aid})).await?;
    }
    let pid = i64::from(hk.pid().ok_or("no kernel pid")?);
    c.need(lock_pid(work) == Some(pid), format!("lock.yaml names the serving pid ({:?} vs {pid})", lock_pid(work)));
    let log = work.with_file_name(format!("{}-second.out", work.file_name().and_then(|n| n.to_str()).unwrap_or("e2e")));
    let f = std::fs::File::create(&log)?;
    let mut cmd = std::process::Command::new(&hk.cmd[0]);
    cmd.args(&hk.cmd[1..]).current_dir(work).envs(spec.env.iter().map(|(a, b)| (a, b))).stdout(f.try_clone()?).stderr(f);
    stray.push(oslayer::group_std(&mut cmd).spawn()?);
    let second = stray.last_mut().expect("just pushed");
    let end = tokio::time::Instant::now() + Duration::from_secs(30);
    // the exit is a SIGCHLD: the wait moves on it; 30 s is the guard
    let mut exits = oslayer::ChildExits::arm();
    let rc = loop {
        if let Some(st) = second.try_wait()? {
            break Some(st.code().unwrap_or(-1));
        }
        let now = tokio::time::Instant::now();
        if now >= end {
            break None;
        }
        exits.next(end - now).await;
    };
    let said = String::from_utf8_lossy(&std::fs::read(&log).unwrap_or_default()).to_string();
    let _ = std::fs::remove_file(&log);
    c.need(rc.is_some_and(|r| r != 0), format!("a second kernel in the same dir exits non-zero (got {})", rc.map_or("None".into(), |r| r.to_string())));
    c.need(said.contains(&pid.to_string()), format!("it names the owner's pid: {:?}", said.trim().chars().take(200).collect::<String>()));
    let w = hk.send("w", json!({"type": "work"})).await?;
    c.need(w["runs"] == 1, "the first kernel still serves");
    c.need(lock_pid(work) == Some(pid), "lock.yaml still names the first kernel");

    // 2 · the process verbs are the operator's: refused over REST
    for verb in ["shutdown_agents", "kernel_stop"] {
        let r = hk.send("kernel", json!({"type": verb})).await?;
        c.need(
            r.data == json!({"reason": "not_allowed", "error": format!("{verb}: operator only")}),
            format!("{verb} over REST is refused, operator only: {}", r.data),
        );
    }
    let r = hk.send("rest", json!({"type": "reflect"})).await?;
    c.need(r["id"] == "rest", "after both refusals the kernel still answers reflect");
    let w = hk.send("w", json!({"type": "work"})).await?;
    c.need(w["runs"].is_i64(), format!("after both refusals new work still runs (not draining): {}", w.data));

    // 3 · the operator's stop (SIGTERM), with a call in flight
    sigterm_with_call(&mut hk, c, "SIGTERM with a call in flight").await?;
    c.need(lock_pid(work) != Some(pid), format!("the lock no longer names the stopped pid ({:?})", lock_pid(work)));
    hk.close().await;

    // 4 · stale locks
    let gone = dead_pid()?;
    write_lock(work, gone)?;
    let mut hk = boot(spec, work, c, &format!("a lock naming a dead pid ({gone})")).await?;
    let pid = i64::from(hk.pid().ok_or("no kernel pid")?);
    c.need(lock_pid(work) == Some(pid), format!("the new kernel takes the lock ({:?})", lock_pid(work)));
    let w = hk.send("w", json!({"type": "work"})).await?;
    c.need(w["runs"] == 1, "it serves new work");

    // 5 · a call cancelled in flight is its originator's dead letter
    let before = started(&hk).await?;
    let (out, ()) = {
        let h: &HostKernel = &hk;
        let bg = h.send_timeout("slow", json!({"type": "slow"}), BOUND);
        let watch = async {
            let tid = running_task(h, before).await.unwrap_or(None);
            c.need(tid.is_some(), format!("a slow call is in flight (task {})", tid.map_or("None".into(), |t| t.to_string())));
            let r = h.send("kernel", json!({"type": "cancel", "task_id": tid})).await;
            let r = r.map_or(Value::Null, |r| r.data);
            c.need(r["cancelled"] == true, format!("rest cancels its own call in flight: {r}"));
        };
        tokio::join!(bg, watch)
    };
    let out = out.map_or_else(|e| json!({"transport_error": e.to_string()}), |r| r.data);
    c.need(out == json!({"cancelled": true}), format!("the cancelled call's REST caller gets the settlement: {out}"));
    let led = hk.send("kernel", json!({"type": "ledger"})).await?;
    let dl = led["executions"].as_array().into_iter().flatten().find(|e| e["target"] == "slow" && e["status"] == "cancelled").cloned();
    c.need(
        dl.as_ref().is_some_and(|d| !truthy(&d["acked"])),
        format!("rest's ledger holds it as an unacked dead letter: {}", dl.clone().unwrap_or(Value::Null)),
    );
    if let Some(d) = dl {
        let a = hk.send("kernel", json!({"type": "ack_deadletter", "id": d["id"]})).await?;
        c.need(a["acked"] == true, format!("ack_deadletter retires it: {}", a.data));
    }
    sigterm_with_call(&mut hk, c, "SIGTERM with a call in flight, again").await?;
    hk.close().await;

    write_lock(work, i64::from(std::process::id()))?;
    let hk = boot(spec, work, c, &format!("a lock naming a live pid that holds no lock ({})", std::process::id())).await?;
    let pid = i64::from(hk.pid().ok_or("no kernel pid")?);
    c.need(lock_pid(work) == Some(pid), format!("the new kernel takes the lock ({:?})", lock_pid(work)));
    Ok(())
}
