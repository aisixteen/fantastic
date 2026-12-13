//! E90 tree_drag — drag from the file tree onto the canvas (#134, #135).
//!
//! Why whole product: real drags and modifier clicks in a real browser move rows from the file tree onto the canvas.
//!
//! Two host agents, each shown by a terminal cell that ticks. The tree lists both
//! as folders; a file and a folder sit in the project.
//!
//! a) the tree lists both agents; both cells draw;
//! b) both cells are hidden (the canvas's `web_call hide`): their frames go, the rows say so;
//! c) the two agent rows are marked (a click, then ⌘/Ctrl-click);
//! d) the marked rows are dragged onto the canvas (a DataTransfer: CDP drags are not
//!    reliable): both cells come back where the drop was, live (their ticks advance),
//!    and no cell is duplicated;
//! e) `src/one.txt` dragged in: a preview pinned to it shows it, and follows a
//!    change on disk;
//! f) the folder `docs` dragged in: a file tree rooted at it lists `docs/a.md` and
//!    nothing above `docs`;
//! g) the cells this probe made are removed; no page error is logged.
//!
//! The canvas's left column is the sidebar agent's own html view now (#608): it lists
//! agents and files, it is not a file tree to drag from, and its open state is not kept, so
//! the sidebar parts of this probe (zoomed-out place, drag from it, collapse kept across a
//! reload) are gone.
//!
//! Thin client: each terminal is ONE exec agent (the frame's id), placed
//! under the canvas with `meta` and started by the operator; the tree is a file_bridge
//! folder view drawn by its renderer in its frame body's shadow root. Hide and delete are
//! the canvas's own `web_call`s, as the page sends them; a drop is the page's canvas
//! `create` with `meta`. Whether a cell is hidden, drawn or gone is read as the page's semantic
//! state through the debug page hook (#922, so the rig builds a debug CLI); the rows' marks, the
//! ticks and the previews stay screen checks.

use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::page_hook::{self, PageState};
use fantastic_e2e::browser::rig::{with, Rig};
use fantastic_e2e::browser::term_probe::term_cell;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::tree::Tree;
use fantastic_e2e::ui::Ui;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use regex::Regex;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "tree_drag", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const TICKER: &str = r#"import sys, time
n = 0
while True:
    n += 1
    print(f"TICK {n}", flush=True)
    time.sleep(0.2)
"#;
const TREE: &str = "tree_e90";
const CELL_A: &str = "cell_e90a";
const CELL_B: &str = "cell_e90b";
const CANVAS: &str = "canvas_root";
/// The line a file view of the canvas holds on `files` (the canvas's own: read, list and watch).
const FILE_VERBS: [&str; 5] = ["list", "read", "watch_path", "unwatch_path", "watch"];

/// Ticking terminals: each ONE exec agent, the frame's id (no grant fields: the canvas reaches
/// its subtree), seeded with its place, its ticker started through the page (`start`).
/// Both are seeded before either starts: a seed restarts the host, which ends a running job.
async fn terminals(rig: &mut Rig, cells: &[(&str, i64, i64)]) -> Result<Vec<Value>> {
    let mut argvs = Vec::new();
    for (cid, x, y) in cells {
        let (rec, argv) = term_cell(cid, "ticker.py", [*x, *y, 420, 240]);
        rig.seed(CANVAS, &rec).await?;
        argvs.push((*cid, argv));
    }
    let mut started = Vec::new();
    for (cid, argv) in argvs {
        started.push(rig.start_term(cid, &argv).await?);
    }
    Ok(started)
}

/// The page's semantic state (#922: the debug page hook, so the rig builds a debug CLI).
async fn state(pg: &Page) -> Result<PageState> {
    page_hook::hooked(pg, 20.0).await?;
    page_hook::page_state(pg).await
}

/// The ids of the frames on the page.
async fn frame_ids(pg: &Page) -> Result<Vec<String>> {
    Ok(state(pg).await?.frames)
}

/// Whether the canvas's cells `ids` are all hidden with no frame (`hidden`), or all shown and drawn.
async fn cells_are(pg: &Page, ids: &[&str], hidden: bool) -> Result<bool> {
    let s = state(pg).await?;
    Ok(ids.iter().all(|id| s.cell(id).is_some_and(|c| c.hidden == hidden && c.drawn != hidden)))
}

/// What a terminal cell's screen holds (its buffer), joined on one line.
async fn term_text(pg: &Page, cid: &str) -> Result<String> {
    Ok(Ui::new(pg).terminal(cid).text(None).await?.unwrap_or_default().replace('\n', " "))
}

async fn last_tick(pg: &Page, cid: &str, tick: &Regex) -> Result<i64> {
    let text = term_text(pg, cid).await?;
    Ok(tick.captures_iter(&text).last().and_then(|m| m[1].parse().ok()).unwrap_or(0))
}

async fn frames(pg: &Page) -> Result<usize> {
    Ok(state(pg).await?.frames.len())
}

async fn run(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>, reveal_log: &mut Vec<Value>) -> Result<()> {
    let src = rig.proj.join("src");
    let tick = Regex::new(r"TICK (\d+)")?;
    let pg = rig.page(1400, 920, &[]).await?;
    let res: Result<()> = async {
        let ui = Ui::new(&pg);
        let tree = ui.tree(TREE);
        // the page opens in fit (#905); the drops land on the free canvas, which a person picks with the view switch
        ui.expect("the canvas", 30.0, || async { ui.canvas().present().await }).await?;
        ui.canvas().set_view_mode("spatial").await?;
        // the cells move to their own places when the view changes: the click lands once they are still
        pg.frames(30).await?;

        // a) the tree lists both agents; both cells draw
        // the tree cell is on screen before its first verb: a verb to a cell not yet mounted is refused
        // `not_mounted`, and the agent rows are asked for again until they are there
        r.set("a0 the tree cell is on screen", pg.until_fn(20.0, || async { ui.cell(TREE).present().await }).await?);
        // the agent rows are what the tree's canvas reflects of itself: listed under the agents group
        let mut revealed = true;
        for cell in [CELL_A, CELL_B] {
            let shown = pg.until_fn(10.0, || async { tree.agent_row(cell).present().await }).await?;
            reveal_log.push(json!({"agent": cell, "revealed": shown}));
            revealed = revealed && shown;
        }
        r.set("a1 the tree lists both agents", revealed);
        r.set(
            "a2 both cells draw their ticks",
            pg.until_fn(30.0, || async { Ok(last_tick(&pg, CELL_A, &tick).await? > 0 && last_tick(&pg, CELL_B, &tick).await? > 0) }).await?,
        );
        let start_frames = frames(&pg).await?;
        let start_ids = frame_ids(&pg).await?;
        info.insert("start_frames".into(), json!(start_frames));
        // b) both cells hidden: their frames go, the rows say so
        rig.web_call(CANVAS, CANVAS, json!({"type": "hide", "id": CELL_A})).await?;
        rig.web_call(CANVAS, CANVAS, json!({"type": "hide", "id": CELL_B})).await?;
        r.set("b1 the hidden cells' frames are gone", pg.until_fn(15.0, || cells_are(&pg, &[CELL_A, CELL_B], true)).await?);
        r.set(
            "b2 the rows are hidden",
            pg.until_fn(10.0, || async { Ok(Tree::has_flag(&tree.agent_row(CELL_A), "hidden").await? && Tree::has_flag(&tree.agent_row(CELL_B), "hidden").await?) }).await?,
        );
        // c) mark both: a click, then a ⌘/Ctrl-click
        Tree::click_row(&tree.agent_row(CELL_A), false).await?;
        Tree::click_row(&tree.agent_row(CELL_B), true).await?;
        r.set(
            "c1 both rows are marked",
            pg.until_fn(10.0, || async { Ok(Tree::has_flag(&tree.agent_row(CELL_A), "marked").await? && Tree::has_flag(&tree.agent_row(CELL_B), "marked").await?) }).await?,
        );
        // d) drag the marked rows onto the canvas, at a spot of their own (below the rows the probe clicks next)
        let dropped = json!(ui.drag_to_canvas(&tree.agent_row(CELL_A), 1000, 800).await?);
        r.set("d1 the drop carried the tree's payload", dropped == json!(true));
        info.insert("d_drop".into(), dropped);
        r.set("d2 both cells come back", pg.until_fn(20.0, || cells_are(&pg, &[CELL_A, CELL_B], false)).await?);
        let (t_a, t_b) = (last_tick(&pg, CELL_A, &tick).await?, last_tick(&pg, CELL_B, &tick).await?);
        let live = pg.until_fn(15.0, || async { Ok(last_tick(&pg, CELL_A, &tick).await? > t_a && last_tick(&pg, CELL_B, &tick).await? > t_b) }).await?;
        r.set("d3 both reattach live: their ticks advance", live);
        r.set("d4 nothing is duplicated", frames(&pg).await? == start_frames);
        // e) a file: a preview pinned to it, following its changes
        tree.toggle("src").await?;
        r.set("e1 src lists its file", pg.until_fn(15.0, || async { tree.lists("src/one.txt").await }).await?);
        ui.drag_to_canvas(&tree.row("src/one.txt"), 760, 60).await?;
        // the new preview: the one cell that shows `one` (the drop made it; nothing else shows it)
        r.set("e2 the preview shows the file", pg.until_fn(20.0, || async { Ok(ui.preview_showing("one").await?.is_some()) }).await?);
        let preview = ui.preview_showing("one").await?.unwrap_or_default();
        info.insert("e_preview".into(), json!(preview));
        std::fs::write(src.join("one.txt"), "two")?;
        r.set("e3 the preview follows a change on disk", pg.until_fn(15.0, || async { ui.tree(&preview).preview_has("two").await }).await?);
        // f) a folder: a file tree rooted at it
        ui.drag_to_canvas(&tree.row("docs"), 1080, 60).await?;
        r.set("f1 a file tree rooted at docs lists its file", pg.until_fn(20.0, || async { Ok(ui.tree_listing("docs/a.md", TREE).await?.is_some()) }).await?);
        let tree_root = ui.tree_listing("docs/a.md", TREE).await?.unwrap_or_default();
        info.insert("f_tree".into(), json!(tree_root));
        r.set("f2 it shows nothing above docs", !ui.tree(&tree_root).lists("src").await?);
        // g) the cells this probe made are removed; no page error
        // what the drops made: every frame the page did not start with
        let made: Vec<String> = frame_ids(&pg).await?.into_iter().filter(|id| !start_ids.contains(id)).collect();
        let mut gone: Vec<String> = vec![TREE.into(), CELL_A.into(), CELL_B.into()];
        gone.extend(made);
        for cid in gone {
            rig.web_call(CANVAS, CANVAS, json!({"type": "delete", "id": cid})).await?;
        }
        let gone = || async {
            let s = state(&pg).await?;
            Ok([TREE, CELL_A, CELL_B].iter().all(|id| s.cell(id).is_none() && !s.frames.iter().any(|f| f == id)))
        };
        r.set("g1 the cells are gone", pg.until_fn(15.0, gone).await?);
        let errors: Vec<String> = pg.logs().into_iter().filter(|x| !x.contains("WebGL")).take(8).collect();
        r.set("g2 no page errors", errors.is_empty());
        info.insert("page_errors".into(), json!(errors));
        Ok(())
    }
    .await;
    rig.close_page(pg).await?;
    res
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.page_hook = true;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    std::fs::create_dir_all(&rig.proj)?;
    std::fs::write(rig.proj.join("ticker.py"), TICKER)?;
    let (src, docs) = (rig.proj.join("src"), rig.proj.join("docs"));
    std::fs::create_dir_all(&src)?;
    std::fs::create_dir_all(&docs)?;
    std::fs::write(src.join("one.txt"), "one")?;
    std::fs::write(docs.join("a.md"), "# Title\n")?;
    // the tree: a file_bridge folder view over the project, its renderer the file tree
    let tree = json!({"id": TREE, "handler_module": "file_bridge.tools", "view": "folder", "bridge": "files", "path": ".", "display_name": "file tree",
        "can": {"files": {"call": FILE_VERBS}}});
    let mut r = Checks::new();
    let mut info = Map::new();
    let mut reveal_log: Vec<Value> = Vec::new();
    let res: Result<()> = async {
        // a seeded record: the operator's leg holds no line on `files` to hand the view
        rig.init(&[with(tree.clone(), json!({"x": 40, "y": 60, "w": 320, "h": 640}))], &[], false).await?;
        // the page sees only the canvas: the project's `files` agent is placed inside it
        rig.adopt(&["files"]).await?;
        let started = terminals(&mut rig, &[(CELL_A, 420, 60), (CELL_B, 420, 340)]).await?;
        info.insert("start_a".into(), started[0].clone());
        info.insert("start_b".into(), started[1].clone());
        run(&mut rig, &mut r, &mut info, &mut reveal_log).await
    }
    .await;
    rig.stop().await;
    res?;
    info.insert("reveal_log".into(), Value::Array(reveal_log));
    Ok(r.finish(&mut rig, info, 3000))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_two_terminals_and_the_tree_are_distinct_frames() {
        assert!(CELL_A != CELL_B && CELL_A != TREE);
    }

    #[test]
    fn the_last_tick_is_read_off_the_screen_text() {
        let re = Regex::new(r"TICK (\d+)").unwrap();
        let last = re.captures_iter("TICK 1 TICK 12 TICK 7").last().and_then(|m| m[1].parse::<i64>().ok());
        assert_eq!(last, Some(7));
    }
}
