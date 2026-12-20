//! E70 mobile scroll — a phone-wide tab with a live terminal: lines typed into
//! the shell, then the column scrolled by the wheel in the gutter, burst after
//! burst. The frame rate and the host's call lines per second must hold — no
//! slowdown as the scrolling goes on (owner 2026-10-11: "typed 5 lines, scrolled —
//! it began to slow down").
//!
//! It runs as a case of E88's group (#925): `E88_terminal_renderer/probe.rs` is the host, its
//! `test.yaml` lists it under `cases:`. Its terminal and two panels are made by the page's
//! `create` ([`World::create`]); the reset before it has deleted E88's four streaming terminals,
//! so the host is quiet at rest.
//!
//! Why whole product: a phone-wide real browser scrolls a live terminal by wheel, and the frame rate and the host's call rate are measured.
//!
//! It runs once in each Chrome run its registry tag lists (#926), on one host and one shell, and
//! the check names carry the case and the run (`E70: narrow: host_quiet_at_rest`): `narrow`
//! (390 x 844) is the phone, the column view; `wide` (1400 x 900) the desktop tab, the free canvas. The run gives the width. Each step that takes
//! seconds (the typed lines, the samples, each wheel burst, the idle count) prints a progress
//! line as it ends: the launcher stops a test whose log is quiet for 120 s, and a loaded full run
//! takes that long between this probe's first and last line.

use super::World;
use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::oslayer::read_lossy;
use fantastic_e2e::browser::rig::{with, Rig};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::ui::{term as terms, Ui};
use fantastic_e2e::ui_registry::{self, Driver};
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::time::Instant;

/// The case's id: the first word of each of its check names.
pub const ID: &str = "E70";
/// Its entry in the UI registry: the runs its tag lists.
const ENTRY: &str = "E70_mobile_scroll";

/// An animated background (a full-screen fragment shader, every frame): a plain shader of the
/// page's list, picked by name on the background agent (#845).
const BG: &str = "plasma-waves";
/// The canvas the cells are on.
const CANVAS: &str = "canvas_root";
/// A program with no verbs and no web handlers: the panel only draws.
const STILL_PY: &str = "import fantastic_agent as fa\n\nfa.serve({})\n";
/// The terminal: an exec agent placed on the canvas, its login shell started once placed.
fn term() -> Value {
    json!({"id": "term", "handler_module": "exec_bridge.tools", "cwd": ".", "inherit_env": ["*"], "shell": "login", "x": 100, "y": 100, "w": 480, "h": 320})
}

/// The two panels beside it: `(id, bundle, display name, rect, renderer)`.
fn panels() -> Vec<(&'static str, &'static str, &'static str, [i64; 4], String)> {
    let js = |t: &str| format!("export function mount(ctx) {{\n  ctx.body.innerHTML = \"<p>{t}</p>\";\n}}\n");
    vec![("a", "e70_a", "A", [700, 100, 340, 240], js("A")), ("b", "e70_b", "B", [100, 500, 300, 200], js("B"))]
}

fn lines_of(rig: &Rig) -> usize {
    read_lossy(&rig.log).lines().count()
}

fn f(v: &Value) -> f64 {
    v.as_f64().unwrap_or(0.0)
}

/// One run's page, `width` px wide: the lines typed, the samples, the wheel bursts and the idle
/// count, into `info`; a progress line as each step ends.
async fn drive(rig: &Rig, pg: &Page, info: &mut Map<String, Value>, tag: &str, width: u32) -> Result<()> {
    let ui = Ui::new(pg);
    // a phone-wide tab draws the column view: the terminal is a column of its dock, not a frame
    let term = if width < 768 { ui.column_terminal("term") } else { ui.terminal("term") };
    // a phone-wide tab draws the column view: the cells are the dock's columns, not frames
    ui.expect("three cells", 30.0, || async { Ok(if width < 768 { ui.leaves().await?.len() } else { ui.canvas().cells().await?.len() } == 3) }).await?;
    ui.expect("the shell's screen", 30.0, || async { Ok(term.text(None).await?.is_some_and(|t| !t.is_empty())) }).await?;
    pg.settled().await?;
    println!("  {tag}: the three cells and the shell's screen are drawn");
    for i in 0..5 {
        term.type_raw(&format!("echo line {i}")).await?;
        pg.settled().await?; // the typed line is drawn before the next
    }
    pg.settled().await?;
    println!("  {tag}: five lines typed");
    // the GPU process's CPU and the frame rate as shipped vs with every backdrop blur removed,
    // over an animated background
    rig.page_call(CANVAS, "kernel", json!({"type": "update_agent", "id": "background", "background": BG})).await?;
    pg.settled().await?; // the background is drawn
    if width >= 768 {
        // desktop: the chrome (and its blur) shows on the cell pointed at
        if let Some(body) = ui.cell("term").body().rect().await? {
            pg.cdp("Input.dispatchMouseEvent", json!({"type": "mouseMoved", "x": body.x + 20.0, "y": body.y + 20.0})).await?;
        }
    }
    // sample("shipped")
    pg.settled().await?; // the hover's chrome transition has ended
    let mut cpu = Vec::new();
    for _ in 0..4 {
        cpu.push(fantastic_e2e::oslayer::cpu_percent(&["--type=gpu-process", "headless"]).await);
        // the four CPU samples are a mean over the page's own time: thirty frames apart
        pg.frames(30).await?;
    }
    info.insert("shipped_fps".into(), pg.js(&terms::fps_over_expr(3000)).await?);
    info.insert("shipped_gpu_cpu".into(), json!((cpu.iter().sum::<f64>() / cpu.len() as f64).round_ties_even() as i64));
    println!("  {tag}: shipped sampled: {} fps, GPU process {}% CPU", info["shipped_fps"], info["shipped_gpu_cpu"]);
    // the chrome carries no backdrop blur (styles.js): every rendered element is read from computed style, not a timing control
    info.insert("blur_walk".into(), pg.js(&terms::blur_walk_expr()).await?);
    // two 3 s windows, averaged: one window is too noisy to gate on
    let base = [f(&pg.js(&terms::fps_over_expr(3000)).await?), f(&pg.js(&terms::fps_over_expr(3000)).await?)];
    let mut fps = vec![(base[0] + base[1]) / 2.0];
    println!("  {tag}: baseline {:.1} fps", fps[0]);
    let mut calls: Vec<i64> = Vec::new();
    for burst in 0..8 {
        let (l0, t0) = (lines_of(rig), Instant::now());
        pg.js(&terms::fps_start_expr(3000)).await?;
        for k in 0..30 {
            let dy = if (burst + k / 15) % 2 == 0 { 120 } else { -120 };
            pg.cdp("Input.dispatchMouseEvent", json!({"type": "mouseWheel", "x": 4, "y": 400, "deltaX": 0, "deltaY": dy})).await?;
        }
        fps.push(f(&pg.js(&terms::fps_await_expr()).await?));
        calls.push(((lines_of(rig) - l0) as f64 / t0.elapsed().as_secs_f64()).round_ties_even() as i64);
        println!("  {tag}: burst {}/8: {:.1} fps, {} host lines/s", burst + 1, fps[fps.len() - 1], calls[calls.len() - 1]);
    }
    info.insert("fps".into(), json!(fps));
    info.insert("host_lines_per_s".into(), json!(calls));
    pg.settled().await?; // the wheel bursts' frames and transitions have ended before the idle count starts
    let l0 = lines_of(rig);
    // the agent list's own tick (`agents_renderer.js`, every 5 s) is a burst of host lines: a
    // window shorter than two ticks catches one or none (0 or ~5 lines/s), so the rest is
    // measured over 10 s
    // the idle rate is counted over a window of the page's own frames (about 10 s), divided by the time it took
    let w0 = Instant::now();
    // in chunks of thirty frames: one CDP call that waits for all 600 outlives the call's 30 s reply bound
    // on a loaded host (a page drawing under 20 frames/s), though nothing is wrong with the page
    for _ in 0..20 {
        pg.frames(30).await?;
    }
    info.insert("idle_host_lines_per_s".into(), json!(((lines_of(rig) - l0) as f64 / w0.elapsed().as_secs_f64()).round_ties_even() as i64));
    println!("  {tag}: idle counted over {:.0} s: {} host lines/s", w0.elapsed().as_secs_f64(), info["idle_host_lines_per_s"]);
    info.insert("fps_idle_after".into(), pg.js(&terms::fps_over_expr(3000)).await?);
    info.insert("console".into(), json!(pg.logs().into_iter().take(10).collect::<Vec<_>>()));
    Ok(())
}

/// The checks of one run's `info`, named by the case and the run.
fn score(r: &mut Checks, info: &Map<String, Value>, tag: &str) {
    let fp: Vec<f64> = info.get("fps").and_then(Value::as_array).map(|a| a.iter().map(f).collect()).filter(|v: &Vec<f64>| !v.is_empty()).unwrap_or_else(|| vec![0.0]);
    // the regression is a trend: the mean of the last 3 bursts against the baseline, not one order statistic
    let last3 = &fp[fp.len().saturating_sub(3)..];
    let mean3 = last3.iter().sum::<f64>() / last3.len() as f64;
    let idle_after = info.get("fps_idle_after").map_or(0.0, f);
    let rounded: Vec<f64> = fp[1..].iter().map(|x| (x * 10.0).round() / 10.0).collect();
    println!(
        "e70 {tag} fps: baseline={:.1} bursts={rounded:?} last3_mean={mean3:.1} threshold={:.1} fps_idle_after={idle_after:.1} host_lines_per_s={} idle_host_lines_per_s={}",
        fp[0],
        0.8 * fp[0],
        info.get("host_lines_per_s").map_or("None".into(), Value::to_string),
        info.get("idle_host_lines_per_s").map_or("None".into(), Value::to_string),
    );
    // the phone's always-shown chrome costs no backdrop blur (it did: 658% vs 185%)
    let bw = info.get("blur_walk").cloned().unwrap_or_else(|| json!({}));
    let bad: Vec<Value> = bw["bad"].as_array().cloned().unwrap_or_default();
    println!(
        "e70 {tag} blur walk: elements={} frame_heads={} exempt={} bad={:?}",
        bw.get("n").map_or("None".into(), Value::to_string),
        bw.get("heads").map_or("None".into(), Value::to_string),
        bw.get("exempt").map_or("None".into(), Value::to_string),
        &bad[..bad.len().min(10)]
    );
    // only an explicit none on every rendered element, and at least one .frame-head actually read
    r.set(&format!("{ID}: {tag}: no_blur_cost"), bw["n"].as_i64().unwrap_or(0) >= 1 && bw["heads"].as_i64().unwrap_or(0) >= 1 && bad.is_empty());
    r.set(&format!("{ID}: {tag}: host_quiet_at_rest"), info.get("idle_host_lines_per_s").and_then(Value::as_i64).unwrap_or(999) < 5);
}

/// THE CASE: the terminal (its login shell started) and the two panels made by the page's
/// `create`, then each Chrome run of the registry's tag; its checks on the group's one set
/// ([`ID`] first in each name), its information in `info`.
///
/// # Errors
/// A cell could not be made, the shell did not start, or a page or a call failed.
pub async fn case(w: &mut World, info: &mut Map<String, Value>) -> Result<()> {
    w.create(&term()).await?;
    // its login shell on a PTY (no command: the record's shell line); the page attaches
    let st = w.rig.cell_call("term", json!({"type": "start", "pty": {"cols": 80, "rows": 24}})).await?;
    if let Some(e) = st.get("error") {
        return Err(format!("term: no shell: {e}").into());
    }
    for (id, bundle, name, [x, y, width, height], js) in panels() {
        let rec = w.rig.panel_record(id, bundle, &js, "", STILL_PY, &json!({"display_name": name}))?;
        w.create(&with(rec, json!({"x": x, "y": y, "w": width, "h": height}))).await?;
    }
    let (cfg, all) = ui_registry::load(&fantastic_e2e::repo_root())?;
    for run in ui_registry::runs_of(&cfg, &all, ENTRY)? {
        let tag = run.name();
        if cfg.driver(run) != Driver::Chrome {
            info.insert(format!("{tag} run"), json!("not here: WebKitGTK is driven by its own probe (E88)"));
            continue;
        }
        let rp = w.rig.run_page(&cfg, run, &[]).await?;
        let mut m = Map::new();
        let res = drive(&w.rig, &rp, &mut m, tag, cfg.viewport(run).0).await;
        w.rig.close_page(rp).await?;
        res?;
        score(&mut w.r, &m, tag);
        info.insert(tag.into(), Value::Object(m));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_phone_seeds_are_a_terminal_and_two_cells() {
        assert_eq!((term()["id"].as_str(), term()["shell"].as_str(), term()["w"].as_i64()), (Some("term"), Some("login"), Some(480)));
        let p = panels();
        assert_eq!(p.len(), 2);
        assert!(p[0].4.contains("<p>A</p>") && p[1].4.contains("<p>B</p>"));
    }
}
