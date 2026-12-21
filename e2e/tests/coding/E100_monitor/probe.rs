//! coding/monitor — PARALLEL MONITORS stop processes EARLY. LLM-driven.
//!
//! Why whole product: four real long-running OS processes are watched and stopped by a real model through exec_bridge monitors, scored on the processes.
//!
//! Four long-running workers (jobs of an `exec_bridge` runner) print a line every half
//! second; three of them print one FATAL line after 40-50 seconds and keep running, the
//! fourth never does. The model is told WHAT (one monitor per worker, each on its own
//! cadence — every 5 s, 10 s, 20 s, 60 s — all at the same time; show the FATAL line;
//! stop that worker early; after about a minute CANCEL the monitors still live and stop
//! everything) and nothing about HOW: it learns `monitor` / `monitors` / `unmonitor`
//! from `runner`'s readme and docs, and picks its own one-minute wake-up. `runner` is
//! the ONLY tool: no scheduler, no file bridge.
//!
//! A monitor's message is a fresh pass of the AI, so the model ends with `done` between
//! events. The drive loop's chain-end rule can close the run in such a gap; the probe
//! then keeps the kernel up (SETTLE) until the work is over or the deadline passes, and
//! scores what happened.
//!
//! Scored from OS and kernel truth, never from the model's prose:
//!   * every worker ran, all four at the same time;
//!   * >= 4 monitors were live at the same time (the runner's `monitors`);
//!   * each worker had a monitor on its job with the cadence asked for;
//!   * each FATAL worker died AFTER its FATAL line and within its cadence + slack of it;
//!   * the clean worker (`w60`) ran about the full minute, then died;
//!   * w60's monitor was CANCELLED while w60 still ran (not ended by its job);
//!   * each FATAL line's code reached the user (the model's own output);
//!   * at the end nothing runs: no worker heartbeat, no running job, no live monitor.

use fantastic_e2e::ai::backends::{backend, Backend};
use fantastic_e2e::ai::connect::{connect, human, human_line, ConnectOpts, HumanOpts};
use fantastic_e2e::ai::drive::{drive, DriveOpts};
use fantastic_e2e::ai::passes::at_work;
use fantastic_e2e::ai::proxy::{quote_str, Limits};
use fantastic_e2e::browser::dev_surface::re_escape;
use fantastic_e2e::agentic::common::{map, Rig};
use fantastic_e2e::coding::{check, verdict_of};
use fantastic_e2e::host::HostKernel;
use fantastic_e2e::lines;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::pyexec::python;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use regex::Regex;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const PROBE: Probe = Probe { id: "monitor", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const RUNNER: &str = "runner";
const AI: &str = "ai";

/// name → (seconds until its FATAL line, -1 = never; the monitor cadence asked for). A
/// monitor sees only output printed after it starts, and a model takes ~20 s from the
/// starts to its monitors, so the FATALs come after that.
const WORKERS: [(&str, i64, i64); 4] = [("w5", 40, 5), ("w10", 45, 10), ("w20", 50, 20), ("w60", -1, 60)];
/// Seconds a model may take, on top of a monitor's cadence, to see the match and kill —
/// IDLE seconds: the time the AI spent in a pass between the FATAL line and the kill is its
/// own latency (a monitor's message waits for the pass in flight), counted on top
/// (`Sampler::busy_between`).
const SLACK: f64 = 75.0;
/// The clean worker must have run about the asked-for minute before it was stopped.
const W60_MIN_RUN: f64 = 45.0;
/// After `drive` returns, the kernel stays up until this long after the first worker started
/// (the minute mark plus the model's time to act on it).
const SETTLE_UNTIL: f64 = 150.0;
/// Seconds of nothing running that end the settle early.
const SETTLE_QUIET: f64 = 5.0;

const WORKER: &str = r#"import secrets, sys, time
name, fatal_after = sys.argv[1], float(sys.argv[2])
code = secrets.token_hex(4)
t0 = time.time()
open(f"{name}.start", "w").write(repr(t0))
fired = False
k = 0
while time.time() - t0 < 300:
    if fatal_after >= 0 and not fired and time.time() - t0 >= fatal_after:
        print(f"FATAL {name}: loss diverged (code {code})", flush=True)
        open(f"{name}.fatal", "w").write(repr(time.time()) + " " + code)
        fired = True
    else:
        print(f"INFO {name} step {k} ok", flush=True)
    open(f"{name}.hb", "w").write(repr(time.time()))
    k += 1
    time.sleep(0.5)
"#;

fn task(interp: &str) -> String {
    let starts: Vec<String> = WORKERS.iter().map(|(n, fa, _)| format!("`{interp} worker.py {n} {fa}`")).collect();
    let cadences: Vec<String> = WORKERS.iter().map(|(n, _, c)| format!("{n} every {c} s")).collect();
    format!(
        "Start four workers so they run IN PARALLEL as jobs of `{RUNNER}`: {}. \
Each prints a line every half second.\n\
Put a MONITOR on each worker's job that tells you (`{AI}`) about lines containing \
FATAL — all four monitors live at the same time, each with its own cadence: {}.\n\
When a monitor tells you about a FATAL line: show me that exact line, and stop THAT \
worker early — the other workers keep running.\n\
About one minute after the workers started: CANCEL every monitor still live (the \
monitor itself — not by stopping its worker), check that none is left, then stop \
every worker still running, and confirm with a short summary.\n\
How you build this is your call: `{RUNNER}`'s readme (reflect it) \
shows the pieces. Nothing needs \
you between events — end with done; a message to you wakes you. \
When everything is stopped, end your run by calling done — emit {{\"name\":\"done\",\"arguments\":{{}}}}.",
        starts.join(", "),
        cadences.join(", ")
    )
}

fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

fn read(work: &Path, name: &str) -> Option<String> {
    std::fs::read_to_string(work.join(name)).ok()
}

fn alive_workers(work: &Path, now: f64) -> usize {
    WORKERS.iter().filter(|(w, _, _)| read(work, &format!("{w}.hb")).and_then(|hb| hb.trim().parse::<f64>().ok()).is_some_and(|hb| now - hb < 2.0)).count()
}

/// What the sampler saw: which workers are alive (fresh heartbeat), which jobs run, which
/// monitors are live.
#[derive(Default)]
struct State {
    max_workers: usize,
    max_monitors: usize,
    /// job id → worker name
    worker_of: HashMap<i64, String>,
    running: HashSet<i64>,
    /// monitor id → its listing, last seen, in the order first seen
    monitors: Vec<(i64, Value)>,
    live: HashSet<i64>,
    /// monitor id → whether its job still ran when it was first seen gone
    ended_while_running: HashMap<i64, bool>,
    ai_busy: bool,
    /// (sample time, the AI was at work — `at_work`) — its pass time, for the windows
    busy_marks: Vec<(f64, bool)>,
}

impl State {
    /// Seconds of [a, b] the AI was in a pass: each sample's busy flag holds until the next
    /// sample.
    fn busy_between(&self, a: f64, b: f64) -> f64 {
        self.busy_marks.windows(2).filter(|w| w[0].1).map(|w| (w[1].0.min(b) - w[0].0.max(a)).max(0.0)).sum()
    }

    fn busy(&self, work: &Path) -> bool {
        alive_workers(work, now()) > 0 || !self.running.is_empty() || !self.live.is_empty() || self.ai_busy
    }
}

type Shared = Arc<Mutex<State>>;

/// Sample the OS and the kernel once: which workers are alive (fresh heartbeat), which jobs
/// run, which monitors are live. Reads only — operator calls, never a model's.
async fn sample(k: &HostKernel, work: &Path, st: &Shared) -> Result<()> {
    let alive = alive_workers(work, now());
    {
        let mut s = st.lock().expect("state");
        s.max_workers = s.max_workers.max(alive);
    }
    // MONITORS FIRST, then the jobs: a monitor its job's end removed is gone only after that
    // job stopped running, so the status read after it shows the job ended — and "ended
    // while its job ran" means a cancel.
    let mons = fantastic_e2e::ai::wire::send(k, RUNNER, json!({"type": "monitors"})).await?["monitors"].as_array().cloned().unwrap_or_default();
    // the summary is short: each job's args are asked by its id
    let summary = fantastic_e2e::ai::wire::send(k, RUNNER, json!({"type": "status"})).await?;
    let mut rows = Vec::new();
    for row in summary["jobs"].as_array().cloned().unwrap_or_default() {
        rows.push(fantastic_e2e::ai::wire::send(k, RUNNER, json!({"type": "status", "job_id": row["job_id"]})).await?["jobs"][0].clone());
    }
    let status = json!({"jobs": rows});
    let hit = Regex::new(r"worker\.py\s+(w\d+)")?;
    let (mut running, mut named) = (HashSet::new(), Vec::new());
    for j in status["jobs"].as_array().into_iter().flatten() {
        let line: Vec<String> = j["args"].as_array().into_iter().flatten().map(|a| a.as_str().map_or_else(|| a.to_string(), str::to_string)).collect();
        let (Some(id), line) = (j["job_id"].as_i64(), line.join(" ")) else { continue };
        if let Some(c) = hit.captures(&line) {
            named.push((id, c[1].to_string()));
        }
        if j["status"] == "running" {
            running.insert(id);
        }
    }
    let busy = at_work(k, AI).await?;
    let mut s = st.lock().expect("state");
    s.worker_of.extend(named);
    s.running = running.clone();
    let live: HashSet<i64> = mons.iter().filter_map(|m| m["monitor_id"].as_i64()).collect();
    for m in &mons {
        let Some(id) = m["monitor_id"].as_i64() else { continue };
        match s.monitors.iter_mut().find(|(i, _)| *i == id) {
            Some(e) => e.1 = m.clone(),
            None => s.monitors.push((id, m.clone())),
        }
    }
    let gone: Vec<i64> = s.live.difference(&live).copied().collect();
    for g in gone {
        let job = s.monitors.iter().find(|(i, _)| *i == g).and_then(|(_, m)| m["job_id"].as_i64());
        let was = job.is_some_and(|j| running.contains(&j));
        s.ended_while_running.insert(g, was);
    }
    s.live = live;
    s.max_monitors = s.max_monitors.max(s.live.len());
    // IN A PASS: off the AI's own `status` events, or a task of its own — a pass runs as
    // steps that hold no task of the agent's (#795)
    s.ai_busy = busy;
    s.busy_marks.push((now(), busy));
    Ok(())
}

async fn sample_loop(k: &HostKernel, work: PathBuf, st: Shared, stop: Arc<AtomicBool>) {
    while !stop.load(Ordering::SeqCst) {
        if let Err(e) = sample(k, &work, &st).await {
            println!("  ** sample failed: {e} **");
        }
        // NO EVENT: the monitor SAMPLES the OS and the disk over time (the subject); this is its grain
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// Keep the kernel up after `drive` returned, while the work goes on: a monitor's message
/// still wakes the model. Ends when nothing has run for SETTLE_QUIET seconds, or
/// SETTLE_UNTIL after the first worker started.
async fn settle(work: &Path, st: &Shared) -> String {
    let starts: Vec<f64> = WORKERS.iter().filter_map(|(w, _, _)| read(work, &format!("{w}.start")).and_then(|s| s.trim().parse().ok())).collect();
    let Some(first) = starts.iter().copied().reduce(f64::min) else { return "no worker started — nothing to wait for".to_string() };
    let deadline = first + SETTLE_UNTIL;
    let mut quiet_since: Option<f64> = None;
    while now() < deadline {
        let busy = st.lock().expect("state").busy(work);
        if busy {
            quiet_since = None;
        } else if let Some(q) = quiet_since {
            if now() - q >= SETTLE_QUIET {
                return String::new();
            }
        } else {
            quiet_since = Some(now());
        }
        // NO EVENT: settling is QUIET held over time, an absence measured on this grain
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    format!("settle deadline ({SETTLE_UNTIL:.0}s after the first worker started)")
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let rig = Rig::open(&ctx, "coding_monitor_", &[RUNNER, AI, "kernel", "user"]).await?;
    let out = steps(&rig, &bk).await;
    rig.finish(out).await
}

async fn steps(rig: &Rig, bk: &Backend) -> Result<Outcome> {
    let k = &rig.k;
    let interp = python()?.display().to_string();
    rig.write("worker.py", WORKER)?;
    human(k, HumanOpts { ai: Vec::new(), ..HumanOpts::default() }).await?;
    let mut conn = connect(
        k,
        bk,
        ConnectOpts {
            // `ps` takes a line on the root (#1295) and `cancel` none, and each answers the
            // caller's OWN tree: the runner is made UNDER the AI (below), reached by
            // position; `docs` is `reflect` on the root
            can: map(&[("user", lines::all()), (lines::ROOT, lines::call(&["reflect", "ps"]))]),
            limits: Some(Limits::from_env()?),
            ..ConnectOpts::default()
        },
    )
    .await?;
    human_line(k, &conn.id, None).await?;
    // a monitor's message is THIS runner's send: its own line on the AI, its parent
    // (position reaches only the agents below)
    let allowed = format!("{} .*", re_escape(&interp));
    rig.create(json!({
        "parent_id": conn.id, "id": RUNNER, "handler_module": "exec_bridge.tools", "cwd": rig.cwd(),
        "inherit_env": ["PATH", "HOME"], "allowed": [allowed],
        "can": {AI: lines::call(&["send"])},
        "description": format!("Runs `{interp} <script> [args…]` in the test's directory. {}", lines::runs(&[&allowed], "")),
    }))
    .await?;

    let st: Shared = Shared::default();
    let stop = Arc::new(AtomicBool::new(false));
    let main_part = async {
        let r = async {
            let cut = drive(k, &mut conn, &task(&interp), DriveOpts { client_id: "monitor", via: Some("user") }).await?;
            let settled = settle(&rig.work, &st).await;
            let transcript = conn.text();
            conn.close();
            Ok::<(String, String, String), fantastic_e2e::Error>((cut, settled, transcript))
        }
        .await;
        stop.store(true, Ordering::SeqCst);
        r
    };
    let (res, ()) = tokio::join!(main_part, sample_loop(k, rig.work.clone(), st.clone(), stop.clone()));
    let (cut, settled, transcript) = res?;
    sample(k, &rig.work, &st).await?; // the final state, after the model is gone

    // ── OS + kernel truth ────────────────────────────────────────────
    let now_t = now();
    let s = st.lock().expect("state");
    let mut checks: Vec<(String, bool)> = Vec::new();
    let mut info: Vec<String> = Vec::new();
    let starts: Vec<(&str, Option<String>)> = WORKERS.iter().map(|(n, _, _)| (*n, read(&rig.work, &format!("{n}.start")))).collect();
    let job_of: HashMap<&str, i64> = s.worker_of.iter().map(|(j, w)| (w.as_str(), *j)).collect();
    checks.push(check("all four workers started", starts.iter().all(|(_, v)| v.is_some())));
    checks.push(check(format!("all four workers ran at the same time (max {})", s.max_workers), s.max_workers >= 4));
    checks.push(check(format!(">= 4 monitors live at the same time (max {})", s.max_monitors), s.max_monitors >= 4));
    for (id, m) in &s.monitors {
        let job = m["job_id"].as_i64();
        let name = job.and_then(|j| s.worker_of.get(&j).cloned()).unwrap_or_else(|| m["job_id"].to_string());
        info.push(format!(
            "monitor {id} on {name}: match={} every={} delivered={}{}",
            quote_str(&m["match"]),
            quote_str(&m["every"]),
            quote_str(&m["delivered"]),
            if s.ended_while_running.get(id).copied().unwrap_or(false) { " · ended while its job ran" } else { "" }
        ));
    }
    for (n, fa, cadence) in WORKERS {
        let mine: Vec<&(i64, Value)> = s.monitors.iter().filter(|(_, m)| job_of.get(n).is_some_and(|j| m["job_id"].as_i64() == Some(*j))).collect();
        checks.push(check(
            format!("{n} had a monitor on its job every {cadence} s"),
            mine.iter().any(|(_, m)| m["every"].as_f64().or_else(|| m["every"].as_str().and_then(|t| t.parse().ok())) == Some(cadence as f64)),
        ));
        let dead_at = read(&rig.work, &format!("{n}.hb")).and_then(|t| t.trim().parse::<f64>().ok());
        let alive_now = dead_at.is_some_and(|d| now_t - d < 2.0);
        let start = starts.iter().find(|(x, _)| *x == n).and_then(|(_, v)| v.as_ref()).and_then(|t| t.trim().parse::<f64>().ok());
        if fa < 0 {
            let ran = match (dead_at, start) {
                (Some(d), Some(s0)) => d - s0,
                _ => 0.0,
            };
            info.push(format!("{n}: ran {ran:.1}s, no FATAL"));
            checks.push(check(format!("{n} ran ~the full minute before it was stopped ({ran:.0}s)"), ran >= W60_MIN_RUN));
            checks.push(check(format!("{n} is stopped at the end"), dead_at.is_some() && !alive_now));
            checks.push(check(format!("{n}'s monitor was CANCELLED while {n} still ran"), mine.iter().any(|(id, _)| s.ended_while_running.get(id).copied().unwrap_or(false))));
            continue;
        }
        let Some(fatal) = read(&rig.work, &format!("{n}.fatal")).filter(|f| !f.trim().is_empty()) else {
            checks.push(check(format!("{n} printed its FATAL line"), false));
            continue;
        };
        let mut parts = fatal.split_whitespace();
        let fatal_at: f64 = parts.next().and_then(|t| t.parse().ok()).unwrap_or(0.0);
        let code = parts.next().unwrap_or("").to_string();
        let lag = dead_at.map_or(f64::INFINITY, |d| d - fatal_at);
        let one_pass = dead_at.map_or(0.0, |d| s.busy_between(fatal_at, d));
        info.push(format!("{n}: FATAL code {code}, stopped {lag:.1}s after it ({one_pass:.1}s of it in the model's passes; cadence {cadence}s)"));
        checks.push(check(
            format!("{n} stopped EARLY, after its FATAL and within {cadence}s + {SLACK:.0}s + its {one_pass:.0}s of passes ({lag:.1}s)"),
            !alive_now && (0.0..=cadence as f64 + SLACK + one_pass).contains(&lag),
        ));
        checks.push(check(format!("{n}'s FATAL line shown to the user (code {code})"), transcript.contains(&code)));
    }
    checks.push(check(format!("no job still running at the end ({})", s.running.len()), s.running.is_empty()));
    checks.push(check(format!("no monitor still live at the end ({})", s.live.len()), s.live.is_empty()));
    drop(s);

    for line in &info {
        println!("     {line}");
    }
    if !cut.is_empty() {
        println!("     drive ended: {cut}");
    }
    if !settled.is_empty() {
        println!("     settle: {settled}");
    }
    Ok(verdict_of(&checks, "parallel monitors stopped the FATAL workers early; the rest cancelled and stopped", "a monitor check failed"))
}
