//! E79 reload_repaint — a page reload re-attaches a terminal whose program is
//! full-screen (owner 2026-10-15: after a reload `claude` came back, `htop` and
//! `sudo mactop` stayed blank):
//!
//! Why whole product: a real page reload re-attaches a full-screen program in a real terminal, which repaints on SIGWINCH.
//!
//! a) a terminal cell runs PAINTER: alternate screen, and on SIGWINCH (polled on
//!    Windows, which has none) it reads the size and repaints `PAINT-<n>` ONLY if the
//!    size differs from its last paint — the way curses programs (htop) do;
//! b) the page reloads; the re-attach shrinks the PTY by a row and restores it;
//! c) PAINTER painted again (its counter rose) and its paint is on screen — two
//!    resizes landing before the program reads the size would leave it unchanged
//!    and nothing repainted.

use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::browser::term_probe::term_cell;
use fantastic_e2e::oslayer::read_lossy;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use regex::Regex;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "reload_repaint", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const PAINTER: &str = r#"import os, signal, sys, time
n, last, flag = 0, None, [True]
# A curses program hears SIGWINCH; a console without it (Windows) reads its size
# every tick — either way it repaints only on a CHANGED size.
winch = getattr(signal, "SIGWINCH", None)
if winch is not None:
    signal.signal(winch, lambda *a: flag.__setitem__(0, True))
sys.stdout.write("\x1b[?1049h")
while True:
    if flag[0] or winch is None:
        flag[0] = False
        size = os.get_terminal_size()
        if size != last:
            last, n = size, n + 1
            sys.stdout.write(f"\x1b[H\x1b[2JPAINT-{n} {size.lines}x{size.columns}")
            sys.stdout.flush()
            with open("paints.log", "a") as log:
                log.write(f"{time.time():.3f} {n} {size.lines}x{size.columns}\n")
    time.sleep(0.05)
"#;
const CELL: &str = "cell_paint";
// the terminal's ON-SCREEN text, from xterm's own buffer
const TERM_TEXT: &str = "(()=>{const f=document.querySelector('.agent-frame[data-id=\"%s\"] .frame-body'); const t=f&&f.xterm; if(!t) return ''; const b=t.buffer.active; let s=''; for(let i=0;i<b.length;i++){const l=b.getLine(i); if(l) s+=l.translateToString(true)+' ';} return s;})()";

fn term_text() -> String {
    TERM_TEXT.replace("%s", CELL)
}

fn paints(text: &str) -> i64 {
    let re = Regex::new(r"PAINT-(\d+)").expect("regex");
    re.captures_iter(text).filter_map(|c| c[1].parse::<i64>().ok()).max().unwrap_or(0)
}

async fn drive(rig: &mut Rig, r: &mut Vec<(&'static str, bool)>, info: &mut Map<String, Value>) -> Result<()> {
    let pg = rig.page(1400, 900, &[]).await?;
    let painted = format!("/PAINT-\\d+/.test({})", term_text());
    r.push(("painted", pg.until(&painted, 20.0).await?));
    pg.settled().await?; // the first fit's resizes are answered once the page has drawn and its transitions ended
    let before = paints(pg.js(&term_text()).await?.as_str().unwrap_or(""));
    info.insert("before".into(), json!(before));
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
    info.insert("reload_at".into(), json!(format!("{now:.3}")));
    pg.open(&rig.url).await?;
    r.push(("reattached", pg.until(&painted, 20.0).await?));
    // the repaint is the painter's next PAINT line past the count read before the reload (the guard bounds a stall)
    pg.until(&format!("Math.max(0, ...[...String({}).matchAll(/PAINT-(\\d+)/g)].map(m => +m[1])) > {before}", term_text()), 20.0).await?;
    let text = pg.js(&term_text()).await?.as_str().unwrap_or("").to_string();
    let after = paints(&text);
    info.insert("after".into(), json!(after));
    info.insert("screen".into(), json!(text.trim().chars().take(120).collect::<String>()));
    r.push(("repainted", after > before));
    info.insert("page_errors".into(), json!(pg.logs().into_iter().filter(|e| e.contains("EXC")).take(3).collect::<Vec<_>>()));
    rig.close_page(pg).await
}


async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    std::fs::create_dir_all(&rig.proj)?;
    std::fs::write(rig.proj.join("painter.py"), PAINTER)?;
    let mut r: Vec<(&'static str, bool)> = Vec::new();
    let mut info: Map<String, Value> = Map::new();
    let res: Result<()> = async {
        // the exec agent the frame shows, placed with `meta`; its program started by the operator (the page attaches)
        let (cell, argv) = term_cell(CELL, "painter.py", [40, 40, 520, 320]);
        rig.init(&[cell], &[], false).await?;
        info.insert("start".into(), rig.start_term(CELL, &argv).await?);
        drive(&mut rig, &mut r, &mut info).await
    }
    .await;
    rig.stop().await;
    res?;
    let log = rig.proj.join("paints.log");
    let lines: Vec<String> = if log.is_file() { read_lossy(&log).lines().map(str::to_string).collect() } else { Vec::new() };
    info.insert("paints".into(), json!(lines));
    let ok = !r.is_empty() && r.iter().all(|(_, v)| *v);
    rig.summary.insert("checks".into(), Value::Object(r.iter().map(|(k, v)| ((*k).to_string(), json!(v))).collect()));
    rig.summary.insert("info".into(), Value::Object(info.clone()));
    let note = if ok {
        format!("paints {} → {} across the reload", info["before"], info["after"])
    } else {
        format!("failed: {} · {}", r.iter().filter(|(_, v)| !*v).map(|(k, _)| *k).collect::<Vec<_>>().join(", "), Value::Object(info.clone()))
    };
    Ok(rig.finish(ok, &note))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_paint_counts() {
        assert_eq!(paints("PAINT-2 24x80 PAINT-11 x"), 11);
        assert_eq!(paints("nothing"), 0);
    }

    #[test]
    fn the_screen_read_names_the_cell() {
        assert!(term_text().contains("data-id=\"cell_paint\""));
    }
}
