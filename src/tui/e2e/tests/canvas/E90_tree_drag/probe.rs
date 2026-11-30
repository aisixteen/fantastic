//! E90 tree_drag — drag from the file tree onto the canvas (#134, #135).
//!
//! Two host agents, each shown by a terminal cell that ticks. The tree lists both
//! as folders; a file and a folder sit in the project.
//!
//! a) the tree lists both agents; both cells draw;
//! b) both cells are hidden (`view_root hide`): their frames go, the rows say so;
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
//! Every page call below is `host_call` to `<page guid>|<cell>` or to `view_root`,
//! the way an AI reaches a cell.
//!
//! The Rust twin of `probe.py` (#779 wave 5b). `test.yaml` still runs the Python probe
//! until the canvas phase validates this one; run it by hand with
//! `fantastic-e2e probe src/tui/e2e/tests/canvas/E90_tree_drag`.

use fantastic_e2e::browser::canvas::host_call;
use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::rig::{py_job, Rig, FOLDER};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use regex::Regex;
use serde_json::{json, Map, Value};
use std::time::{Duration, Instant};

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
const BACKEND_A: &str = "exec_bridge_e90a";
const CELL_B: &str = "cell_e90b";
const BACKEND_B: &str = "exec_bridge_e90b";
const VERBS: [&str; 7] = ["watch", "status", "start", "write", "ack", "resize", "output"];
const FILE_VERBS: [&str; 9] = ["list", "read", "read_stream", "watch_path", "unwatch_path", "write", "edit", "undo", "watch"];

fn frame(cid: &str) -> String {
    format!("document.querySelector('.agent-frame[data-id=\"{cid}\"]')")
}

/// A row of the tree cell `cid`, by its CSS selector.
fn row(cid: &str, sel: &str) -> String {
    format!("{}?.querySelector('{sel}')", frame(cid))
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

fn cell(cid: &str, backend: &str, x: i64, y: i64) -> Value {
    json!({
        "id": cid, "handler_module": "terminal_view.ts", "backend_id": backend, "owns_backend": false,
        "command": py_job(&["ticker.py"]).0, "can_call": {"$self": "*", backend: VERBS}, "callable_by": {"$self": "*"},
        "display_name": cid, "x": x, "y": y, "width": 420, "height": 240,
    })
}

fn host(backend: &str) -> Value {
    json!({
        "id": backend, "handler_module": "exec_bridge.tools", "cwd": ".", "inherit_env": ["*"], "shell": "login", "allowed": [py_job(&["ticker.py"]).1], "can_call": {"$self": "*"},
        "callable_by": {"$self": "*", "mcp": ["*"], "user": ["*"], "canvas_root": ["*"], "canvas_ws": ["watch"]},
    })
}

async fn last_tick(pg: &Page, cid: &str, tick: &Regex) -> Result<i64> {
    let text = pg.js(&format!("({})", term_text(cid))).await?;
    Ok(tick.captures_iter(text.as_str().unwrap_or("")).last().and_then(|m| m[1].parse().ok()).unwrap_or(0))
}

async fn frames(pg: &Page) -> Result<i64> {
    Ok(pg.js("document.querySelectorAll('.agent-frame').length").await?.as_i64().unwrap_or(0))
}

/// Show `agent`'s folder in the tree cell `cell` through its `reveal` verb, the way E61 does:
/// a first `not_found` (the bridge's `list` is still walking the disk) is asked again for
/// at most `secs`; any other refusal ends it.
async fn reveal(rig: &Rig, log: &mut Vec<Value>, cell: &str, agent: &str, secs: f64) -> Result<bool> {
    let end = Instant::now() + Duration::from_secs_f64(secs);
    while Instant::now() < end {
        let a = host_call(rig.port, &format!("{}|{cell}", rig.page_guid()), json!({"type": "reveal", "agent": agent})).await?;
        log.push(json!({"agent": agent, "reply": a}));
        if a.get("revealed").is_some() {
            return Ok(true);
        }
        if a["reason"] != "not_found" {
            return Ok(false);
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    Ok(false)
}

async fn run(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>, reveal_log: &mut Vec<Value>) -> Result<()> {
    let src = rig.proj.join("src");
    let port = rig.port;
    let guid = rig.page_guid();
    let view = |payload: Value| {
        let target = format!("{guid}|view_root");
        async move { host_call(port, &target, payload).await }
    };
    let tick = Regex::new(r"TICK (\d+)")?;
    let pg = rig.page(1400, 920, &[]).await?;
    let res: Result<()> = async {
        let agent_row = |b: &str| row(TREE, &format!(".ft-row[data-agent=\"{b}\"]"));
        let file_row = |p: &str| row(TREE, &format!(".ft-row[data-path=\"{p}\"]"));

        // a) the tree lists both agents; both cells draw
        // the tree cell is on screen before its first verb: a verb to a cell not yet mounted is refused
        // `not_mounted`, and `reveal` only asks again on `not_found`
        r.set("a0 the tree cell is on screen", pg.until(&format!("!!{}", frame(TREE)), 20.0).await?);
        // the agent folders are collapsed until revealed: each is shown through the tree cell's own verb
        let revealed = reveal(rig, reveal_log, TREE, BACKEND_A, 10.0).await? && reveal(rig, reveal_log, TREE, BACKEND_B, 10.0).await?;
        r.set("a1 the tree lists both agents", revealed && pg.until(&format!("!!{} && !!{}", agent_row(BACKEND_A), agent_row(BACKEND_B)), 30.0).await?);
        r.set(
            "a2 both cells draw their ticks",
            pg.until(&format!("/TICK \\d+/.test({}) && /TICK \\d+/.test({})", term_text(CELL_A), term_text(CELL_B)), 30.0).await?,
        );
        let start_frames = frames(&pg).await?;
        info.insert("start_frames".into(), json!(start_frames));
        // b) both cells hidden: their frames go, the rows say so
        view(json!({"type": "hide", "id": CELL_A})).await?;
        view(json!({"type": "hide", "id": CELL_B})).await?;
        r.set("b1 the hidden cells' frames are gone", pg.until(&format!("!{} && !{}", frame(CELL_A), frame(CELL_B)), 15.0).await?);
        r.set(
            "b2 the rows are hidden",
            pg.until(&format!("!!{}?.classList.contains('hidden') && !!{}?.classList.contains('hidden')", agent_row(BACKEND_A), agent_row(BACKEND_B)), 10.0).await?,
        );
        // c) mark both: a click, then a ⌘/Ctrl-click
        pg.js(&format!("{}.click()", agent_row(BACKEND_A))).await?;
        pg.js(&click_mod(&agent_row(BACKEND_B))).await?;
        r.set(
            "c1 both rows are marked",
            pg.until(&format!("!!{}?.classList.contains('marked') && !!{}?.classList.contains('marked')", agent_row(BACKEND_A), agent_row(BACKEND_B)), 10.0).await?,
        );
        // d) drag the marked rows onto the canvas, at a spot of their own
        let dropped = pg.js(&drag_drop(&agent_row(BACKEND_A), 760, 420)).await?;
        r.set("d1 the drop carried the tree's payload", dropped == json!(true));
        info.insert("d_drop".into(), dropped);
        r.set("d2 both cells come back", pg.until(&format!("!!{} && !!{}", frame(CELL_A), frame(CELL_B)), 20.0).await?);
        let (t_a, t_b) = (last_tick(&pg, CELL_A, &tick).await?, last_tick(&pg, CELL_B, &tick).await?);
        tokio::time::sleep(Duration::from_millis(1500)).await;
        let live = last_tick(&pg, CELL_A, &tick).await? > t_a && last_tick(&pg, CELL_B, &tick).await? > t_b;
        r.set("d3 both reattach live: their ticks advance", live);
        r.set("d4 nothing is duplicated", frames(&pg).await? == start_frames);
        // e) a file: a preview pinned to it, following its changes
        let src_tw = row(TREE, ".ft-row[data-path=\"src\"] .tw");
        pg.js(&format!("{src_tw}.click()")).await?;
        r.set("e1 src lists its file", pg.until(&format!("!!{}", file_row("src/one.txt")), 15.0).await?);
        pg.js(&drag_drop(&file_row("src/one.txt"), 760, 60)).await?;
        // the new preview: the one cell that shows `one` (the drop made it; nothing else pins it)
        let by_text = "[...document.querySelectorAll('.agent-frame[data-id^=\"preview_\"]')].find(f=>(f.querySelector('.pv-code')?.textContent||'').includes('one'))?.dataset.id||''";
        r.set("e2 the preview shows the file", pg.until(&format!("!!({by_text})"), 20.0).await?);
        let preview = pg.js(&format!("({by_text})")).await?.as_str().unwrap_or("").to_string();
        info.insert("e_preview".into(), json!(preview));
        std::fs::write(src.join("one.txt"), "two")?;
        r.set("e3 the preview follows a change on disk", pg.until(&format!("({}?.querySelector('.pv-code')?.textContent||'').includes('two')", frame(&preview)), 15.0).await?);
        // f) a folder: a file tree rooted at it
        pg.js(&drag_drop(&file_row("docs"), 1080, 60)).await?;
        let by_file = "[...document.querySelectorAll('.agent-frame[data-id^=\"files_\"]')].find(f=>f.querySelector('.ft-row[data-path=\"docs/a.md\"]'))?.dataset.id||''";
        r.set("f1 a file tree rooted at docs lists its file", pg.until(&format!("!!({by_file})"), 20.0).await?);
        let tree_root = pg.js(&format!("({by_file})")).await?.as_str().unwrap_or("").to_string();
        info.insert("f_tree".into(), json!(tree_root));
        let src_row = row(&tree_root, ".ft-row[data-path=\"src\"]");
        r.set("f2 it shows nothing above docs", !pg.js_true(&format!("!!{src_row}")).await?);
        // g) the cells this probe made are removed; no page error
        let made = pg.js("[...document.querySelectorAll('.agent-frame[data-id^=\"preview_\"], .agent-frame[data-id^=\"files_\"]')].map(f=>f.dataset.id)").await?;
        let mut gone: Vec<String> = vec![TREE.into(), CELL_A.into(), CELL_B.into()];
        gone.extend(made.as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)));
        for cid in gone {
            view(json!({"type": "remove", "id": cid})).await?;
        }
        r.set("g1 the cells are gone", pg.until(&format!("!{} && !{} && !{}", frame(TREE), frame(CELL_A), frame(CELL_B)), 15.0).await?);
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
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    std::fs::create_dir_all(&rig.proj)?;
    std::fs::write(rig.proj.join("ticker.py"), TICKER)?;
    let (src, docs) = (rig.proj.join("src"), rig.proj.join("docs"));
    std::fs::create_dir_all(&src)?;
    std::fs::create_dir_all(&docs)?;
    std::fs::write(src.join("one.txt"), "one")?;
    std::fs::write(docs.join("a.md"), "# Title\n")?;
    let tree = json!({"id": TREE, "handler_module": "files_view.ts", "display_name": "file tree", "can_call": {"files": FILE_VERBS},
        "x": 40, "y": 60, "width": 320, "height": 640});
    let mut r = Checks::new();
    let mut info = Map::new();
    let mut reveal_log: Vec<Value> = Vec::new();
    let res: Result<()> = async {
        rig.init(
            &[tree, cell(CELL_A, BACKEND_A, 420, 60), cell(CELL_B, BACKEND_B, 420, 340)],
            &[(FOLDER.to_string(), host(BACKEND_A)), (FOLDER.to_string(), host(BACKEND_B))],
            false,
        )
        .await?;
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
    fn the_ticker_pair_is_wired() {
        let c = cell(CELL_A, BACKEND_A, 420, 60);
        let h = host(BACKEND_A);
        assert_eq!(c["backend_id"], h["id"]);
        assert_eq!(h["allowed"][0], json!(py_job(&["ticker.py"]).1));
        assert_eq!(c["can_call"][BACKEND_A].as_array().unwrap().len(), 7);
    }

    #[test]
    fn the_last_tick_is_read_off_the_screen_text() {
        let re = Regex::new(r"TICK (\d+)").unwrap();
        let last = re.captures_iter("TICK 1 TICK 12 TICK 7").last().and_then(|m| m[1].parse::<i64>().ok());
        assert_eq!(last, Some(7));
    }
}
