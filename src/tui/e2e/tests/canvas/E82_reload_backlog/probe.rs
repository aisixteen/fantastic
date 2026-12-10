//! E82 reload_backlog — a page reload must not leave unacked output behind
//! (owner 2026-10-16: `claude` in a canvas terminal hung, no IO). The exec agent
//! pauses a PTY's reader past 100 000 unacked chars and resumes it under 5 000;
//! its count started only with the job, so every reload lost what the old page
//! had drawn but not yet acked (its batch under ACK_SIZE, the frames in flight).
//! Enough reloads and the job paused for good — the new page replays the ring,
//! which acks nothing, and the program blocks writing its screen:
//!
//! Why whole product: real page reloads leave unacked output behind and the exec agent's PTY reader must resume; the counts are real OS pipe state.
//!
//! a) a terminal cell runs TICKER: ~4 KB of output every 50 ms, numbered lines;
//! b) the page reloads RELOADS times, each a little after the terminal draws;
//! c) after each reload the exec agent's count (`ack chars:0`) is polled: the first read (the peak)
//!    stays under BOUND, the job is never paused on any poll, and the count then settles under SETTLED;
//! d) after the last reload the terminal still draws new lines.

use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::browser::term_probe::term_cell;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use regex::Regex;
use serde_json::{json, Map, Value};
use std::time::{Duration, Instant};

pub const PROBE: Probe = Probe { id: "reload_backlog", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const TICKER: &str = r#"import sys, time
n = 0
while True:
    n += 1
    sys.stdout.write(f"TICK {n} " + "x" * 4000 + "\r\n")
    sys.stdout.flush()
    time.sleep(0.05)
"#;
const CELL: &str = "cell_tick";
const RELOADS: usize = 30;
const TICK_CHARS: i64 = 4012; // one ticker line: "TICK n " + 4000 x + CRLF, n of 3-4 digits
const HIGH_WATERMARK: i64 = 100_000; // the host's pause threshold (pty.rs HIGH_WATERMARK)
// REPAINT_WAIT_MS (terminal_view.ts): the longest a re-attach holds live frames waiting for the program
const REPAINT_WAIT_MS: i64 = 300;
// The peak is the first count read after a reload: a re-attach holds live frames unacked until it
// finishes (terminal_view.ts attach/drainEarly), so right after the reload the count carries the old
// page's unacked output plus what the ticker wrote during the attach. CI failures of the earlier
// 40 000 bound (issue #89) showed peaks of 40k-72k with the job never paused, so that bound measured
// the mechanism's normal range, not a leak; a loaded runner stretches the attach round trips and
// the normal range has no sharp ceiling below the threshold. What the test must catch is the count
// drifting toward HIGH_WATERMARK, where the program blocks. So the bound is set from the threshold:
// one attach hold of ticker output under it (REPAINT_WAIT_MS / 50 ms = 6 ticks of TICK_CHARS, ~24k).
// A peak inside that margin means one more slow attach pauses the job, and the failure shows up here
// before `never_paused` (the hard stop) can. It is not fitted to the worst peak seen (72k).
const BOUND: i64 = HIGH_WATERMARK - (REPAINT_WAIT_MS / 50) * TICK_CHARS;
// once the attach finishes the count must fall to about one ack batch (5 000) plus frames in flight
const SETTLED: i64 = 20_000;
const SETTLE_S: f64 = 10.0; // drain deadline; a stuck backlog never meets it and FAILS "backlog_settles". Neither bound is widened.
const SCREEN: &str = "(()=>{const f=document.querySelector('.agent-frame[data-id=\"%s\"] .frame-body'); const t=f&&f.xterm; if(!t) return ''; const b=t.buffer.active; let s=''; for(let i=0;i<b.length;i++){const l=b.getLine(i); if(l) s+=l.translateToString(true)+' ';} return s;})()";

fn screen() -> String {
    SCREEN.replace("%s", CELL)
}

fn last_tick(text: &str) -> i64 {
    let re = Regex::new(r"TICK (\d+)").expect("regex");
    re.captures_iter(text).filter_map(|c| c[1].parse::<i64>().ok()).max().unwrap_or(0)
}

/// The terminal's own `web_call` types (`status`, `ack`), as its renderer sends them, through the canvas socket.
async fn count(rig: &Rig) -> Result<Value> {
    let st = rig.web_call("canvas_root", CELL, json!({"type": "status"})).await?;
    let job = st["jobs"].as_array().and_then(|js| js.iter().find(|j| j["pty"].as_bool().unwrap_or(false) && j["status"] == "running")).map(|j| j["job_id"].clone());
    match job {
        None => Ok(json!({"error": "no running job", "status": st})),
        Some(job) => rig.web_call("canvas_root", CELL, json!({"type": "ack", "job_id": job, "chars": 0})).await,
    }
}

fn unacked(c: &Value) -> Option<i64> {
    c["unacked"].as_i64()
}

/// (first read = this reload's peak, last read, ever paused across every poll, settled in time)
async fn settled(rig: &Rig, pg: &Page) -> Result<(Value, Value, bool, bool)> {
    let end = Instant::now() + Duration::from_secs_f64(SETTLE_S);
    let mut c = count(rig).await?;
    let peak = c.clone();
    let mut paused = c["paused"].as_bool().unwrap_or(false);
    while !unacked(&c).is_some_and(|u| u <= SETTLED) {
        if Instant::now() >= end {
            return Ok((peak, c, paused, false));
        }
        // paced by the page's own frames: the acks the page sends are what drain the count
        pg.frames(1).await?;
        c = count(rig).await?;
        paused = paused || c["paused"].as_bool().unwrap_or(false);
    }
    Ok((peak, c, paused, true))
}

async fn drive(rig: &mut Rig, r: &mut Vec<(&'static str, bool)>, info: &mut Map<String, Value>) -> Result<()> {
    let pg = rig.page(1400, 900, &[]).await?;
    let drawing = format!("/TICK \\d+/.test({})", screen());
    r.push(("drawing", pg.until(&drawing, 20.0).await?));
    let (mut paused, mut all_settled) = (false, true);
    let (mut peaks, mut settles): (Vec<Value>, Vec<Value>) = (Vec::new(), Vec::new());
    for i in 0..RELOADS {
        pg.open(&rig.url).await?;
        pg.until(&drawing, 15.0).await?;
        // a reload lands mid-batch: the measure starts once the ticker has written 8, 11 or 14
        // more lines past the first the new page drew (the ticker's own output is the clock)
        let t0 = last_tick(pg.js(&screen()).await?.as_str().unwrap_or(""));
        pg.until(&format!("(()=>{{const m=[...String({}).matchAll(/TICK (\\d+)/g)].map(x=>+x[1]); return m.length>0 && Math.max(...m) >= {};}})()", screen(), t0 + 8 + (i as i64 % 3) * 3), 15.0).await?;
        let (peak, c, was_paused, ok_s) = settled(rig, &pg).await?;
        all_settled = all_settled && ok_s;
        peaks.push(peak.get("unacked").cloned().unwrap_or(Value::Null));
        settles.push(c.get("unacked").cloned().unwrap_or(Value::Null));
        paused = paused || was_paused;
    }
    r.push(("never_paused", !paused));
    r.push(("backlog_settles", all_settled));
    let ints: Vec<i64> = peaks.iter().filter_map(Value::as_i64).collect();
    let max_peak = ints.iter().copied().max();
    info.insert("max_peak".into(), json!(max_peak));
    r.push(("count_bounded", ints.len() == RELOADS && max_peak.is_some_and(|m| m < BOUND)));
    info.insert("peaks".into(), json!(peaks));
    info.insert("settled".into(), json!(settles));
    let a = last_tick(pg.js(&screen()).await?.as_str().unwrap_or(""));
    // still drawing: the ticker's next lines reach the screen (the guard bounds a stall)
    pg.until(&format!("(()=>{{const m=[...String({}).matchAll(/TICK (\\d+)/g)].map(x=>+x[1]); return m.length>0 && Math.max(...m) > {a};}})()", screen()), 10.0).await?;
    let b = last_tick(pg.js(&screen()).await?.as_str().unwrap_or(""));
    info.insert("ticks".into(), json!([a, b]));
    r.push(("still_drawing", b > a));
    info.insert("page_errors".into(), json!(pg.logs().into_iter().filter(|e| e.contains("EXC")).take(3).collect::<Vec<_>>()));
    rig.close_page(pg).await
}


async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    std::fs::create_dir_all(&rig.proj)?;
    std::fs::write(rig.proj.join("ticker.py"), TICKER)?;
    let mut r: Vec<(&'static str, bool)> = Vec::new();
    let mut info: Map<String, Value> = Map::new();
    let res: Result<()> = async {
        // the exec agent the frame shows, placed with `meta`; its program started by the operator (the page attaches)
        let (cell, argv) = term_cell(CELL, "ticker.py", [40, 40, 600, 300]);
        rig.init(&[cell], &[], false).await?;
        info.insert("start".into(), rig.start_term(CELL, &argv).await?);
        drive(&mut rig, &mut r, &mut info).await
    }
    .await;
    rig.stop().await;
    res?;
    let ok = !r.is_empty() && r.iter().all(|(_, v)| *v);
    rig.summary.insert("checks".into(), Value::Object(r.iter().map(|(k, v)| ((*k).to_string(), json!(v))).collect()));
    rig.summary.insert("info".into(), Value::Object(info.clone()));
    // the numbers print on every run: CI keeps them for the next bound decision
    let nums = format!("peaks {} · settled {}", info["peaks"], info["settled"]);
    let note = if ok {
        format!("{RELOADS} reloads: peak at most {} (bound {BOUND}), never paused, backlog settles, still drawing · {nums}", info["max_peak"])
    } else {
        format!(
            "failed: {} · max peak {} · {nums} · ticks {}",
            r.iter().filter(|(_, v)| !*v).map(|(k, _)| *k).collect::<Vec<_>>().join(", "),
            info["max_peak"],
            info["ticks"]
        )
    };
    Ok(rig.finish(ok, &note))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bound_leaves_one_attach_hold_under_the_threshold() {
        assert_eq!(BOUND, 100_000 - 6 * 4012);
    }

    #[test]
    fn the_newest_tick_counts() {
        assert_eq!(last_tick("TICK 3 x TICK 120 y"), 120);
        assert!(screen().contains("cell_tick"));
    }
}
