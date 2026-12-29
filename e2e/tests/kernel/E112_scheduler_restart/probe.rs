//! kernel/scheduler_restart — the scheduler fires, bounds a fire, and keeps its
//! schedules across a restart. NO MODEL.
//!
//! Why whole product: the scheduler fires on a real clock as itself at another agent, and its schedules survive a kernel process restart on the same directory.
//!
//! The PACKAGED rust host, every call over `web_rest`; the scheduler `sch` fires AS
//! ITSELF at the `slow` probe agent `tgt`, by one line on the caller (`sch`'s
//! `can: {tgt: call(work, sleep)}`; `tgt` keeps no list):
//!
//!   1. A FIRE: a 1 s schedule of `work` fires on its own — `history` records the
//!      target's reply, `list` counts the runs;
//!   2. A BOUNDED FIRE: `fire_timeout: 1` on a schedule of `sleep 30` — `tick_now`
//!      returns within the bound with a `timed_out` error and no result; the same
//!      schedule firing on its own records `timed_out` in `history` while the 1 s
//!      schedule keeps firing beside it;
//!   3. A SCHEDULE OF A VERB ITS LINE DOES NOT COVER is refused `not_allowed` naming
//!      the verb (the scheduler sees the target) and recorded;
//!   4. SCHEDULES MADE AT THE SAME MOMENT (#1316), while the 1 s schedule ticks and others are
//!      removed: every id answered is in `list`, every one removed is gone (and 5 finds the
//!      same after the restart);
//!   5. RESTART (SIGTERM, boot the same directory): every schedule comes back with
//!      its target, payload, interval, fire_timeout and paused flag, run counts never
//!      go backwards, the history from before is still there; a schedule created just
//!      before the stop that never fired fires after the boot; the 1 s schedule fires
//!      again; a paused schedule does not.
//!   6. A JOB DUE WHILE ITS LAST RUN STILL WORKS, A STOP DURING A CHECK, A REFUSED CHECK
//!      (team #447): a 1 s schedule of `sleep 3` fires again only once the fire before it
//!      settled; a check `sch`'s line does not cover is in `history` with no result; a schedule
//!      paused while its 3 s check (a command on the exec agent `chk`) runs does not fire when
//!      the check says yes, and fires once it is resumed.
//!   7. A JOB WHOSE LAST MESSAGE IS UNREAD (#1441): a 1 s schedule of `send` to the paused chat
//!      `lead` sends one message and no second, before the restart and after it; resumed, the
//!      chat's one request holds the message once, and the schedule sends again.

use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel};
use fantastic_e2e::fixtures::provider;
use fantastic_e2e::lines::{all, call};
use fantastic_e2e::mocks::Mock;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{now_ts, same, short, truthy};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use futures_util::future::join_all;
use serde_json::{json, Map, Value};
use std::future::Future;
use std::time::{Duration, Instant};

pub const PROBE: Probe = Probe { id: "scheduler_restart", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// The fields of a schedule that must survive a restart unchanged.
const KEPT: [&str; 6] = ["id", "target", "payload", "interval_seconds", "paused", "fire_timeout"];

/// The model the chat of 7 asks, and the job's message.
const MODEL: &str = "mock-lead";
const BRIEF: &str = "JOB-BRIEF: look at the coverage";

/// How many schedules are made at the same moment.
const AT_ONCE: usize = 24;

async fn poll<T, F, Fut>(bound: f64, mut f: F) -> Result<Option<T>>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<Option<T>>>,
{
    let end = Instant::now() + Duration::from_secs_f64(bound);
    loop {
        if let Some(v) = f().await? {
            return Ok(Some(v));
        }
        if Instant::now() >= end {
            return Ok(None);
        }
        // NO EVENT: `f` reads the schedule's history by a call, which pushes nothing
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn schedules(hk: &HostKernel) -> Result<Map<String, Value>> {
    let r = hk.send("sch", json!({"type": "list"})).await?;
    let mut out = Map::new();
    for s in r["schedules"].as_array().into_iter().flatten() {
        if let Some(id) = s["id"].as_str() {
            out.insert(id.to_string(), s.clone());
        }
    }
    Ok(out)
}

async fn history(hk: &HostKernel, sid: &str) -> Result<Vec<Value>> {
    let r = hk.send("sch", json!({"type": "history", "schedule_id": sid, "limit": 500})).await?;
    Ok(r["history"].as_array().cloned().unwrap_or_default())
}

async fn schedule(hk: &HostKernel, c: &mut Checks, tag: &str, args: Value) -> Result<String> {
    let mut p = json!({"type": "schedule"});
    p.as_object_mut().expect("a map").extend(args.as_object().cloned().unwrap_or_default());
    let r = hk.send("sch", p).await?;
    let sid = r["schedule_id"].as_str().map(str::to_string);
    c.need(sid.is_some(), format!("schedule {tag}: {}", short(&r, 200)));
    Ok(sid.unwrap_or_default())
}

/// The environment of the check's command: nothing but what the OS needs to start a program.
fn child_env() -> Value {
    if cfg!(windows) {
        json!({"SYSTEMROOT": fantastic_e2e::probe::knob("SYSTEMROOT").unwrap_or_default()})
    } else {
        json!({})
    }
}

fn err_starts(e: &Value, prefix: &str) -> bool {
    e["error"].as_str().is_some_and(|s| s.starts_with(prefix))
}

fn ok_fires(h: &[Value]) -> Vec<Value> {
    h.iter().filter(|e| e["error"].is_null()).cloned().collect()
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &name)?;
    let work = oslayer::mkdtemp("e2e-sched-")?;
    let mut c = Checks::new();
    let model = Mock::vllm(MODEL).await?;
    let out = steps(&spec, &work, &model, &mut c).await;
    model.stop();
    let _ = std::fs::remove_dir_all(&work);
    out?;
    Ok(c.outcome(&ctx.runtime))
}

/// Wait until schedule `sid` moved over `n` more slots; its row then.
async fn slots(hk: &HostKernel, sid: &str, n: f64) -> Result<Value> {
    let next = |s: &Map<String, Value>| s.get(sid).and_then(|s| s["next_run"].as_f64()).unwrap_or(0.0);
    let from = next(&schedules(hk).await?);
    let row = poll(30.0, || async move {
        let s = schedules(hk).await?;
        Ok((next(&s) >= from + n).then(|| s.get(sid).cloned().unwrap_or(json!({}))))
    })
    .await?;
    Ok(row.unwrap_or(json!({"error": "its next_run stood still"})))
}

async fn steps(spec: &fantastic_e2e::host::KernelSpec, work: &std::path::Path, model: &Mock, c: &mut Checks) -> Result<()> {
    let mut hk = HostKernel::boot(spec, work).await?;
    let r = hk.create(json!({"parent_id": "rest", "handler_module": "slow_probe.tools", "id": "tgt"})).await?;
    c.need(r["id"] == "tgt", format!("create tgt: {}", short(&r, 200)));
    // the exec agent a check runs a command on (6)
    let run_dir = work.join("run");
    std::fs::create_dir_all(&run_dir)?;
    let r = hk
        .create(json!({"parent_id": "rest", "handler_module": "exec_bridge.tools", "id": "chk",
                       "cwd": run_dir.to_string_lossy(), "env": child_env(), "allowed": [".*"]}))
        .await?;
    c.need(r["id"] == "chk", format!("create chk: {}", short(&r, 200)));
    // the chat a job writes to (7), its provider and its memory, which is on disk: the pause and
    // the message are read back after the restart
    let r = hk
        .create(json!({"parent_id": "rest", "handler_module": "sqlite_store.tools", "id": "notes", "path": "notes.sqlite3"}))
        .await?;
    c.need(r["id"] == "notes", format!("create notes: {}", short(&r, 200)));
    let r = hk
        .create(json!({"parent_id": "rest", "handler_module": "vllm_backend.tools", "id": "ai", "endpoint": model.url(),
                       "model": MODEL, "context_window": 262_144, "max_tokens": 8192, "kv_overflow": "evict", "memory_store_id": "notes",
                       "can": {"notes": all()}}))
        .await?;
    c.need(r["id"] == "ai", format!("create ai: {}", short(&r, 200)));
    let r = hk
        .create(json!({"parent_id": "rest", "handler_module": "ai_chat.tools", "id": "lead", "provider_id": "ai",
                       "model": MODEL, "context_window": 262_144, "memory_store_id": "notes",
                       "can": {"notes": all(), "ai": provider()}}))
        .await?;
    c.need(r["id"] == "lead", format!("create lead: {}", short(&r, 200)));
    // the lines name `tgt`, `chk` and `lead`, so `sch` is created after them
    let r = hk
        .create(json!({"parent_id": "rest", "handler_module": "scheduler.tools", "id": "sch",
                       "can": {"tgt": call(&["work", "sleep"]), "chk": call(&["run"]), "lead": call(&["send"])}}))
        .await?;
    c.need(r["id"] == "sch", format!("create sch: {}", short(&r, 200)));
    let trec = hk.send("tgt", json!({"type": "reflect"})).await?;
    c.need(trec["id"] == "tgt" && !truthy(&trec["can"]),
           format!("tgt holds no line and keeps no list of callers: can={}", trec["can"]));

    // 1 · a fire on its own
    let every_id = schedule(&hk, c, "every 1 s: work",
                            json!({"target": "tgt", "payload": {"type": "work"}, "interval_seconds": 1})).await?;
    let every = every_id.as_str();
    let hkr = &hk;
    let fired = poll(15.0, || async move { let f = ok_fires(&history(hkr, every).await?); Ok((!f.is_empty()).then_some(f)) }).await?;
    let first = fired.as_ref().and_then(|f| f.first().cloned()).unwrap_or(json!({}));
    c.need(fired.is_some() && first["result"]["runs"].is_i64() && first["target"] == "tgt"
           && same(&first["payload"], &json!({"type": "work"})),
           format!("it fires on its own; history records the reply: {}", short(&first, 200)));
    let n = schedules(&hk).await?.get(every).map(|s| s["run_count"].clone()).unwrap_or(Value::Null);
    c.need(n.as_i64().is_some_and(|n| n >= 1), format!("list counts the runs: run_count={n}"));

    // 2 · a bounded fire
    let hung = schedule(&hk, c, "sleep 30, fire_timeout 1, hourly",
                        json!({"target": "tgt", "payload": {"type": "sleep", "seconds": 30},
                               "interval_seconds": 3600, "fire_timeout": 1})).await?;
    let t0 = Instant::now();
    let t = hk.send_timeout("sch", json!({"type": "tick_now", "schedule_id": hung}), Duration::from_secs(60)).await?;
    let took = t0.elapsed().as_secs_f64();
    c.need(t["fired"] == true && t["result"].is_null() && err_starts(&t, "timed_out"),
           format!("tick_now of a hung target: a timed_out error, no result: {}", short(&t, 200)));
    c.need(took < 10.0, format!("tick_now returns within the bound ({took:.1} s for a 30 s sleep)"));
    let h = history(&hk, &hung).await?;
    c.need(h.len() == 1 && err_starts(&h[0], "timed_out"),
           format!("history records the bounded fire: {}", short(&Value::Array(h.clone()), 200)));
    let auto_id = schedule(&hk, c, "sleep 30, fire_timeout 1, every 1 s",
                           json!({"target": "tgt", "payload": {"type": "sleep", "seconds": 30},
                                  "interval_seconds": 1, "fire_timeout": 1})).await?;
    let auto = auto_id.as_str();
    let before = history(&hk, every).await?.len();
    let timed = poll(15.0, || async move {
        let f: Vec<Value> = history(hkr, auto).await?.into_iter().filter(|e| err_starts(e, "timed_out")).collect();
        Ok((!f.is_empty()).then_some(f))
    }).await?;
    c.need(timed.is_some(), format!("the hung schedule firing on its own records timed_out: {}",
                                    short(&Value::Array(timed.clone().unwrap_or_default()), 200)));
    let more = poll(15.0, || async move { Ok((history(hkr, every).await?.len() >= before + 2).then_some(())) }).await?;
    let now = history(&hk, every).await?.len();
    c.need(more.is_some(), format!("the 1 s schedule keeps firing beside it ({before} → {now})"));
    let r = hk.send("sch", json!({"type": "unschedule", "schedule_id": auto})).await?;
    c.need(r["removed"] == true, format!("unschedule the hung one: {}", short(&r, 200)));

    // 3 · a verb the scheduler's line does not cover
    let denied = schedule(&hk, c, "a verb sch's line on tgt does not cover",
                          json!({"target": "tgt", "payload": {"type": "started"}, "interval_seconds": 3600})).await?;
    let d = hk.send("sch", json!({"type": "tick_now", "schedule_id": denied})).await?;
    let names = |e: &Value| e["error"].as_str().unwrap_or("").contains("'sch' holds no call 'started' on 'tgt'");
    c.need(d["result"].is_null() && err_starts(&d, "failed") && names(&d),
           format!("the gate refuses the fire naming the verb (sch sees tgt), and tick_now says so: {}", short(&d, 200)));
    let dh = history(&hk, &denied).await?;
    c.need(dh.len() == 1 && names(&dh[0]), format!("history records the refused fire: {}", short(&Value::Array(dh.clone()), 200)));

    // 4 · many at the same moment: schedules made, and the ones of the round before removed
    let mut gone: Vec<String> = Vec::new();
    let mut last: Vec<String> = Vec::new();
    for round in 1..=3 {
        let made = join_all((0..AT_ONCE).map(|_| hk.send("sch", json!({
            "type": "schedule", "target": "tgt", "payload": {"type": "work"}, "interval_seconds": 3600}))));
        let removed = join_all(last.iter().map(|id| hk.send("sch", json!({"type": "unschedule", "schedule_id": id}))));
        let (made, removed) = futures_util::future::join(made, removed).await;
        let removed = removed.into_iter().collect::<Result<Vec<_>>>()?;
        c.need(removed.iter().all(|r| r["removed"] == true), format!("round {round}: {} removed at once", removed.len()));
        gone.append(&mut last);
        for r in made {
            last.extend(r?["schedule_id"].as_str().map(str::to_string));
        }
        let listed = schedules(&hk).await?;
        let lost: Vec<&String> = last.iter().filter(|id| !listed.contains_key(*id)).collect();
        let back: Vec<&String> = gone.iter().filter(|id| listed.contains_key(*id)).collect();
        c.need(last.len() == AT_ONCE && lost.is_empty(),
               format!("round {round}: {AT_ONCE} schedules made at once, each id is in the list; lost: {lost:?}"));
        c.need(back.is_empty(), format!("round {round}: no removed schedule is back: {back:?}"));
    }

    // 7 · a paused chat reads nothing: one message, and none after it
    let r = hk.send("lead", json!({"type": "pause"})).await?;
    c.need(r["paused"] == true, format!("pause the chat: {}", short(&r, 200)));
    let brief_id = schedule(&hk, c, "a message to the paused chat, every 1 s",
                            json!({"target": "lead", "payload": {"type": "send", "client_id": "sch", "text": BRIEF}, "interval_seconds": 1})).await?;
    let brief = brief_id.as_str();
    let row = slots(&hk, brief, 3.5).await?;
    let h = history(&hk, brief).await?;
    c.need(row["run_count"] == 1 && h.len() == 1 && h[0]["result"]["held"] == 1,
           format!("4 slots, one message: the chat has not read it: {} · {}", short(&row, 300), short(&Value::Array(h), 300)));

    // 5 · restart
    let paused = schedule(&hk, c, "paused, every 1 s",
                          json!({"target": "tgt", "payload": {"type": "work"}, "interval_seconds": 1})).await?;
    let r = hk.send("sch", json!({"type": "pause", "schedule_id": paused})).await?;
    c.need(r["paused"] == true, format!("pause one schedule: {}", short(&r, 200)));
    let late_id = schedule(&hk, c, "every 3 s, created just before the stop",
                           json!({"target": "tgt", "payload": {"type": "work"}, "interval_seconds": 3})).await?;
    let late = late_id.as_str();
    let old = schedules(&hk).await?;
    c.need(old.get(late).is_some_and(|s| s["run_count"] == 0), "the late one has not fired before the stop");
    hk.close().await;
    drop(hk);
    let booted = now_ts();
    let hk = HostKernel::boot(spec, work).await?;
    let hkr = &hk;
    let new = schedules(&hk).await?;
    let (mut ks_new, mut ks_old): (Vec<&String>, Vec<&String>) = (new.keys().collect(), old.keys().collect());
    ks_new.sort();
    ks_old.sort();
    c.need(ks_new == ks_old, format!("every schedule comes back: {ks_new:?} vs {ks_old:?}"));
    for (sid, s) in &old {
        let got = new.get(sid).cloned().unwrap_or(json!({}));
        let diff: Vec<String> = KEPT.iter().filter(|k| !same(&s[**k], &got[**k]))
            .map(|k| format!("{k}: {} → {}", s[*k], got[*k])).collect();
        c.need(diff.is_empty(), format!("{sid}: target/payload/interval/paused/fire_timeout kept: {}",
                                        if diff.is_empty() { "equal".to_string() } else { diff.join(", ") }));
        let (a, b) = (s["run_count"].as_i64().unwrap_or(0), got["run_count"].as_i64().unwrap_or(0));
        c.need(b >= a, format!("{sid}: run_count never goes backwards ({} → {})", s["run_count"], got["run_count"]));
    }
    c.need(history(&hk, &hung).await?.len() == 1, "the history from before the stop is still there");
    let lf = poll(15.0, || async move {
        let f: Vec<Value> = history(hkr, late).await?.into_iter()
            .filter(|e| e["ts"].as_f64().unwrap_or(0.0) >= booted - 1.0 && e["error"].is_null()).collect();
        Ok((!f.is_empty()).then_some(f))
    }).await?;
    c.need(lf.is_some(), format!("the late schedule fires after the boot: {}", short(&Value::Array(lf.unwrap_or_default()), 200)));
    let ef = poll(15.0, || async move {
        let f: Vec<Value> = history(hkr, every).await?.into_iter()
            .filter(|e| e["ts"].as_f64().unwrap_or(0.0) >= booted).collect();
        Ok((!f.is_empty()).then_some(f))
    }).await?;
    c.need(ef.is_some(), format!("the 1 s schedule fires again after the boot ({} fires)", ef.map_or(0, |f| f.len())));
    let pr = schedules(&hk).await?.get(&paused).cloned().unwrap_or(json!({}));
    let old_runs = old.get(&paused).map(|s| s["run_count"].clone()).unwrap_or(Value::Null);
    c.need(pr["paused"] == true && same(&pr["run_count"], &old_runs) && history(&hk, &paused).await?.is_empty(),
           format!("the paused schedule stays paused and never fired: {}", short(&pr, 200)));
    let rf = hk.send("sch", json!({"type": "reflect"})).await?;
    c.need(rf["running"] == true, format!("the fire loop runs after the boot: {}", short(&rf, 200)));

    // 7 · after the restart too, until the chat reads it
    let row = slots(&hk, brief, 2.5).await?;
    c.need(row["run_count"] == 1 && model.passes().is_empty(),
           format!("after the restart it still sends nothing: {}, requests {}", short(&row, 300), model.passes().len()));
    let r = hk.send("lead", json!({"type": "resume"})).await?;
    let again = poll(30.0, || async move {
        Ok(schedules(hkr).await?.get(brief).is_some_and(|s| s["run_count"].as_i64().unwrap_or(0) >= 2).then_some(()))
    }).await?;
    let held = model.passes().first().and_then(|q| q.body.clone()).map_or(0, |b| b["messages"].to_string().matches(BRIEF).count());
    c.need(r["resumed"] == true && again.is_some() && held == 1,
           format!("resumed, the chat's first request holds the message once ({held}) and the schedule sends again: {}", again.is_some()));
    let r = hk.send("sch", json!({"type": "unschedule", "schedule_id": brief})).await?;
    c.need(r["removed"] == true, format!("unschedule the message: {}", short(&r, 200)));

    // 6 · due while its last run still works: the slot is skipped
    let slow_id = schedule(&hk, c, "sleep 3, every 1 s",
                           json!({"target": "tgt", "payload": {"type": "sleep", "seconds": 3}, "interval_seconds": 1})).await?;
    let slow = slow_id.as_str();
    let two = poll(30.0, || async move { let h = history(hkr, slow).await?; Ok((h.len() >= 2).then_some(h)) }).await?;
    let ts: Vec<f64> = two.unwrap_or_default().iter().map(|e| e["ts"].as_f64().unwrap_or(0.0)).collect();
    let runs = schedules(&hk).await?.get(slow).and_then(|s| s["run_count"].as_i64()).unwrap_or(-1);
    c.need(ts.len() >= 2 && ts.windows(2).all(|w| w[1] - w[0] >= 2.9) && runs <= i64::try_from(ts.len()).unwrap_or(0) + 1,
           format!("a 1 s schedule of a 3 s fire starts again only after the fire before settled: starts {ts:?}, run_count {runs}"));
    let r = hk.send("sch", json!({"type": "unschedule", "schedule_id": slow})).await?;
    c.need(r["removed"] == true, format!("unschedule the slow one: {}", short(&r, 200)));
    // a refused check is in the history
    let blind_id = schedule(&hk, c, "a check sch's line on tgt does not cover",
                            json!({"target": "tgt", "payload": {"type": "work"}, "interval_seconds": 1,
                                   "only_if": {"target": "tgt", "payload": {"type": "started"}}})).await?;
    let blind = blind_id.as_str();
    let bh = poll(15.0, || async move { let h = history(hkr, blind).await?; Ok((!h.is_empty()).then_some(h)) }).await?;
    let b0 = bh.and_then(|h| h.first().cloned()).unwrap_or(json!({}));
    let said = b0["error"].as_str().unwrap_or("");
    c.need(b0["result"].is_null() && said.contains("its only_if check failed") && said.contains("'sch' holds no call 'started' on 'tgt'"),
           format!("history records the refused check, with no result: {}", short(&b0, 300)));
    let r = hk.send("sch", json!({"type": "unschedule", "schedule_id": blind})).await?;
    c.need(r["removed"] == true, format!("unschedule the refused one: {}", short(&r, 200)));
    // a pause that lands while the check runs stops the fire
    let py = fantastic_e2e::pyexec::python()?.display().to_string();
    let check = json!({"type": "run", "command": py, "args": ["-c", "import time; time.sleep(3); print('go')"]});
    let gated_id = schedule(&hk, c, "work behind a 3 s check, every 1 s",
                            json!({"target": "tgt", "payload": {"type": "work"}, "interval_seconds": 1,
                                   "only_if": {"target": "chk", "payload": check}})).await?;
    let gated = gated_id.as_str();
    let taken = poll(15.0, || async move {
        Ok(schedules(hkr).await?.get(gated).is_some_and(|s| s["run_count"].as_i64().unwrap_or(0) >= 1).then_some(()))
    }).await?;
    let r = hk.send("sch", json!({"type": "pause", "schedule_id": gated})).await?;
    // NO EVENT: nothing says "the check settled and no fire went out"; the check takes 3 s
    tokio::time::sleep(Duration::from_secs(5)).await;
    let gh = history(&hk, gated).await?;
    c.need(taken.is_some() && r["paused"] == true && gh.is_empty(),
           format!("paused while its check runs: the check's yes fires nothing: {}", short(&Value::Array(gh), 300)));
    let r = hk.send("sch", json!({"type": "resume", "schedule_id": gated})).await?;
    let gf = poll(30.0, || async move { let f = ok_fires(&history(hkr, gated).await?); Ok((!f.is_empty()).then_some(f)) }).await?;
    let g0 = gf.and_then(|f| f.first().cloned()).unwrap_or(json!({}));
    c.need(r["resumed"] == true && g0["result"]["runs"].is_i64(),
           format!("resumed, the same check says yes and it fires: {}", short(&g0, 200)));
    let r = hk.send("sch", json!({"type": "unschedule", "schedule_id": gated})).await?;
    c.need(r["removed"] == true, format!("unschedule the gated one: {}", short(&r, 200)));
    let mut hk = hk;
    hk.close().await;
    Ok(())
}
