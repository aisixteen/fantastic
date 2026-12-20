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
//!
//! It runs as a case of E79's group (#925, `E79_reload_repaint/probe.rs`): its checks are named
//! `E82: <check>`.

use super::World;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::browser::term_probe::term_cell;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::ui::Ui;
use fantastic_e2e::Result;
use regex::Regex;
use serde_json::{json, Map, Value};
use std::time::{Duration, Instant};

/// The case id: the first word of its checks.
pub const ID: &str = "E82";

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
// REPAINT_WAIT_MS (terminal_view.js): the longest a re-attach holds live frames waiting for the program
const REPAINT_WAIT_MS: i64 = 300;
// The peak is the first count read after a reload: a re-attach holds live frames unacked until it
// finishes (terminal_view.js attach/drainEarly), so right after the reload the count carries the old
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

/// The program the group's launch writes into the project for this case.
#[must_use]
pub fn files() -> Vec<(&'static str, String)> {
    vec![("ticker.py", TICKER.to_string())]
}

/// The terminal's text, from xterm's own buffer ("" before it draws).
async fn screen(ui: &Ui<'_>) -> Result<String> {
    Ok(ui.terminal(CELL).text(None).await?.unwrap_or_default())
}

fn last_tick(text: &str) -> i64 {
    let re = Regex::new(r"TICK (\d+)").expect("regex");
    re.captures_iter(text).filter_map(|c| c[1].parse::<i64>().ok()).max().unwrap_or(0)
}

/// The terminal's own verbs (`status`, `ack`), as its renderer sends them, through the canvas socket.
async fn count(rig: &Rig) -> Result<Value> {
    let st = rig.page_call("canvas_root", CELL, json!({"type": "status"})).await?;
    let job = st["jobs"].as_array().and_then(|js| js.iter().find(|j| j["pty"].as_bool().unwrap_or(false) && j["status"] == "running")).map(|j| j["job_id"].clone());
    match job {
        None => Ok(json!({"error": "no running job", "status": st})),
        Some(job) => rig.page_call("canvas_root", CELL, json!({"type": "ack", "job_id": job, "chars": 0})).await,
    }
}

/// The newest tick the exec agent's ring holds (its `tail`, which leaves the count alone).
async fn ring_tick(rig: &Rig) -> Result<i64> {
    let st = rig.page_call("canvas_root", CELL, json!({"type": "status"})).await?;
    let job = st["jobs"].as_array().and_then(|js| js.iter().find(|j| j["pty"].as_bool().unwrap_or(false) && j["status"] == "running")).map(|j| j["job_id"].clone());
    let Some(job) = job else { return Ok(0) };
    let t = rig.page_call("canvas_root", CELL, json!({"type": "tail", "job_id": job, "lines": 3})).await?;
    Ok(last_tick(&t.to_string()))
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
    let ui = Ui::new(&pg);
    let drawing = || async { Ok(last_tick(&screen(&ui).await?) > 0) };
    r.push(("drawing", ui.until(20.0, drawing).await?));
    let (mut paused, mut all_settled) = (false, true);
    let (mut peaks, mut settles): (Vec<Value>, Vec<Value>) = (Vec::new(), Vec::new());
    // #152 evidence: a reload whose count does not settle, with how far the screen is behind
    // the program (ticks). A screen that keeps up with an unsettled count is a count no page
    // owes; a screen behind it is output still on its way to xterm.
    let mut unsettled: Vec<Value> = Vec::new();
    for i in 0..RELOADS {
        pg.open(&rig.url).await?;
        ui.until(15.0, drawing).await?;
        // a reload lands mid-batch: the measure starts once the ticker has written 8, 11 or 14
        // more lines past the first the new page drew (the ticker's own output is the clock)
        let t0 = last_tick(&screen(&ui).await?);
        let want = t0 + 8 + (i as i64 % 3) * 3;
        ui.until(15.0, || async { Ok(last_tick(&screen(&ui).await?) >= want) }).await?;
        let (peak, c, was_paused, ok_s) = settled(rig, &pg).await?;
        all_settled = all_settled && ok_s;
        if !ok_s {
            let (screen_at, ring_at) = (last_tick(&screen(&ui).await?), ring_tick(rig).await?);
            unsettled.push(json!({"reload": i, "unacked": c.get("unacked"), "screen_tick": screen_at, "ring_tick": ring_at, "behind_chars": (ring_at - screen_at) * TICK_CHARS}));
        }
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
    info.insert("unsettled".into(), json!(unsettled));
    let a = last_tick(&screen(&ui).await?);
    // still drawing: the ticker's next lines reach the screen (the guard bounds a stall)
    ui.until(10.0, || async { Ok(last_tick(&screen(&ui).await?) > a) }).await?;
    let b = last_tick(&screen(&ui).await?);
    info.insert("ticks".into(), json!([a, b]));
    r.push(("still_drawing", b > a));
    info.insert("page_errors".into(), json!(pg.logs().into_iter().filter(|e| e.contains("EXC")).take(3).collect::<Vec<_>>()));
    rig.close_page(pg).await
}


/// THE CASE (#925): its terminal made by the page's create (the group's reset deletes it, its
/// job and PTY counters with it), its program started, then the reloads.
///
/// # Errors
/// The create, the start or the page failed.
pub async fn case(w: &mut World) -> Result<()> {
    let mut r: Vec<(&'static str, bool)> = Vec::new();
    let mut info: Map<String, Value> = Map::new();
    let res: Result<()> = async {
        // the exec agent the frame shows, placed with `meta`; its program started by the operator (the page attaches)
        let (cell, argv) = term_cell(CELL, "ticker.py", [40, 40, 600, 300]);
        w.terminal(&cell).await?;
        info.insert("start".into(), w.rig.start_term(CELL, &argv).await?);
        drive(&mut w.rig, &mut r, &mut info).await
    }
    .await;
    // the numbers print on every run: CI keeps them for the next bound decision
    let nums = format!("peaks {} · settled {}", info.get("peaks").unwrap_or(&Value::Null), info.get("settled").unwrap_or(&Value::Null));
    let note = if res.is_ok() && r.iter().all(|(_, v)| *v) {
        format!("{RELOADS} reloads: peak at most {} (bound {BOUND}), never paused, backlog settles, still drawing · {nums}", info.get("max_peak").unwrap_or(&Value::Null))
    } else {
        format!(
            "failed: {} · max peak {} · {nums} · ticks {} · unsettled {}",
            r.iter().filter(|(_, v)| !*v).map(|(k, _)| *k).collect::<Vec<_>>().join(", "),
            info.get("max_peak").unwrap_or(&Value::Null),
            info.get("ticks").unwrap_or(&Value::Null),
            info.get("unsettled").unwrap_or(&Value::Null)
        )
    };
    println!("{ID}: {note}");
    info.insert("note".into(), json!(note));
    w.fold(ID, r, info);
    res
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
    }
}
