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
//!
//! It runs once in each Chrome run its registry tag lists (#926), the checks named by the run:
//! wide draws the terminal as a frame; narrow (under the breakpoint) forces col, which draws it as
//! a column of the dock, and a reload re-attaches it the same way.
//!
//! The first case of the Terminal-A group it hosts (#925, `probe.rs`): its checks are named
//! `E79: <run>: <check>`.

use super::World;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::browser::term_probe::term_cell;
use fantastic_e2e::oslayer::read_lossy;
use fantastic_e2e::ui::{Terminal, Ui};
use fantastic_e2e::ui_registry::{self, Config, Driver, Run};
use fantastic_e2e::Result;
use regex::Regex;
use serde_json::{json, Map, Value};

/// The case id: the first word of its checks.
pub const ID: &str = "E79";
/// Its registry entry (#926): the runs it plays.
const ENTRY: &str = "E79_reload_repaint";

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

/// The program the group's launch writes into the project for this case.
#[must_use]
pub fn files() -> Vec<(&'static str, String)> {
    vec![("painter.py", PAINTER.to_string())]
}

/// The terminal's on-screen text, from xterm's own buffer ("" before it draws).
async fn term_text(term: &Terminal<'_>) -> Result<String> {
    Ok(term.text(None).await?.unwrap_or_default())
}

fn paints(text: &str) -> i64 {
    let re = Regex::new(r"PAINT-(\d+)").expect("regex");
    re.captures_iter(text).filter_map(|c| c[1].parse::<i64>().ok()).max().unwrap_or(0)
}

async fn drive(rig: &mut Rig, cfg: &Config, run: Run, r: &mut Vec<(String, bool)>, info: &mut Map<String, Value>) -> Result<()> {
    let tag = run.name();
    let pg = rig.run_page(cfg, run, &[]).await?;
    let ui = Ui::new(&pg);
    // narrow forces col: the terminal is a column of the dock, not a frame
    let term = if run == Run::Narrow { ui.column_terminal(CELL) } else { ui.terminal(CELL) };
    let painted = || async { Ok(paints(&term_text(&term).await?) > 0) };
    r.push((format!("{tag}: painted"), ui.until(20.0, painted).await?));
    pg.settled().await?; // the first fit's resizes are answered once the page has drawn and its transitions ended
    let before = paints(&term_text(&term).await?);
    info.insert(format!("{tag} before"), json!(before));
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
    info.insert(format!("{tag} reload_at"), json!(format!("{now:.3}")));
    pg.open(&rig.url).await?;
    r.push((format!("{tag}: reattached"), ui.until(20.0, painted).await?));
    // the repaint is the painter's next PAINT line past the count read before the reload (the guard bounds a stall)
    ui.until(20.0, || async { Ok(paints(&term_text(&term).await?) > before) }).await?;
    let text = term_text(&term).await?;
    let after = paints(&text);
    info.insert(format!("{tag} after"), json!(after));
    info.insert(format!("{tag} screen"), json!(text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(120).collect::<String>()));
    r.push((format!("{tag}: repainted"), after > before));
    info.insert(format!("{tag} page_errors"), json!(pg.logs().into_iter().filter(|e| e.contains("EXC")).take(3).collect::<Vec<_>>()));
    rig.close_page(pg).await
}


/// THE CASE (#925): its terminal made by the page's create (the group's reset deletes it), its
/// program started, then each Chrome run its registry entry lists.
///
/// # Errors
/// The create, the start or a page failed.
pub async fn case(w: &mut World) -> Result<()> {
    let mut r: Vec<(String, bool)> = Vec::new();
    let mut info: Map<String, Value> = Map::new();
    let mut ran: Vec<&'static str> = Vec::new();
    let res: Result<()> = async {
        // the exec agent the frame shows, placed with `meta`; its program started by the operator (the page attaches)
        let (cell, argv) = term_cell(CELL, "painter.py", [40, 40, 520, 320]);
        w.terminal(&cell).await?;
        info.insert("start".into(), w.rig.start_term(CELL, &argv).await?);
        let (cfg, all) = ui_registry::load(&fantastic_e2e::repo_root())?;
        for run in ui_registry::runs_of(&cfg, &all, ENTRY)? {
            if cfg.driver(run) != Driver::Chrome {
                info.insert(format!("{} run", run.name()), json!("not here: WebKitGTK is driven by its own probe (E88)"));
                continue;
            }
            drive(&mut w.rig, &cfg, run, &mut r, &mut info).await?;
            ran.push(run.name());
        }
        Ok(())
    }
    .await;
    let log = w.rig.proj.join("paints.log");
    let lines: Vec<String> = if log.is_file() { read_lossy(&log).lines().map(str::to_string).collect() } else { Vec::new() };
    info.insert("paints".into(), json!(lines));
    if res.is_ok() && r.iter().all(|(_, v)| *v) {
        let each: Vec<String> = ran.iter().map(|t| format!("{t}: paints {} → {}", info[&format!("{t} before")], info[&format!("{t} after")])).collect();
        info.insert("note".into(), json!(format!("{} across the reload", each.join(", "))));
    }
    w.fold(ID, r, info);
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_paint_counts() {
        assert_eq!(paints("PAINT-2 24x80 PAINT-11 x"), 11);
        assert_eq!(paints("nothing"), 0);
    }
}
