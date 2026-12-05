//! E133 import_drop — a blueprint folder dropped on the canvas (#269).
//!
//! A file-tree cell (a file_bridge folder view), a terminal (an exec agent, the frame's id), both
//! placed under the canvas with `meta`, and project folders `bp` (3 agents),
//! `bpport` (one port) and `bpcode` (a code file). Every drop is a DataTransfer dispatched on the
//! canvas or on a cell's frame (CDP drags are not reliable), as E90 does.
//!
//! a) the tree lists `bp`;
//! b) `bp` dropped on the canvas: the `import blueprint` dialog holds `would create 3 agents`;
//!    nothing is created, and the host saw the preview only;
//! c) Cancel: nothing created, no further call;
//! d) dropped again and approved: the three agents exist under the canvas host and a toast says
//!    `imported` with their ids;
//! e) dropped on the cell: the new agents' parent is the cell's agent;
//! f) `bpport` (a port): the `import: bind ports` dialog has one input; the agent typed and
//!    Preview pressed, the preview shows it; Approve imports, bound;
//! g) `bpcode`: a toast with `allow_code`, no dialog, nothing created;
//! h) no page error.
//!
//! The page sends a drop's import as the canvas's own `web_call import` (canvas spec §1.3); the
//! canvas sends it on as `user import_subtree`, so the host's stream still shows the call.

use fantastic_e2e::browser::blueprint::{agent_ids, record, send, write_blueprint, PLAIN, STORE, TEAM};
use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::rig::{with, Rig};
use fantastic_e2e::browser::term_probe::term_cell;
use fantastic_e2e::cdp::chrome::chrome_path;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::oslayer::read_lossy;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;

pub const PROBE: Probe = Probe { id: "import_drop", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const TICKER: &str = "import time\nwhile True:\n    print('TICK', flush=True)\n    time.sleep(0.5)\n";
const TREE: &str = "tree_e128";
const CELL: &str = "cell_e128";
const FILE_VERBS: [&str; 9] = ["list", "read", "read_stream", "watch_path", "unwatch_path", "write", "edit", "undo", "watch"];
const CANVAS_HOST: &str = "canvas_root";
const POPUP: &str = ".action-popup";

fn frame(cid: &str) -> String {
    format!("document.querySelector('.agent-frame[data-id=\"{cid}\"]')")
}

/// Dispatch a tree drag: dragstart on the source row, then dragover and drop on `target_expr` (the canvas, or a cell's frame) at (x, y).
fn drop_js(src_expr: &str, target_expr: &str, x: i64, y: i64) -> String {
    format!(
        "(()=>{{const src={src_expr}; const t={target_expr}; if(!src||!t) return 'no source or target';\
         \x20const dt=new DataTransfer();\
         \x20src.dispatchEvent(new DragEvent('dragstart',{{bubbles:true,cancelable:true,dataTransfer:dt}}));\
         \x20const o={{bubbles:true,cancelable:true,dataTransfer:dt,clientX:{x},clientY:{y}}};\
         \x20t.dispatchEvent(new DragEvent('dragover',o)); t.dispatchEvent(new DragEvent('drop',o));\
         \x20return dt.getData('application/x-fantastic-tree').length>0;}})()"
    )
}

fn button(label: &str) -> String {
    format!("[...document.querySelectorAll('{POPUP} button')].find(b=>b.textContent==='{label}')")
}

fn row(path: &str) -> String {
    format!("document.querySelector('.agent-frame[data-id=\"{TREE}\"] .frame-body')?.shadowRoot?.querySelector('.ft-row[data-path=\"{path}\"]')")
}

/// How many `import_subtree` calls the host has been sent.
fn previews(rig: &Rig) -> usize {
    read_lossy(&rig.log).matches("call import_subtree").count()
}

/// What is in `now` and not in `base`.
fn made_since(now: &[String], base: &[String]) -> Vec<String> {
    let b: BTreeSet<&String> = base.iter().collect();
    let n: BTreeSet<&String> = now.iter().collect();
    n.difference(&b).map(|s| (*s).clone()).collect()
}

/// The import ends in a toast (the page's own event, past `toasts` already shown); then the
/// host is asked once. At most 20 s for the toast (the failure guard). What was made.
async fn made_three(rig: &Rig, pg: &Page, base: &[String], toasts: i64) -> Vec<String> {
    let _ = pg.until(&format!("window.__toasts.length > {toasts}"), 20.0).await;
    made_since(&agent_ids(rig).await, base)
}

/// How many toasts the page has shown.
async fn toast_count(pg: &Page) -> i64 {
    pg.js("window.__toasts.length").await.ok().and_then(|v| v.as_i64()).unwrap_or(0)
}

fn strs(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| (*s).to_string()).collect()
}

async fn drive(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let rp = rig.page(1400, 920, &[]).await?;
    let pg: &Page = &rp;
    let res: Result<()> = async {
        r.set("a0 the tree cell is on screen", pg.until(&format!("!!{} && !!{}", frame(TREE), frame(CELL)), 30.0).await?);
        pg.js("window.__toasts=[]; new MutationObserver(ms=>ms.forEach(m=>m.addedNodes.forEach(n=>{if(n.classList&&n.classList.contains('canvas-toast')) window.__toasts.push(n.textContent);}))).observe(document.body,{childList:true})").await?;
        // a) the folder is listed
        r.set("a1 the tree lists bp", pg.until(&format!("!!{}", row("bp")), 30.0).await?);
        let base = agent_ids(rig).await;
        let canvas = "document.getElementById('canvas')";

        // b) dropped on the canvas: the preview, nothing created
        let calls0 = previews(rig);
        let dropped = pg.js(&drop_js(&row("bp"), canvas, 900, 600)).await?;
        info.insert("b_drop".into(), dropped.clone());
        r.set("b1 the drop carried the tree's payload", dropped == true);
        r.set(
            "b2 the import dialog opens",
            pg.until(&format!("!!document.querySelector('{POPUP} .title') && document.querySelector('{POPUP} .title').textContent==='import blueprint'"), 20.0).await?,
        );
        let text = pg.js(&format!("(document.querySelector('{POPUP} pre')||{{}}).textContent||''")).await?;
        let text = text.as_str().unwrap_or("").to_string();
        info.insert("b_text".into(), json!(text));
        r.set("b3 it says what it would create", text.contains("would create 3 agents") && text.contains("crew_1") && text.contains("no code"));
        r.set("b4 nothing is created yet", agent_ids(rig).await == base);
        r.set("b5 the host saw the preview only", previews(rig) == calls0 + 1);
        r.set("b6 the folder was not opened as a tree", !pg.js_true("[...document.querySelectorAll('.agent-frame')].some(f=>f.dataset.id.startsWith('files_'))").await?);

        // c) Cancel
        pg.js(&format!("{}.click()", button("Cancel"))).await?;
        pg.until(&format!("!document.querySelector('{POPUP}')"), 10.0).await?;
        r.set("c1 the dialog is gone", !pg.js_true(&format!("!!document.querySelector('{POPUP}')")).await?);
        r.set("c2 Cancel created nothing and sent nothing more", agent_ids(rig).await == base && previews(rig) == calls0 + 1);

        // d) dropped again, approved
        pg.js(&drop_js(&row("bp"), canvas, 900, 600)).await?;
        pg.until(&format!("!!{}", button("Approve")), 20.0).await?;
        let t0 = toast_count(pg).await;
        pg.js(&format!("{}.click()", button("Approve"))).await?;
        let made = made_three(rig, pg, &base, t0).await;
        info.insert("d_made".into(), json!(made));
        r.set("d1 the three agents exist after Approve", made == strs(&["crew_1", "deckhand_1", "mate_1"]));
        r.set("d2 the top one is under the canvas host", record(rig, "crew_1", 10.0).await["parent_id"] == CANVAS_HOST);
        r.set(
            "d3 the rest are under it",
            record(rig, "mate_1", 10.0).await["parent_id"] == "crew_1" && record(rig, "deckhand_1", 10.0).await["parent_id"] == "crew_1",
        );
        r.set("d4 a toast says what was imported", pg.until("window.__toasts.some(t=>/^imported .*crew_1/.test(t))", 20.0).await?);
        info.insert("toasts".into(), pg.js("[...window.__toasts]").await?);
        r.set("d5 the host saw a preview and the approval", previews(rig) == calls0 + 3);

        // e) dropped on a cell: its backend is the parent
        let base2 = agent_ids(rig).await;
        pg.js(&drop_js(&row("bp"), &frame(CELL), 600, 150)).await?;
        pg.until(&format!("!!{}", button("Approve")), 20.0).await?;
        r.set("e0 the dialog opens on a cell drop", pg.js_true(&format!("!!{}", button("Approve"))).await?);
        let t0 = toast_count(pg).await;
        pg.js(&format!("{}.click()", button("Approve"))).await?;
        let made = made_three(rig, pg, &base2, t0).await;
        info.insert("e_made".into(), json!(made));
        r.set("e1 a second copy exists", made == strs(&["crew_2", "deckhand_2", "mate_2"]));
        r.set("e2 its top is under the cell's backend, not the canvas host", record(rig, "crew_2", 10.0).await["parent_id"] == CELL);

        // f) a port: asked for, previewed, then approved
        let base3 = agent_ids(rig).await;
        pg.js(&drop_js(&row("bpport"), canvas, 900, 600)).await?;
        r.set(
            "f1 the bind dialog opens",
            pg.until(&format!("!!document.querySelector('{POPUP} .title') && document.querySelector('{POPUP} .title').textContent==='import: bind ports'"), 20.0).await?,
        );
        let inputs = pg.js(&format!("document.querySelectorAll('{POPUP} input').length")).await? == 1;
        let holder = pg.js(&format!("document.querySelector('{POPUP} input').placeholder")).await?;
        let holder = holder.as_str().map_or_else(|| holder.to_string(), str::to_string);
        r.set("f2 it asks for one agent", inputs && holder.contains("@memory"));
        r.set("f3 nothing is created while it asks", agent_ids(rig).await == base3);
        pg.js(&format!("(()=>{{const i=document.querySelector('{POPUP} input'); i.value='{STORE}'; i.dispatchEvent(new Event('input',{{bubbles:true}}));}})()")).await?;
        pg.js(&format!("{}.click()", button("Preview"))).await?;
        r.set(
            "f4 the preview follows, with the port bound",
            pg.until(
                &format!("(document.querySelector('{POPUP} .title')||{{}}).textContent==='import blueprint' && (document.querySelector('{POPUP} pre')||{{}}).textContent.includes('@memory = {STORE}')"),
                20.0,
            )
            .await?,
        );
        r.set("f5 still nothing is created", agent_ids(rig).await == base3);
        let t0 = toast_count(pg).await;
        pg.js(&format!("{}.click()", button("Approve"))).await?;
        let made = made_three(rig, pg, &base3, t0).await;
        info.insert("f_made".into(), json!(made));
        r.set("f6 the blueprint is imported", made == strs(&["lead_1", "scout_1", "squad_1"]));
        let lead = record(rig, "lead_1", 10.0).await;
        r.set("f7 lead is bound to the store", lead["memory_store_id"] == STORE && lead["can"].get(STORE).is_some());

        // g) code: refused as a toast
        let base4 = agent_ids(rig).await;
        pg.js(&drop_js(&row("bpcode"), canvas, 900, 600)).await?;
        r.set("g1 a refusal toast names allow_code", pg.until("window.__toasts.some(t=>/allow_code/.test(t) && t.startsWith('✕'))", 20.0).await?);
        r.set("g2 no dialog and nothing created", !pg.js_true(&format!("!!document.querySelector('{POPUP}')")).await? && agent_ids(rig).await == base4);
        info.insert("toasts_end".into(), pg.js("[...window.__toasts]").await?);
        let errs: Vec<String> = pg.logs().into_iter().filter(|x| !x.contains("WebGL")).take(8).collect();
        r.set("h no page errors", errs.is_empty());
        info.insert("page_errors".into(), json!(errs));
        Ok(())
    }
    .await;
    rig.close_page(rp).await?;
    res
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    if let Err(e) = chrome_path() {
        return Ok(Outcome::Skip(format!("no Chrome/CDP on this machine ({e})")));
    }
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    std::fs::write(rig.proj.join("ticker.py"), TICKER)?;
    write_blueprint(&rig, "bp", PLAIN, &[])?;
    write_blueprint(&rig, "bpport", TEAM, &[])?;
    write_blueprint(&rig, "bpcode", "agents:\n  - id: x\n    handler_module: ram_store.tools\n", &[("x/tools.py", "def hello():\n    return 1\n")])?;
    // the tree: a file_bridge folder view over the project; the terminal: ONE exec agent (no grant fields)
    let tree = json!({"id": TREE, "handler_module": "file_bridge.tools", "view": "folder", "bridge": "files", "path": ".", "display_name": "file tree",
        "can": {"files": {"call": FILE_VERBS}}});
    let (cell, argv) = term_cell(CELL, "ticker.py", [420, 60, 420, 240]);
    let mut r = Checks::new();
    let mut info = Map::new();
    // a seeded record: the operator seeds it, the view's own `can.files` line carries the file verbs
    rig.init(&[with(tree, json!({"x": 40, "y": 60, "w": 320, "h": 640}))], &[], false).await?;
    rig.seed(CANVAS_HOST, &cell).await?;
    info.insert("start".into(), rig.start_term(CELL, &argv).await?);
    send(&rig, "kernel_state", json!({"type": "create_agent", "handler_module": "sqlite_store.tools", "id": STORE, "parent_id": "kernel_state", "path": format!("{STORE}.db")}), 60.0).await;
    let res = drive(&mut rig, &mut r, &mut info).await;
    rig.stop().await;
    res?;
    Ok(r.finish(&mut rig, info, 3000))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_drop_script_carries_the_source_the_target_and_the_point() {
        let s = drop_js("A", "B", 900, 600);
        assert!(s.starts_with("(()=>{const src=A; const t=B; if(!src||!t) return 'no source or target'; const dt=new DataTransfer(); src.dispatchEvent("));
        assert!(s.contains("clientX:900,clientY:600};"));
        assert!(s.ends_with(" return dt.getData('application/x-fantastic-tree').length>0;})()"));
    }

    #[test]
    fn a_button_and_a_row_are_found_by_label_and_path() {
        assert!(button("Approve").contains("b.textContent==='Approve'"));
        assert!(row("bp").contains("[data-path=\"bp\"]") && row("bp").contains(TREE));
    }

    #[test]
    fn what_was_made_is_what_the_base_lacks_sorted() {
        let base = strs(&["a", "z"]);
        assert_eq!(made_since(&strs(&["z", "m", "a", "b"]), &base), strs(&["b", "m"]));
    }
}
