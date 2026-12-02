//! E127 export_cell_menu — the cell menu's "Export…" writes a blueprint folder (#268).
//!
//! A real host and a real page. The seeded team (`lead` > `mid` > `leaf`) sits under the
//! canvas: `lead` is a child of it, so its frame (id `lead`) shows the team; a second
//! frame (`cell_e127_page`) is a py_agent panel. The page's `prompt` is replaced (a
//! native dialog is not CDP friendly) and answers `out/menu`. Export is the canvas's own
//! `web_call export` (canvas spec §5), which the canvas sends on as `user export_subtree`.
//!
//! Open point: the thin client has no cell without a host agent (every frame is an
//! agent), so c) is kept as written and fails until the owner rules on it.
//!
//! a) a right-click (a CDP mouse event, button right) on the cell's head opens the
//!    menu: an "Export…" item is among its buttons;
//! b) a click on it asks the host `user export_subtree` (the host's own stream shows
//!    the call), the page toasts "exported 3 agents to out/menu", and `out/menu`
//!    holds the blueprint: nested, ports, no key / runtime field / row text;
//! c) the page-only cell's menu "Export…" toasts "has no host agent", asks the host
//!    nothing more and writes no folder;
//! d) a prompt answered with nothing writes nothing; no page error is logged.

use fantastic_e2e::browser::export_live::{check_folder, team_agents, OUTSIDE, TEAM};
use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::oslayer::read_lossy;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use regex::Regex;
use serde_json::{json, Map, Value};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "export_cell_menu", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// A panel program with no verbs of its own: the renderer is the point.
const IDLE: &str = "import fantastic_agent as fa\n\nfa.serve({})\n";

// the frame of `lead`, the team's top (a child of the canvas)
const CELL: &str = "lead";
const PAGE_ONLY: &str = "cell_e127_page";
const ITEM: &str = ".cell-menu button[data-intent=\"export\"]";
const TOASTS: &str = "[...document.querySelectorAll('.canvas-toast')].map(t=>t.textContent).join(' | ')";

fn frame(cid: &str) -> String {
    format!("document.querySelector('.agent-frame[data-id=\"{cid}\"]')")
}

/// How many times the host's stream shows `user call export_subtree`.
fn calls(rig: &Rig) -> usize {
    let re = Regex::new(r"^\[\d+\] user call export_subtree\b").expect("a valid pattern");
    read_lossy(&rig.log).lines().filter(|l| re.is_match(l)).count()
}

async fn right_click(pg: &Page, cid: &str) -> Result<()> {
    let Some(r) = pg.rect(&format!(".agent-frame[data-id=\"{cid}\"] .frame-head")).await? else {
        return Err(format!("no frame head for {cid}").into());
    };
    let (x, y) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
    pg.cdp("Input.dispatchMouseEvent", json!({"type": "mouseMoved", "x": x, "y": y})).await?;
    pg.cdp("Input.dispatchMouseEvent", json!({"type": "mousePressed", "x": x, "y": y, "button": "right", "clickCount": 1})).await?;
    pg.cdp("Input.dispatchMouseEvent", json!({"type": "mouseReleased", "x": x, "y": y, "button": "right", "clickCount": 1})).await?;
    Ok(())
}

/// A real mouse click (CDP) on the middle of `sel`.
async fn click_item(pg: &Page, sel: &str) -> Result<()> {
    let Some(b) = pg.rect(sel).await? else {
        return Ok(()); // nothing to click: the checks around it say so
    };
    let (x, y) = (b.x + b.w / 2.0, b.y + b.h / 2.0);
    pg.cdp("Input.dispatchMouseEvent", json!({"type": "mouseMoved", "x": x, "y": y})).await?;
    pg.mouse("mousePressed", x, y, 1, 0).await?;
    pg.mouse("mouseReleased", x, y, 1, 0).await
}

async fn drive(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let rp = rig.page(1400, 900, &[]).await?;
    let pg: &Page = &rp;
    let res: Result<()> = async {
        r.set("a0 both cells are on screen", pg.until(&format!("!!{} && !!{}", frame(CELL), frame(PAGE_ONLY)), 20.0).await?);
        // a native dialog is not CDP friendly: the page's prompt answers for the human
        pg.js("window.__answer = 'out/menu'; window.prompt = () => window.__answer; true").await?;
        right_click(pg, CELL).await?;
        r.set("a1 the right-click opens the menu with Export…", pg.until(&format!("document.querySelector('{ITEM}')?.textContent === 'Export…'"), 10.0).await?);
        let before = calls(rig);
        click_item(pg, ITEM).await?;
        r.set("b1 the page toasts the export", pg.until(&format!("({TOASTS}).includes('exported 3 agents to out/menu')"), 20.0).await?);
        r.set("b2 the host's stream shows user call export_subtree", calls(rig) == before + 1);
        for (k, v) in check_folder(&rig.proj.join("out").join("menu"), &rig.proj, &TEAM, OUTSIDE, None) {
            r.set(&format!("b3 folder: {k}"), v);
        }
        // c) a cell with no host agent
        pg.js("document.querySelectorAll('.canvas-toast').forEach(t=>t.remove()); true").await?;
        right_click(pg, PAGE_ONLY).await?;
        r.set("c1 its menu opens", pg.until(&format!("!!document.querySelector('{ITEM}')"), 10.0).await?);
        click_item(pg, ITEM).await?;
        r.set("c2 it toasts that it has no host agent", pg.until(&format!("({TOASTS}).includes('has no host agent')"), 10.0).await?);
        tokio::time::sleep(Duration::from_millis(500)).await;
        r.set("c3 the host was asked nothing more", calls(rig) == before + 1);
        // d) an empty answer writes nothing
        pg.js("window.__answer = ''; true").await?;
        right_click(pg, CELL).await?;
        pg.until(&format!("!!document.querySelector('{ITEM}')"), 10.0).await?;
        click_item(pg, ITEM).await?;
        tokio::time::sleep(Duration::from_millis(800)).await;
        r.set("d1 an empty answer asks the host nothing", calls(rig) == before + 1);
        let mut names: Vec<String> = std::fs::read_dir(rig.proj.join("out"))?.filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned())).collect();
        names.sort();
        r.set("d2 and the project holds only out/menu", names == ["menu"]);
        let errs: Vec<String> = pg.logs().into_iter().filter(|x| !x.contains("WebGL")).take(8).collect();
        r.set("d3 no page errors", errs.is_empty());
        info.insert("page_errors".into(), json!(errs));
        Ok(())
    }
    .await;
    rig.close_page(rp).await?;
    res
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    std::fs::create_dir_all(rig.proj.join("out"))?;
    let mut r = Checks::new();
    let mut info = Map::new();
    rig.init(&[], &team_agents(None, &json!({}), Some("newparent")), false).await?;
    rig.move_cell(CELL, 60, 60, 340, 240).await?;
    let panel = "export function mount(ctx) {\n  ctx.body.innerHTML = '<p>no host agent</p>';\n  return () => {};\n}\n";
    rig.panel(PAGE_ONLY, "e127_page", [460, 60, 340, 240], panel, "", IDLE, &json!({})).await?;
    let res = drive(&mut rig, &mut r, &mut info).await;
    rig.stop().await;
    res?;
    Ok(r.finish(&mut rig, info, 3000))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stream_count_reads_only_the_users_export_calls() {
        // the rig reads the repo from the harness, which a test (no `main`) sets itself
        let _ = fantastic_e2e::init(fantastic_e2e::Harness::base());
        let d = fantastic_e2e::oslayer::mkdtemp("e2e-unit-e127-").unwrap();
        std::fs::write(d.join("test.yaml"), "id: unit_e127\n").unwrap();
        let rig = Rig::new(&d, false).unwrap();
        std::fs::write(&rig.log, "[1] user call export_subtree {}\n[2] user call export_subtree_x\n[3] kernel call export_subtree\n[4] user call export_subtree\n").unwrap();
        assert_eq!(calls(&rig), 2);
        let _ = std::fs::remove_dir_all(rig.art.clone());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_frame_selector_names_the_cell() {
        assert!(frame("c").contains("[data-id=\"c\"]"));
        assert_eq!(TEAM.len(), 3);
    }
}
