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
use fantastic_e2e::browser::rig::{reveal, with, Rig};
use fantastic_e2e::browser::term_probe::term_cell;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::probe::{Ctx, Probe};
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

fn frame(cid: &str) -> String {
    format!("document.querySelector('.agent-frame[data-id=\"{cid}\"]')")
}

/// What the cell's renderer drew: its frame body's shadow root.
fn root(cid: &str) -> String {
    format!("{}?.querySelector('.frame-body')?.shadowRoot", frame(cid))
}

/// A row of the tree cell `cid`, by its CSS selector.
fn row(cid: &str, sel: &str) -> String {
    format!("{}?.querySelector('{sel}')", root(cid))
}

/// Dispatch a tree drag: dragstart on the source row, then dragover and drop on the canvas at (x, y).
fn drag_drop(src_expr: &str, x: i64, y: i64) -> String {
    format!(
        "(()=>{{const src={src_expr}; if(!src) return 'no source'; \
 const dt=new DataTransfer(); \
 src.dispatchEvent(new DragEvent('dragstart',{{bubbles:true,cancelable:true,dataTransfer:dt}})); \
 const c=document.getElementById('canvas'); const o={{bubbles:true,cancelable:true,dataTransfer:dt,clientX:{x},clientY:{y}}}; \
 c.dispatchEvent(new DragEvent('dragover',o)); c.dispatchEvent(new DragEvent('drop',o)); \
 return dt.getData('application/x-fantastic-tree').length>0;}})()"
    )
}

/// A ⌘-click on macOS, a Ctrl-click elsewhere (the tree's own rule).
fn click_mod(src_expr: &str) -> String {
    format!(
        "(()=>{{const el={src_expr}; const m=/Mac|iPhone|iPad/.test(navigator.platform); \
 el.dispatchEvent(new MouseEvent('click',{{bubbles:true,cancelable:true,ctrlKey:!m,metaKey:m}}));}})()"
    )
}

/// What a terminal cell's screen holds (its xterm buffer, the way the ticker probes read it).
fn term_text(cid: &str) -> String {
    format!(
        "(()=>{{const f=document.querySelector('.agent-frame[data-id=\"{cid}\"] .frame-body'); const t=f&&f.xterm; if(!t) return ''; \
 const b=t.buffer.active; let s=''; for(let i=0;i<b.length;i++){{const l=b.getLine(i); if(l) s+=l.translateToString(true)+' ';}} return s;}})()"
    )
}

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

async fn last_tick(pg: &Page, cid: &str, tick: &Regex) -> Result<i64> {
    let text = pg.js(&format!("({})", term_text(cid))).await?;
    Ok(tick.captures_iter(text.as_str().unwrap_or("")).last().and_then(|m| m[1].parse().ok()).unwrap_or(0))
}

async fn frames(pg: &Page) -> Result<usize> {
    Ok(state(pg).await?.frames.len())
}

async fn run(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>, reveal_log: &mut Vec<Value>) -> Result<()> {
    let src = rig.proj.join("src");
    let tick = Regex::new(r"TICK (\d+)")?;
    let pg = rig.page(1400, 920, &[]).await?;
    let res: Result<()> = async {
        let agent_row = |b: &str| row(TREE, &format!(".ft-row[data-agent=\"{b}\"]"));
        let file_row = |p: &str| row(TREE, &format!(".ft-row[data-path=\"{p}\"]"));

        // a) the tree lists both agents; both cells draw
        // the tree cell is on screen before its first verb: a verb to a cell not yet mounted is refused
        // `not_mounted`, and `reveal` only asks again on `not_found`
        r.set("a0 the tree cell is on screen", pg.until(&format!("!!{}", frame(TREE)), 20.0).await?);
        // the agent rows are what the tree's canvas reflects of itself: listed under the agents group
        let revealed = reveal(&pg, reveal_log, TREE, CELL_A, 10.0).await? && reveal(&pg, reveal_log, TREE, CELL_B, 10.0).await?;
        r.set("a1 the tree lists both agents", revealed && pg.until(&format!("!!{} && !!{}", agent_row(CELL_A), agent_row(CELL_B)), 30.0).await?);
        r.set(
            "a2 both cells draw their ticks",
            pg.until(&format!("/TICK \\d+/.test({}) && /TICK \\d+/.test({})", term_text(CELL_A), term_text(CELL_B)), 30.0).await?,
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
            pg.until(&format!("!!{}?.classList.contains('hidden') && !!{}?.classList.contains('hidden')", agent_row(CELL_A), agent_row(CELL_B)), 10.0).await?,
        );
        // c) mark both: a click, then a ⌘/Ctrl-click
        pg.js(&format!("{}.click()", agent_row(CELL_A))).await?;
        pg.js(&click_mod(&agent_row(CELL_B))).await?;
        r.set(
            "c1 both rows are marked",
            pg.until(&format!("!!{}?.classList.contains('marked') && !!{}?.classList.contains('marked')", agent_row(CELL_A), agent_row(CELL_B)), 10.0).await?,
        );
        // d) drag the marked rows onto the canvas, at a spot of their own
        let dropped = pg.js(&drag_drop(&agent_row(CELL_A), 760, 420)).await?;
        r.set("d1 the drop carried the tree's payload", dropped == json!(true));
        info.insert("d_drop".into(), dropped);
        r.set("d2 both cells come back", pg.until_fn(20.0, || cells_are(&pg, &[CELL_A, CELL_B], false)).await?);
        let (t_a, t_b) = (last_tick(&pg, CELL_A, &tick).await?, last_tick(&pg, CELL_B, &tick).await?);
        let live = pg.until_fn(15.0, || async { Ok(last_tick(&pg, CELL_A, &tick).await? > t_a && last_tick(&pg, CELL_B, &tick).await? > t_b) }).await?;
        r.set("d3 both reattach live: their ticks advance", live);
        r.set("d4 nothing is duplicated", frames(&pg).await? == start_frames);
        // e) a file: a preview pinned to it, following its changes
        let src_tw = row(TREE, ".ft-row[data-path=\"src\"] .tw");
        pg.js(&format!("{src_tw}.click()")).await?;
        r.set("e1 src lists its file", pg.until(&format!("!!{}", file_row("src/one.txt")), 15.0).await?);
        pg.js(&drag_drop(&file_row("src/one.txt"), 760, 60)).await?;
        // the new preview: the one cell that shows `one` (the drop made it; nothing else shows it)
        let by_text = "[...document.querySelectorAll('.agent-frame')].find(f=>(f.querySelector('.frame-body')?.shadowRoot?.querySelector('.pv-code')?.textContent||'').includes('one'))?.dataset.id||''";
        r.set("e2 the preview shows the file", pg.until(&format!("!!({by_text})"), 20.0).await?);
        let preview = pg.js(&format!("({by_text})")).await?.as_str().unwrap_or("").to_string();
        info.insert("e_preview".into(), json!(preview));
        std::fs::write(src.join("one.txt"), "two")?;
        r.set("e3 the preview follows a change on disk", pg.until(&format!("({}?.querySelector('.pv-code')?.textContent||'').includes('two')", root(&preview)), 15.0).await?);
        // f) a folder: a file tree rooted at it
        pg.js(&drag_drop(&file_row("docs"), 1080, 60)).await?;
        let by_file = "[...document.querySelectorAll('.agent-frame')].find(f=>f.dataset.id!=='tree_e90' && f.querySelector('.frame-body')?.shadowRoot?.querySelector('.ft-row[data-path=\"docs/a.md\"]'))?.dataset.id||''";
        r.set("f1 a file tree rooted at docs lists its file", pg.until(&format!("!!({by_file})"), 20.0).await?);
        let tree_root = pg.js(&format!("({by_file})")).await?.as_str().unwrap_or("").to_string();
        info.insert("f_tree".into(), json!(tree_root));
        let src_row = row(&tree_root, ".ft-row[data-path=\"src\"]");
        r.set("f2 it shows nothing above docs", !pg.js_true(&format!("!!{src_row}")).await?);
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
    fn the_drag_script_names_its_source_and_drop_point() {
        let js = drag_drop("X", 760, 420);
        assert!(js.contains("const src=X;") && js.contains("clientX:760,clientY:420}"));
        assert!(js.contains("'application/x-fantastic-tree'"));
    }

    #[test]
    fn the_two_terminals_and_the_tree_are_distinct_frames() {
        assert!(CELL_A != CELL_B && CELL_A != TREE);
        assert!(root(TREE).ends_with(".querySelector('.frame-body')?.shadowRoot"));
    }

    #[test]
    fn the_last_tick_is_read_off_the_screen_text() {
        let re = Regex::new(r"TICK (\d+)").unwrap();
        let last = re.captures_iter("TICK 1 TICK 12 TICK 7").last().and_then(|m| m[1].parse::<i64>().ok());
        assert_eq!(last, Some(7));
    }
}
