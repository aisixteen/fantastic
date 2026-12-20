//! E80 terminal_zoom_click — a click in a terminal reaches the program as the
//! row and column under the pointer, whatever the canvas zoom (owner 2026-10-15:
//! in terminals the pointer did not point at the row; the canvas zooms with a CSS
//! `scale()` and xterm divided a scaled offset by its unscaled cell size):
//!
//! Why whole product: a real click at a CSS-scaled canvas reaches a real PTY program as the row and column under the pointer.
//!
//! a) a terminal cell runs CLICKS: alternate screen, SGR mouse reporting on, and
//!    every press it reads is logged as `<col> <row>` to `clicks.log`;
//! b) at zoom 1, zoomed in and zoomed out (the wheel on the background), the probe
//!    presses the centre of the grid cell (col 6, row 4) as the screen draws it;
//! c) each press reached CLICKS as `6 4`.
//!
//! It runs once in each Chrome run its registry tag lists (#926), the checks named by the run:
//! wide is the free canvas, zoomed by the wheel on its background; narrow (under the breakpoint)
//! forces col, which draws the terminal as a column of the dock over the whole pane, at scale 1:
//! the press at zoom 1 holds there, and the zoomed presses are noted as not applying.
//!
//! It runs as a case of E79's group (#925, `E79_reload_repaint/probe.rs`): its checks are named
//! `E80: <run>: <check>`.

use super::World;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::browser::term_probe::{raw_tty_py, term_cell};
use fantastic_e2e::ui::{term, Terminal, Ui};
use fantastic_e2e::ui_registry::{self, Config, Driver, Run};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::oslayer::read_lossy;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

/// The case id: the first word of its checks.
pub const ID: &str = "E80";
/// Its registry entry (#926): the runs it plays.
const ENTRY: &str = "E80_terminal_zoom_click";

const CLICKS_BODY: &str = r#"import os, re, sys
sys.stdout.write("\x1b[?1049h\x1b[?1000h\x1b[?1006h\x1b[HREADY")
sys.stdout.flush()
buf = b""
while True:
    buf += os.read(0, 1024)
    for m in re.finditer(rb"\x1b\[<(\d+);(\d+);(\d+)M", buf):
        with open("clicks.log", "a") as log:
            log.write(f"{int(m[2])} {int(m[3])}\n")
    buf = buf[buf.rfind(b"M") + 1:] if b"M" in buf else buf
"#;
const CELL: &str = "cell_clicks";
const COL: f64 = 6.0;
const ROW: f64 = 4.0;

/// The program the group's launch writes into the project for this case.
#[must_use]
pub fn files() -> Vec<(&'static str, String)> {
    vec![("clicks.py", format!("{}{CLICKS_BODY}", raw_tty_py()))]
}

fn clicks(log: &std::path::Path) -> Vec<String> {
    if log.is_file() {
        read_lossy(log).lines().map(str::to_string).collect()
    } else {
        Vec::new()
    }
}

fn g(v: &Value, k: &str) -> f64 {
    v[k].as_f64().unwrap_or(0.0)
}

async fn zoom_until(pg: &Page, cell: &str, delta: f64, ok: impl Fn(f64) -> bool, info: &mut Map<String, Value>) -> Result<Option<Value>> {
    let bg = pg.js(&term::background_point_expr()).await?;
    info.entry("bg").or_insert_with(|| bg.clone());
    let (Some(bx), Some(by)) = (bg.get(0).and_then(Value::as_f64), bg.get(1).and_then(Value::as_f64)) else {
        return Ok(None);
    };
    for _ in 0..40 {
        let gr = grid(pg, cell).await?;
        if !gr.is_null() && ok(g(&gr, "scale")) {
            // the zoom's lerp at REST: the grid where two reads apart agree (a loaded runner is
            // still easing at a fixed 0.6 s, and a press there misses the moving grid)
            let mut last = Value::Null;
            let mut cur = gr;
            for _ in 0..50 {
                // the zoom's lerp runs on the page's frames: nine of them are its own clock
                pg.frames(9).await?;
                cur = grid(pg, cell).await?;
                if cur == last {
                    break;
                }
                last = cur.clone();
            }
            return Ok(Some(cur));
        }
        pg.cdp("Input.dispatchMouseEvent", json!({"type": "mouseWheel", "x": bx, "y": by, "deltaX": 0, "deltaY": delta})).await?;
        pg.frames(9).await?;
    }
    Ok(None)
}

async fn grid(pg: &Page, cell: &str) -> Result<Value> {
    Ok(Ui::new(pg).terminal(cell).grid().await?.unwrap_or(Value::Null))
}

async fn press(pg: &Page, log: &std::path::Path, name: String, gr: Option<Value>, r: &mut Vec<(String, bool)>, info: &mut Map<String, Value>) -> Result<()> {
    let Some(gr) = gr else {
        r.push((name, false));
        return Ok(());
    };
    let (cw, ch) = (g(&gr, "w") / g(&gr, "cols"), g(&gr, "h") / g(&gr, "rows"));
    let (x, y) = (g(&gr, "x") + (COL - 0.5) * cw, g(&gr, "y") + (ROW - 0.5) * ch);
    let before = clicks(log).len();
    pg.mouse("mousePressed", x, y, 1, 0).await?;
    pg.mouse("mouseReleased", x, y, 1, 0).await?;
    // the program writes the click to its file: the file system's own events end the wait
    fantastic_e2e::fswatch::until(log, || clicks(log).len() > before, 3.0).await;
    let got: Vec<String> = clicks(log).into_iter().skip(before).take(1).collect();
    info.insert(name.clone(), json!({"scale": (g(&gr, "scale") * 1000.0).round() / 1000.0, "at": [x.round_ties_even() as i64, y.round_ties_even() as i64], "got": got}));
    r.push((name, got == [format!("{} {}", COL as i64, ROW as i64)]));
    Ok(())
}

async fn drive(rig: &mut Rig, log: &std::path::Path, cfg: &Config, run: Run, r: &mut Vec<(String, bool)>, info: &mut Map<String, Value>) -> Result<()> {
    let tag = run.name();
    let pg = rig.run_page(cfg, run, &[]).await?;
    let ui = Ui::new(&pg);
    // narrow forces col: the terminal is a column of the dock, not a frame
    let narrow = run == Run::Narrow;
    let term: Terminal<'_> = if narrow { ui.column_terminal(CELL) } else { ui.terminal(CELL) };
    let ready = ui.until(20.0, || async { Ok(term.text(None).await?.is_some_and(|t| t.contains("READY"))) }).await?;
    r.push((format!("{tag}: ready"), ready));
    if !ready {
        // what the terminal shows instead (the guest's traceback, a prompt)
        info.insert(format!("{tag} screen"), json!(term.text(Some(12)).await?));
    }
    // the first fit's resizes answered: the page has settled
    pg.settled().await?;
    let g1 = term.grid().await?;
    press(&pg, log, format!("{tag}: zoom_1"), g1, r, info).await?;
    if narrow {
        // col draws the dock over the whole pane at scale 1: no background to turn the wheel on, no zoom
        let why = json!("not here: col draws the terminal as a dock column over the whole pane, at scale 1; there is no canvas background to zoom on");
        info.insert(format!("{tag}: zoomed_in"), why.clone());
        info.insert(format!("{tag}: zoomed_out"), why);
    } else {
        let zin = zoom_until(&pg, CELL, -100.0, |s| s > 1.5, info).await?;
        press(&pg, log, format!("{tag}: zoomed_in"), zin, r, info).await?;
        let zout = zoom_until(&pg, CELL, 100.0, |s| s < 0.7, info).await?;
        press(&pg, log, format!("{tag}: zoomed_out"), zout, r, info).await?;
    }
    info.insert(format!("{tag} page_errors"), json!(pg.logs().into_iter().filter(|e| e.contains("EXC")).take(3).collect::<Vec<_>>()));
    rig.close_page(pg).await
}


/// THE CASE (#925): its terminal made by the page's create (the group's reset deletes it), its
/// program started, then each Chrome run its registry entry lists. The canvas zoom is the page's
/// own (a fresh page starts at 1): each run's page is closed at its end.
///
/// # Errors
/// The create, the start or a page failed.
pub async fn case(w: &mut World) -> Result<()> {
    let log = w.rig.proj.join("clicks.log");
    let mut r: Vec<(String, bool)> = Vec::new();
    let mut info: Map<String, Value> = Map::new();
    let res: Result<()> = async {
        // the exec agent the frame shows, placed with `meta`; its program started by the operator (the page attaches)
        let (cell, argv) = term_cell(CELL, "clicks.py", [500, 300, 420, 300]);
        w.terminal(&cell).await?;
        info.insert("start".into(), w.rig.start_term(CELL, &argv).await?);
        let (cfg, all) = ui_registry::load(&fantastic_e2e::repo_root())?;
        for run in ui_registry::runs_of(&cfg, &all, ENTRY)? {
            if cfg.driver(run) != Driver::Chrome {
                info.insert(format!("{} run", run.name()), json!("not here: WebKitGTK is driven by its own probe (E88)"));
                continue;
            }
            drive(&mut w.rig, &log, &cfg, run, &mut r, &mut info).await?;
        }
        Ok(())
    }
    .await;
    if res.is_ok() && r.iter().all(|(_, v)| *v) {
        // the presses made, in order: their run and the scale each landed at
        let scales: Vec<String> = r.iter().filter_map(|(k, _)| info.get(k).map(|v| format!("{k} {}", v["scale"]))).collect();
        info.insert("note".into(), json!(format!("a press lands on ({}, {}): {}", COL as i64, ROW as i64, scales.join(", "))));
    }
    w.fold(ID, r, info);
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_guest_reads_raw_mouse_reports() {
        assert!(CLICKS_BODY.contains("?1006h"));
        assert!(raw_tty_py().contains("setraw") || cfg!(windows));
    }
}
