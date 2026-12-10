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

use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::browser::term_probe::{raw_tty_py, screen_head, term_cell};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::oslayer::read_lossy;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "terminal_zoom_click", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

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
// the grid as the screen draws it: the screen element's box, its scale, the grid size
const GRID: &str = "(()=>{const f=document.querySelector('%s .frame-body'); const t=f&&f.xterm; const s=f&&f.shadowRoot?.querySelector('.xterm-screen'); if(!t||!s||!s.offsetWidth) return null; const r=s.getBoundingClientRect(); return {x:r.x,y:r.y,w:r.width,h:r.height,scale:r.width/s.offsetWidth,cols:t.cols,rows:t.rows};})()";
const READY: &str = "(()=>{const f=document.querySelector('%s .frame-body'); const t=f&&f.xterm; if(!t) return false; const l=t.buffer.active.getLine(0); return !!l && l.translateToString(true).includes('READY');})()";
// a point on the canvas background (no cell, no chrome under it), for the wheel
const BG: &str = "(()=>{for(const [x,y] of [[innerWidth-30,innerHeight-30],[30,innerHeight-30],[innerWidth/2,innerHeight-30],[innerWidth-30,innerHeight/2]]){ const e=document.elementFromPoint(x,y); if(e&&e.closest('#canvas')&&!e.closest('.agent-frame')) return [x,y];} return null;})()";

fn frame() -> String {
    format!(".agent-frame[data-id=\"{CELL}\"]")
}

fn grid() -> String {
    GRID.replace("%s", &frame())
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

async fn zoom_until(pg: &Page, delta: f64, ok: impl Fn(f64) -> bool, info: &mut Map<String, Value>) -> Result<Option<Value>> {
    let bg = pg.js(BG).await?;
    info.entry("bg").or_insert_with(|| bg.clone());
    let (Some(bx), Some(by)) = (bg.get(0).and_then(Value::as_f64), bg.get(1).and_then(Value::as_f64)) else {
        return Ok(None);
    };
    for _ in 0..40 {
        let gr = pg.js(&grid()).await?;
        if !gr.is_null() && ok(g(&gr, "scale")) {
            // the zoom's lerp at REST: the grid where two reads apart agree (a loaded runner is
            // still easing at a fixed 0.6 s, and a press there misses the moving grid)
            let mut last = Value::Null;
            let mut cur = gr;
            for _ in 0..50 {
                // the zoom's lerp runs on the page's frames: nine of them are its own clock
                pg.frames(9).await?;
                cur = pg.js(&grid()).await?;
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

async fn press(pg: &Page, log: &std::path::Path, name: &'static str, gr: Option<Value>, r: &mut Vec<(&'static str, bool)>, info: &mut Map<String, Value>) -> Result<()> {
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
    info.insert(name.into(), json!({"scale": (g(&gr, "scale") * 1000.0).round() / 1000.0, "at": [x.round_ties_even() as i64, y.round_ties_even() as i64], "got": got}));
    r.push((name, got == [format!("{} {}", COL as i64, ROW as i64)]));
    Ok(())
}

async fn drive(rig: &mut Rig, log: &std::path::Path, r: &mut Vec<(&'static str, bool)>, info: &mut Map<String, Value>) -> Result<()> {
    let pg = rig.page(1400, 900, &[]).await?;
    let ready = pg.until(&READY.replace("%s", &frame()), 20.0).await?;
    r.push(("ready", ready));
    if !ready {
        // what the terminal shows instead (the guest's traceback, a prompt)
        info.insert("screen".into(), pg.js(&screen_head(CELL, 12)).await?);
    }
    // the first fit's resizes answered: the page has settled
    pg.settled().await?;
    let g1 = pg.js(&grid()).await?;
    press(&pg, log, "zoom_1", (!g1.is_null()).then_some(g1), r, info).await?;
    let zin = zoom_until(&pg, -100.0, |s| s > 1.5, info).await?;
    press(&pg, log, "zoomed_in", zin, r, info).await?;
    let zout = zoom_until(&pg, 100.0, |s| s < 0.7, info).await?;
    press(&pg, log, "zoomed_out", zout, r, info).await?;
    info.insert("page_errors".into(), json!(pg.logs().into_iter().filter(|e| e.contains("EXC")).take(3).collect::<Vec<_>>()));
    rig.close_page(pg).await
}


async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    std::fs::create_dir_all(&rig.proj)?;
    std::fs::write(rig.proj.join("clicks.py"), format!("{}{CLICKS_BODY}", raw_tty_py()))?;
    let log = rig.proj.join("clicks.log");
    let mut r: Vec<(&'static str, bool)> = Vec::new();
    let mut info: Map<String, Value> = Map::new();
    let res: Result<()> = async {
        // the exec agent the frame shows, placed with `meta`; its program started by the operator (the page attaches)
        let (cell, argv) = term_cell(CELL, "clicks.py", [500, 300, 420, 300]);
        rig.init(&[cell], &[], false).await?;
        info.insert("start".into(), rig.start_term(CELL, &argv).await?);
        drive(&mut rig, &log, &mut r, &mut info).await
    }
    .await;
    rig.stop().await;
    res?;
    let ok = !r.is_empty() && r.iter().all(|(_, v)| *v);
    rig.summary.insert("checks".into(), Value::Object(r.iter().map(|(k, v)| ((*k).to_string(), json!(v))).collect()));
    rig.summary.insert("info".into(), Value::Object(info.clone()));
    let note = if ok {
        let scales: Vec<String> = ["zoom_1", "zoomed_in", "zoomed_out"].iter().map(|k| info[*k]["scale"].to_string()).collect();
        format!("a press lands on ({}, {}) at scale {}", COL as i64, ROW as i64, scales.join(", "))
    } else {
        format!("failed: {} · {}", r.iter().filter(|(_, v)| !*v).map(|(k, _)| *k).collect::<Vec<_>>().join(", "), Value::Object(info.clone()))
    };
    Ok(rig.finish(ok, &note))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_grid_read_names_the_cell() {
        assert!(grid().contains("cell_clicks"));
        assert!(!grid().contains('%'));
    }

    #[test]
    fn the_guest_reads_raw_mouse_reports() {
        assert!(CLICKS_BODY.contains("?1006h"));
        assert!(raw_tty_py().contains("setraw") || cfg!(windows));
    }
}
