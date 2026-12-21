//! E90 tree_drag — drag from the file tree onto the canvas (#134, #135).
//! It runs as a case of E158's group (#925, `E158_sidebar_render/probe.rs`): one host for the
//! group, its tree and terminals made by the page's `create` in each run.
//!
//! Why whole product: real drags and modifier clicks in a real browser move rows from the file tree onto the canvas.
//!
//! Two host agents, each shown by a terminal cell that ticks. The tree lists both
//! as folders; a file and a folder sit in the project.
//!
//! a) the tree lists both agents; both cells draw;
//! b) both cells are hidden (the canvas's `hide`): their frames go, the rows say so;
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
//! Thin client: each terminal is ONE exec agent (the frame's id), made
//! under the canvas by the page's `create` with `meta` and started through the page; the tree is a file_bridge
//! folder view drawn by its renderer in its frame body's shadow root. Hide and delete are
//! the canvas's own verbs, as the page sends them; a drop is the page's canvas
//! `create` with `meta`. Whether a cell is hidden, drawn or gone is read as the page's semantic
//! state through the debug page hook (#922, so the rig builds a debug CLI); the rows' marks, the
//! ticks and the previews stay screen checks.
//!
//! It runs once in each Chrome run its registry tag lists (#926), each run with its own tree and
//! terminals (made for it, deleted at its g), and the check names carry the run. `wide`
//! (1400 x 900) picks spatial with the view switch and draws each cell as a frame. `narrow`
//! (390 x 844) forces col and offers no view switch (`canvas_state.js` `switchOf`): each cell is a
//! column of one dock, so the tree, the terminals, the preview and the new tree are read in their
//! columns; a hidden cell has no column, a shown one has its column again, and a drop on the
//! canvas lands the rows as cells (two agents or a file are no single agent a column could take,
//! `dock_vm.js` `dropped`), each a column.

use super::{On, Pre};
use fantastic_e2e::browser::page_hook::{self, PageState};
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::{with, Rig};
use fantastic_e2e::browser::term_probe::term_cell;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::ui::tree::Tree;
use fantastic_e2e::ui::{Part, Ui, Q};
use fantastic_e2e::ui_registry::{self, Driver, Run};
use fantastic_e2e::Result;
use regex::Regex;
use serde_json::{json, Map, Value};

/// Its registry entry (#926): the runs it is in.
const TEST: &str = "E90_tree_drag";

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
const FILE_VERBS: [&str; 6] = ["list", "read", "watch_path", "unwatch_path", "watch", "read_stream"];

/// A run's tree and two terminals: [`TREE`], [`CELL_A`], [`CELL_B`] in wide, suffixed by the run's name in the others.
fn ids_of(run: Run) -> [String; 3] {
    let tail = if run == Run::Wide { String::new() } else { format!("_{}", run.name()) };
    [TREE, CELL_A, CELL_B].map(|c| format!("{c}{tail}"))
}

/// The tree: a file_bridge folder view over the project, its renderer the file tree, at its place.
fn tree_record(id: &str) -> Value {
    let rec = json!({"id": id, "handler_module": "file_bridge.tools", "view": "folder", "bridge": "files", "path": ".", "display_name": "file tree",
        "can": {"files": {"call": FILE_VERBS}}});
    with(rec, json!({"x": 40, "y": 60, "w": 320, "h": 640}))
}

/// Ticking terminals: each ONE exec agent, the frame's id (no grant fields: the canvas reaches
/// its subtree), made by the page's `create` at its place (kept in `made` for the reset), its
/// ticker started through the page (`start`) once both are made.
async fn terminals(rig: &Rig, made: &mut Vec<(String, String, String)>, cells: &[(&str, i64, i64)]) -> Result<Vec<Value>> {
    let mut argvs = Vec::new();
    for (cid, x, y) in cells {
        let (rec, argv) = term_cell(cid, "ticker.py", [*x, *y, 420, 240]);
        made.push(reset::create(rig, CANVAS, &rec).await?);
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

/// The column view's [`cells_are`]: the cells `ids` all hidden with no column (`hidden`), or all
/// shown, each a column (the column view draws no frame).
async fn columns_are(pg: &Page, ids: &[&str], hidden: bool) -> Result<bool> {
    let s = state(pg).await?;
    let cols = Ui::new(pg).leaves().await?;
    Ok(ids.iter().all(|id| s.cell(id).is_some_and(|c| c.hidden == hidden && !c.drawn) && cols.iter().any(|l| l == id) != hidden))
}

/// What a terminal's screen holds (its buffer), joined on one line: in its frame, or (`col`) in its column.
async fn term_text(pg: &Page, cid: &str, col: bool) -> Result<String> {
    let ui = Ui::new(pg);
    let term = if col { ui.column_terminal(cid) } else { ui.terminal(cid) };
    Ok(term.text(None).await?.unwrap_or_default().replace('\n', " "))
}

async fn last_tick(pg: &Page, cid: &str, tick: &Regex, col: bool) -> Result<i64> {
    let text = term_text(pg, cid, col).await?;
    Ok(tick.captures_iter(&text).last().and_then(|m| m[1].parse().ok()).unwrap_or(0))
}

async fn frames(pg: &Page) -> Result<usize> {
    Ok(state(pg).await?.frames.len())
}

/// The column of cell `col`'s part `part` (a part of the view its column draws).
fn in_column<'p>(ui: &Ui<'p>, col: &str, part: &str) -> Part<'p> {
    ui.at(&[Q::of(col, "leaf"), Q::part(part)])
}

/// The row of agent `id` in the tree drawn in column `col`.
fn agent_row_in<'p>(ui: &Ui<'p>, col: &str, id: &str) -> Part<'p> {
    ui.at(&[Q::of(col, "leaf"), Q::agent(id)])
}

/// The column (other than `except`) whose view shows the part `part` holding `text` (any text: `""`), if one does.
async fn column_with(ui: &Ui<'_>, part: &str, text: &str, except: &str) -> Result<Option<String>> {
    for c in ui.leaves().await? {
        if c != except && in_column(ui, &c, part).text().await?.is_some_and(|t| t.contains(text)) {
            return Ok(Some(c));
        }
    }
    Ok(None)
}

async fn wide(rig: &mut Rig, pg: &Page, r: &mut Pre<'_>, info: &mut Map<String, Value>, reveal_log: &mut Vec<Value>, ids: &[String; 3]) -> Result<()> {
    let tag = Run::Wide.name();
    let [tree_id, cell_a, cell_b] = ids;
    let (tree_id, cell_a, cell_b) = (tree_id.as_str(), cell_a.as_str(), cell_b.as_str());
    let pair = [cell_a, cell_b];
    let src = rig.proj.join("src");
    let tick = Regex::new(r"TICK (\d+)")?;
    let ui = Ui::new(pg);
    let tree = ui.tree(tree_id);
    // the page opens in fit (#905); the drops land on the free canvas, which a person picks with the view switch
    ui.expect("the canvas", 30.0, || async { ui.canvas().present().await }).await?;
    ui.canvas().set_view_mode("spatial").await?;
    // the cells move to their own places when the view changes: the click lands once they are still
    pg.frames(30).await?;

    // a) the tree lists both agents; both cells draw
    // the tree cell is on screen before its first verb: a verb to a cell not yet mounted is refused
    // `not_mounted`, and the agent rows are asked for again until they are there
    r.set(&format!("{tag}: a0 the tree cell is on screen"), pg.until_fn(20.0, || async { ui.cell(tree_id).present().await }).await?);
    // the agent rows are what the tree's canvas reflects of itself: listed under the agents group
    let mut revealed = true;
    for cell in [cell_a, cell_b] {
        let shown = pg.until_fn(10.0, || async { tree.agent_row(cell).present().await }).await?;
        reveal_log.push(json!({"run": tag, "agent": cell, "revealed": shown}));
        revealed = revealed && shown;
    }
    r.set(&format!("{tag}: a1 the tree lists both agents"), revealed);
    r.set(
        &format!("{tag}: a2 both cells draw their ticks"),
        pg.until_fn(30.0, || async { Ok(last_tick(pg, cell_a, &tick, false).await? > 0 && last_tick(pg, cell_b, &tick, false).await? > 0) }).await?,
    );
    let start_frames = frames(pg).await?;
    let start_ids = frame_ids(pg).await?;
    info.insert(format!("{tag} start_frames"), json!(start_frames));
    // b) both cells hidden: their frames go, the rows say so
    rig.page_call(CANVAS, CANVAS, json!({"type": "hide", "id": cell_a})).await?;
    rig.page_call(CANVAS, CANVAS, json!({"type": "hide", "id": cell_b})).await?;
    r.set(&format!("{tag}: b1 the hidden cells' frames are gone"), pg.until_fn(15.0, || cells_are(pg, &pair, true)).await?);
    r.set(
        &format!("{tag}: b2 the rows are hidden"),
        pg.until_fn(10.0, || async { Ok(Tree::has_flag(&tree.agent_row(cell_a), "hidden").await? && Tree::has_flag(&tree.agent_row(cell_b), "hidden").await?) }).await?,
    );
    // c) mark both: a click, then a ⌘/Ctrl-click
    Tree::click_row(&tree.agent_row(cell_a), false).await?;
    Tree::click_row(&tree.agent_row(cell_b), true).await?;
    r.set(
        &format!("{tag}: c1 both rows are marked"),
        pg.until_fn(10.0, || async { Ok(Tree::has_flag(&tree.agent_row(cell_a), "marked").await? && Tree::has_flag(&tree.agent_row(cell_b), "marked").await?) }).await?,
    );
    // d) drag the marked rows onto the canvas, at a spot of their own (below the rows the probe clicks next)
    let dropped = json!(ui.drag_to_canvas(&tree.agent_row(cell_a), 1000, 800).await?);
    r.set(&format!("{tag}: d1 the drop carried the tree's payload"), dropped == json!(true));
    info.insert(format!("{tag} d_drop"), dropped);
    r.set(&format!("{tag}: d2 both cells come back"), pg.until_fn(20.0, || cells_are(pg, &pair, false)).await?);
    let (t_a, t_b) = (last_tick(pg, cell_a, &tick, false).await?, last_tick(pg, cell_b, &tick, false).await?);
    let live = pg.until_fn(15.0, || async { Ok(last_tick(pg, cell_a, &tick, false).await? > t_a && last_tick(pg, cell_b, &tick, false).await? > t_b) }).await?;
    r.set(&format!("{tag}: d3 both reattach live: their ticks advance"), live);
    r.set(&format!("{tag}: d4 nothing is duplicated"), frames(pg).await? == start_frames);
    // e) a file: a preview pinned to it, following its changes
    tree.toggle("src").await?;
    r.set(&format!("{tag}: e1 src lists its file"), pg.until_fn(15.0, || async { tree.lists("src/one.txt").await }).await?);
    ui.drag_to_canvas(&tree.row("src/one.txt"), 760, 60).await?;
    // the new preview: the one cell that shows `one` (the drop made it; nothing else shows it)
    r.set(&format!("{tag}: e2 the preview shows the file"), pg.until_fn(20.0, || async { Ok(ui.preview_showing("one").await?.is_some()) }).await?);
    let preview = ui.preview_showing("one").await?.unwrap_or_default();
    info.insert(format!("{tag} e_preview"), json!(preview));
    std::fs::write(src.join("one.txt"), "two")?;
    r.set(&format!("{tag}: e3 the preview follows a change on disk"), pg.until_fn(15.0, || async { ui.tree(&preview).preview_has("two").await }).await?);
    // f) a folder: a file tree rooted at it
    ui.drag_to_canvas(&tree.row("docs"), 1080, 60).await?;
    r.set(&format!("{tag}: f1 a file tree rooted at docs lists its file"), pg.until_fn(20.0, || async { Ok(ui.tree_listing("docs/a.md", tree_id).await?.is_some()) }).await?);
    let tree_root = ui.tree_listing("docs/a.md", tree_id).await?.unwrap_or_default();
    info.insert(format!("{tag} f_tree"), json!(tree_root));
    r.set(&format!("{tag}: f2 it shows nothing above docs"), !ui.tree(&tree_root).lists("src").await?);
    // g) the cells this probe made are removed; no page error
    // what the drops made: every frame the page did not start with
    let made: Vec<String> = frame_ids(pg).await?.into_iter().filter(|id| !start_ids.contains(id)).collect();
    let mut gone: Vec<String> = ids.to_vec();
    gone.extend(made);
    for cid in gone {
        rig.page_call(CANVAS, CANVAS, json!({"type": "delete", "id": cid})).await?;
    }
    let gone = || async {
        let s = state(pg).await?;
        Ok([tree_id, cell_a, cell_b].iter().all(|id| s.cell(id).is_none() && !s.frames.iter().any(|f| f == id)))
    };
    r.set(&format!("{tag}: g1 the cells are gone"), pg.until_fn(15.0, gone).await?);
    Ok(())
}

async fn narrow(rig: &mut Rig, pg: &Page, r: &mut Pre<'_>, info: &mut Map<String, Value>, reveal_log: &mut Vec<Value>, ids: &[String; 3]) -> Result<()> {
    let tag = Run::Narrow.name();
    let [tree_id, cell_a, cell_b] = ids;
    let (tree_id, cell_a, cell_b) = (tree_id.as_str(), cell_a.as_str(), cell_b.as_str());
    let pair = [cell_a, cell_b];
    let src = rig.proj.join("src");
    let tick = Regex::new(r"TICK (\d+)")?;
    let ui = Ui::new(pg);
    // a drop on the canvas, anywhere on the page: the column view has no place to land at
    let (dx, dy) = (200, 600);
    ui.expect("the canvas", 30.0, || async { ui.canvas().present().await }).await?;
    info.insert(format!("{tag} view switch"), json!("not here: no view switch under 768 px (canvas_state.js switchOf), col is forced"));

    // a) the tree lists both agents; both cells draw, each a column
    r.set(&format!("{tag}: a0 the tree cell is on screen (its column)"), pg.until_fn(20.0, || async { ui.leaf(tree_id).present().await }).await?);
    let mut revealed = true;
    for cell in [cell_a, cell_b] {
        let shown = pg.until_fn(10.0, || async { agent_row_in(&ui, tree_id, cell).present().await }).await?;
        reveal_log.push(json!({"run": tag, "agent": cell, "revealed": shown}));
        revealed = revealed && shown;
    }
    r.set(&format!("{tag}: a1 the tree lists both agents"), revealed);
    r.set(
        &format!("{tag}: a2 both cells draw their ticks (in their columns)"),
        pg.until_fn(30.0, || async { Ok(last_tick(pg, cell_a, &tick, true).await? > 0 && last_tick(pg, cell_b, &tick, true).await? > 0) }).await?,
    );
    let start_cols = ui.leaves().await?;
    info.insert(format!("{tag} start_columns"), json!(start_cols));
    // b) both cells hidden: their columns go, the rows say so
    rig.page_call(CANVAS, CANVAS, json!({"type": "hide", "id": cell_a})).await?;
    rig.page_call(CANVAS, CANVAS, json!({"type": "hide", "id": cell_b})).await?;
    r.set(&format!("{tag}: b1 the hidden cells' frames are gone (their columns)"), pg.until_fn(15.0, || columns_are(pg, &pair, true)).await?);
    let (row_a, row_b) = (agent_row_in(&ui, tree_id, cell_a), agent_row_in(&ui, tree_id, cell_b));
    r.set(
        &format!("{tag}: b2 the rows are hidden"),
        pg.until_fn(10.0, || async { Ok(Tree::has_flag(&row_a, "hidden").await? && Tree::has_flag(&row_b, "hidden").await?) }).await?,
    );
    // c) mark both: a click, then a ⌘/Ctrl-click
    Tree::click_row(&row_a, false).await?;
    Tree::click_row(&row_b, true).await?;
    r.set(
        &format!("{tag}: c1 both rows are marked"),
        pg.until_fn(10.0, || async { Ok(Tree::has_flag(&row_a, "marked").await? && Tree::has_flag(&row_b, "marked").await?) }).await?,
    );
    // d) the marked rows dragged onto the canvas: both cells come back, each a column again
    let dropped = json!(ui.drag_to_canvas(&row_a, dx, dy).await?);
    r.set(&format!("{tag}: d1 the drop carried the tree's payload"), dropped == json!(true));
    info.insert(format!("{tag} d_drop"), dropped);
    r.set(&format!("{tag}: d2 both cells come back (their columns)"), pg.until_fn(20.0, || columns_are(pg, &pair, false)).await?);
    let (t_a, t_b) = (last_tick(pg, cell_a, &tick, true).await?, last_tick(pg, cell_b, &tick, true).await?);
    let live = pg.until_fn(15.0, || async { Ok(last_tick(pg, cell_a, &tick, true).await? > t_a && last_tick(pg, cell_b, &tick, true).await? > t_b) }).await?;
    r.set(&format!("{tag}: d3 both reattach live: their ticks advance"), live);
    r.set(&format!("{tag}: d4 nothing is duplicated (the columns)"), ui.leaves().await?.len() == start_cols.len());
    // e) a file: a preview pinned to it, following its changes
    ui.at(&[Q::of(tree_id, "leaf"), Q::part("tree-row:src"), Q::part("tree-twisty")]).click().await?;
    r.set(&format!("{tag}: e1 src lists its file"), pg.until_fn(15.0, || async { in_column(&ui, tree_id, "tree-row:src/one.txt").present().await }).await?);
    ui.drag_to_canvas(&in_column(&ui, tree_id, "tree-row:src/one.txt"), dx, dy).await?;
    // the new preview: the one column that shows `one` (the drop made it; nothing else shows it)
    r.set(&format!("{tag}: e2 the preview shows the file"), pg.until_fn(20.0, || async { Ok(column_with(&ui, "preview-code", "one", tree_id).await?.is_some()) }).await?);
    let preview = column_with(&ui, "preview-code", "one", tree_id).await?.unwrap_or_default();
    info.insert(format!("{tag} e_preview"), json!(preview));
    std::fs::write(src.join("one.txt"), "two")?;
    r.set(
        &format!("{tag}: e3 the preview follows a change on disk"),
        pg.until_fn(15.0, || async { Ok(in_column(&ui, &preview, "preview-code").text().await?.is_some_and(|t| t.contains("two"))) }).await?,
    );
    // f) a folder: a file tree rooted at it
    ui.drag_to_canvas(&in_column(&ui, tree_id, "tree-row:docs"), dx, dy).await?;
    r.set(
        &format!("{tag}: f1 a file tree rooted at docs lists its file"),
        pg.until_fn(20.0, || async { Ok(column_with(&ui, "tree-row:docs/a.md", "", tree_id).await?.is_some()) }).await?,
    );
    let tree_root = column_with(&ui, "tree-row:docs/a.md", "", tree_id).await?.unwrap_or_default();
    info.insert(format!("{tag} f_tree"), json!(tree_root));
    r.set(&format!("{tag}: f2 it shows nothing above docs"), !in_column(&ui, &tree_root, "tree-row:src").present().await?);
    // g) the cells this probe made are removed; no page error
    // what the drops made: every column the page did not start with
    let made: Vec<String> = ui.leaves().await?.into_iter().filter(|id| !start_cols.contains(id)).collect();
    let mut gone: Vec<String> = ids.to_vec();
    gone.extend(made);
    for cid in gone {
        rig.page_call(CANVAS, CANVAS, json!({"type": "delete", "id": cid})).await?;
    }
    let gone = || async {
        let s = state(pg).await?;
        let cols = Ui::new(pg).leaves().await?;
        Ok([tree_id, cell_a, cell_b].iter().all(|id| s.cell(id).is_none() && !cols.iter().any(|c| c == id)))
    };
    r.set(&format!("{tag}: g1 the cells are gone"), pg.until_fn(15.0, gone).await?);
    Ok(())
}

async fn run(rig: &mut Rig, made: &mut Vec<(String, String, String)>, r: &mut Pre<'_>, info: &mut Map<String, Value>, reveal_log: &mut Vec<Value>) -> Result<()> {
    let (cfg, all) = ui_registry::load(&fantastic_e2e::repo_root())?;
    let runs = ui_registry::runs_of(&cfg, &all, TEST)?;
    let last = runs.iter().rposition(|run| cfg.driver(*run) == Driver::Chrome);
    for (i, run) in runs.into_iter().enumerate() {
        let tag = run.name();
        if cfg.driver(run) != Driver::Chrome {
            info.insert(format!("{tag} run"), json!("not here: WebKitGTK is driven by its own probe (E88)"));
            continue;
        }
        // each run starts from the project as made: the file a run changes is written back
        std::fs::write(rig.proj.join("src").join("one.txt"), "one")?;
        let ids = ids_of(run);
        // made as the page makes a file view (its `create`): its line on `files` is the one that create gives
        made.push(reset::create(rig, CANVAS, &tree_record(&ids[0])).await?);
        let started = terminals(rig, made, &[(ids[1].as_str(), 420, 60), (ids[2].as_str(), 420, 340)]).await?;
        info.insert(format!("{tag} start_a"), started[0].clone());
        info.insert(format!("{tag} start_b"), started[1].clone());
        let pg = rig.run_page(&cfg, run, &[]).await?;
        let res: Result<()> = async {
            if run == Run::Narrow {
                narrow(rig, &pg, r, info, reveal_log, &ids).await?;
            } else {
                wide(rig, &pg, r, info, reveal_log, &ids).await?;
            }
            let errors: Vec<String> = pg.logs().into_iter().filter(|x| !x.contains("WebGL")).take(8).collect();
            r.set(&format!("{tag}: g2 no page errors"), errors.is_empty());
            info.insert(format!("{tag} page_errors"), json!(errors));
            Ok(())
        }
        .await;
        // the case's last page (a failed run's too) clears the page's storage as it closes: the next case opens a fresh page
        if Some(i) == last || res.is_err() {
            reset::clear_page(rig, pg).await?;
        } else {
            rig.close_page(pg).await?;
        }
        res?;
    }
    Ok(())
}

/// THE CASE (#925): its project files written (`docs/a.md` is this case's own), then each Chrome
/// run with its own tree and terminals.
///
/// # Errors
/// A create was refused, or a page or a call failed.
pub async fn case(on: On<'_>) -> Result<()> {
    let On { rig, mut r, info, made } = on;
    std::fs::write(rig.proj.join("ticker.py"), TICKER)?;
    let (src, docs) = (rig.proj.join("src"), rig.proj.join("docs"));
    std::fs::create_dir_all(&src)?;
    std::fs::create_dir_all(&docs)?;
    std::fs::write(src.join("one.txt"), "one")?;
    std::fs::write(docs.join("a.md"), "# Title\n")?;
    let mut reveal_log: Vec<Value> = Vec::new();
    run(rig, made, &mut r, info, &mut reveal_log).await?;
    info.insert("reveal_log".into(), Value::Array(reveal_log));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_two_terminals_and_the_tree_are_distinct_frames() {
        assert!(CELL_A != CELL_B && CELL_A != TREE);
    }

    #[test]
    fn each_run_has_its_own_tree_and_terminals() {
        assert_eq!(ids_of(Run::Wide), [TREE, CELL_A, CELL_B]);
        assert_eq!(ids_of(Run::Narrow), ["tree_e90_narrow", "cell_e90a_narrow", "cell_e90b_narrow"]);
    }

    #[test]
    fn the_last_tick_is_read_off_the_screen_text() {
        let re = Regex::new(r"TICK (\d+)").unwrap();
        let last = re.captures_iter("TICK 1 TICK 12 TICK 7").last().and_then(|m| m[1].parse::<i64>().ok());
        assert_eq!(last, Some(7));
    }
}
