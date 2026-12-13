//! E89 file_tree — a live file tree and a read-only previewer (#106). Three cells
//! over the project's own folder: a `file tree`, a preview PINNED to `src/one.txt`,
//! and a preview that FOLLOWS the tree.
//!
//! Why whole product: a real browser shows the file tree and previews change as files change on the real disk, without a reload.
//!
//! a) the tree lists the project; opening `src` lists it;
//! b) a file made on disk appears in the open folder, without a reload;
//! c) a file changed on disk updates the pinned preview;
//! d) a file removed on disk leaves the tree;
//! e) (an AI's select, `update_agent {id: <follower>, path}`, has no page route: the
//!    bundle's unit test covers it, `a_retargeted_view_lets_go_of_its_old_path…`);
//! f) the tree's agent rows are what its canvas reflects of itself (`$parent`): the
//!    `files` agent has its row and badge, and a click on it makes the follower show the
//!    live agent;
//! i) the filter narrows the loaded tree, and ↓ from it goes into the tree;
//! j) collapsing `src` drops its watch from the bridge;
//! k) once the cells close, the file bridge holds no watch of theirs, except a file or
//!    folder view's own relay (the views outlive the cells, #150);
//! l) deleting the views the probe placed releases their relays (#157): check 10 exempts
//!    their paths, so this one proves the exemption is not a leak; no page error.
//!
//! Thin client: the three cells are file_bridge VIEW agents (`view:
//! folder|file`, `bridge: files`) placed under the canvas with `meta`; each draws with its
//! bundle's renderer in its frame body's shadow root. A cell closes with the canvas's
//! `web_call hide` (the view agent stays, as a view outlived its cell). The canvas holds
//! `list`, `read` and the watch verbs on `files`, so the previewer here only reads.

use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::page_hook;
use fantastic_e2e::browser::rig::{with, Rig, FOLDER};
use fantastic_e2e::oslayer;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::{Duration, Instant};

pub const PROBE: Probe = Probe { id: "file_tree", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const FILE_VERBS: [&str; 5] = ["list", "read", "watch_path", "unwatch_path", "watch"];
const TREE: &str = "tree_e89";
const PIN: &str = "prev_pin";
const FOLLOW: &str = "prev_follow";
const LEAKS: [&str; 6] = ["", ".", "src", "docs", "src/one.txt", "docs/a.md"];
const CANVAS: &str = "canvas_root";
/// A hidden folder view whose page route reads the bridge's held paths (the tree views go).
const SENTINEL: &str = "view_e89_sentinel";

/// A file_bridge VIEW agent (`view: file|folder` over `files`) for the canvas: its
/// renderer is the tree or the previewer; its `can` line reaches the bridge.
fn cell_rec(cid: &str, view: &str, path: &str) -> Value {
    json!({"id": cid, "handler_module": "file_bridge.tools", "view": view, "bridge": "files", "path": path, "display_name": cid,
           "can": {"files": {"call": FILE_VERBS}}})
}

/// Every record on the canvas (the views this probe placed, and any a drop made).
fn view_records(proj: &Path) -> Vec<std::path::PathBuf> {
    oslayer::walk(&proj.join(".fantastic").join(FOLDER)).into_iter().filter(|p| p.file_name().is_some_and(|n| n == "agent.yaml")).collect()
}

/// The paths of every file and folder view record still on the canvas.
fn view_paths(proj: &Path) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for f in view_records(proj) {
        let Ok(text) = std::fs::read_to_string(&f) else { continue };
        let rec: Value = serde_yaml::from_str(&text).unwrap_or(Value::Null);
        if rec["handler_module"] == "file_bridge.tools" && (rec["view"] == "file" || rec["view"] == "folder") {
            if let Some(path) = rec["path"].as_str() {
                out.insert(path.to_string());
            }
        }
    }
    out
}

/// The live file and folder views on the canvas as `{path: id}` (#150).
fn view_ids(proj: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for f in view_records(proj) {
        let Ok(text) = std::fs::read_to_string(&f) else { continue }; // deleted between the listing and the read
        let rec: Value = serde_yaml::from_str(&text).unwrap_or(Value::Null);
        if rec["handler_module"] == "file_bridge.tools" && (rec["view"] == "file" || rec["view"] == "folder") {
            if let Some(path) = rec["path"].as_str() {
                let id = rec["id"].as_str().filter(|s| !s.is_empty()).map(str::to_string).or_else(|| f.parent().and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned())).unwrap_or_default();
                out.insert(path.to_string(), id);
            }
        }
    }
    out
}

fn frame(cid: &str) -> String {
    format!("document.querySelector('.agent-frame[data-id=\"{cid}\"]')")
}

/// What the cell's renderer drew: its frame body's shadow root.
fn root(cid: &str) -> String {
    format!("{}?.querySelector('.frame-body')?.shadowRoot", frame(cid))
}

fn code(cid: &str) -> String {
    format!("{}?.querySelector('.pv-code')?.textContent || ''", root(cid))
}

fn row(path: &str) -> String {
    format!("{}?.querySelector('.ft-row[data-path=\"{path}\"]')", root(TREE))
}

/// The cells `ids` are hidden with no frame drawn, read as the page's semantic state (#922: the
/// debug page hook, so the rig builds a debug CLI).
async fn closed(pg: &Page, ids: &[&str]) -> Result<bool> {
    page_hook::hooked(pg, 20.0).await?;
    let s = page_hook::page_state(pg).await?;
    Ok(ids.iter().all(|id| s.cell(id).is_none_or(|c| c.hidden && !c.drawn) && !s.frames.iter().any(|f| f == id)))
}

/// The paths the bridge holds, read through an `unwatch_path` of a path nobody holds, sent
/// by the sentinel view's page route.
async fn held_paths(rig: &Rig) -> Result<Vec<String>> {
    let u = rig.cell_call(SENTINEL, json!({"type": "unwatch_path", "path": "e89_sentinel"})).await?;
    Ok(u["paths"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect())
}

async fn run(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let src = rig.proj.join("src");
    let one = src.join("one.txt");
    let pg = rig.page(1400, 920, &[]).await?;
    let res: Result<()> = async {
        // 1 the tree opens: the project's rows
        r.set("1 the tree lists the project (src, docs; never .fantastic)", pg.until(&format!("!!{} && !!{} && !{}", row("src"), row("docs"), row(".fantastic")), 30.0).await?);
        // 2 expand src by its triangle
        pg.js(&format!("{}.querySelector('.tw').click()", row("src"))).await?;
        r.set("2 opening src lists it", pg.until(&format!("!!{}", row("src/one.txt")), 15.0).await?);
        // 3 a file made on disk appears, without a reload
        std::fs::write(src.join("new.txt"), "n")?;
        r.set("3 a created file shows without a reload", pg.until(&format!("!!{}", row("src/new.txt")), 15.0).await?);
        // 4 the pinned preview follows a change on disk
        r.set("4a the pinned preview shows its file", pg.until(&format!("({}).includes('one')", code(PIN)), 15.0).await?);
        std::fs::write(&one, "two")?;
        r.set("4 a modified file updates the pinned preview", pg.until(&format!("({}).includes('two')", code(PIN)), 15.0).await?);
        // 5 removed on disk, gone from the tree
        std::fs::remove_file(src.join("new.txt"))?;
        r.set("5 a deleted file leaves the tree", pg.until(&format!("!{}", row("src/new.txt")), 15.0).await?);
        // 7 an agent row: the canvas's own reflect lists `files`
        let agent_row = format!("{}?.querySelector('.ft-row.agent[data-agent=\"files\"]')", root(TREE));
        r.set("7a the tree lists the canvas's agents (its reflect)", pg.until(&format!("!!{agent_row}"), 20.0).await?);
        r.set("7b the agent row carries a badge", pg.until(&format!("({agent_row}?.querySelector('.gl')?.textContent || '').trim().length > 0"), 10.0).await?);
        // i) the filter and the keyboard
        pg.js(&format!("(()=>{{const f={}.querySelector('.ft-filter'); f.value='one.txt'; f.dispatchEvent(new Event('input',{{bubbles:true}}));}})()", root(TREE))).await?;
        r.set("i1 the filter narrows the loaded tree", pg.until(&format!("!!{} && !{}", row("src/one.txt"), row("docs")), 10.0).await?);
        pg.js(&format!("{}.querySelector('.ft-filter').dispatchEvent(new KeyboardEvent('keydown',{{key:'ArrowDown',bubbles:true}}))", root(TREE))).await?;
        // focus inside a shadow root: the root's own activeElement
        r.set("i2 ArrowDown from the filter goes into the tree", pg.until(&format!("{r}.activeElement === {r}.querySelector('.ft-tree')", r = root(TREE)), 10.0).await?);
        pg.js(&format!("{}.querySelector('.ft-tree').dispatchEvent(new KeyboardEvent('keydown',{{key:'ArrowDown',bubbles:true}}))", root(TREE))).await?;
        r.set("i3 an arrow key moves the cursor row", pg.until(&format!("!!{}.querySelector('.ft-row.cur')", root(TREE)), 10.0).await?);
        pg.js(&format!("(()=>{{const f={}.querySelector('.ft-filter'); f.value=''; f.dispatchEvent(new Event('input',{{bubbles:true}}));}})()", root(TREE))).await?;
        r.set("i4 clearing the filter shows the tree again", pg.until(&format!("!!{}", row("docs")), 10.0).await?);
        // j) collapsing src drops its watch
        r.set("j1 src is held while open", held_paths(rig).await?.iter().any(|p| p == "src"));
        pg.js(&format!("{}.querySelector('.tw').click()", row("src"))).await?;
        let mut gone_src = false;
        let end = Instant::now() + Duration::from_secs(10); // the unwatch is asynchronous
        while Instant::now() < end {
            if !held_paths(rig).await?.iter().any(|p| p == "src") {
                gone_src = true;
                break;
            }
            // NO EVENT: the bridge's held paths are read by a call; its unwatch gives no notice to the run
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        r.set("j2 collapsing src unwatches it", gone_src);
        // 10 close the cells: no watch of theirs is left on the bridge, but a view's own relay: a
        // file or folder view outlives its cells (#150, "one live object per path"), and its relay
        // lives with it until the view is deleted (`routeOf`), so its path is no leak
        // the follower's view of docs/a.md is written by its agent's writer: wait until the disk shows it
        fantastic_e2e::fswatch::until(&rig.proj, || view_ids(&rig.proj).contains_key("docs/a.md"), 10.0).await;
        // the cells close with the canvas's `hide`: the view agents stay, as views outlived their cells
        for cid in [TREE, PIN, FOLLOW] {
            rig.web_call(CANVAS, CANVAS, json!({"type": "hide", "id": cid})).await?;
        }
        r.set("10a the frames are gone", pg.until_fn(15.0, || closed(&pg, &[TREE, PIN, FOLLOW])).await?);
        let views: BTreeSet<String> = view_ids(&rig.proj).into_keys().collect();
        let leaks: BTreeSet<String> = LEAKS.iter().filter(|p| !views.contains(**p)).map(|p| (*p).to_string()).collect();
        let mut held: Vec<String> = Vec::new();
        let end = Instant::now() + Duration::from_secs(10); // unmount runs asynchronously
        while Instant::now() < end {
            held = held_paths(rig).await?;
            if !held.iter().any(|p| leaks.contains(p)) {
                break;
            }
            // NO EVENT: the bridge's held paths are read by a call; its unwatch gives no notice to the run
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        r.set("10 no watch of the cells' is left", !held.iter().any(|p| leaks.contains(p)));
        info.insert("10_paths".into(), json!(held));
        info.insert("10_views".into(), json!(views));
        // 12 deleting the three views this probe placed releases their relays (#157). Other views of
        // the same paths (the canvas's own `static_files` of `.`) keep their own relays: a path one of
        // them still shows is theirs, so only a held path no remaining view shows is a leak.
        let on_disk: Vec<String> = view_records(&rig.proj).iter().filter_map(|f| f.parent().and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned())).collect();
        let placed: Vec<&str> = [TREE, PIN, FOLLOW].into_iter().filter(|c| on_disk.iter().any(|d| d == c)).collect();
        info.insert("12_placed".into(), json!(placed));
        for c in &placed {
            rig.remove_cell(c).await?;
        }
        let alive: BTreeSet<String> = view_paths(&rig.proj);
        let mut held12: Vec<String> = Vec::new();
        let end = Instant::now() + Duration::from_secs(10);
        while Instant::now() < end {
            held12 = held_paths(rig).await?;
            if !held12.iter().any(|p| LEAKS.contains(&p.as_str()) && !alive.contains(p)) {
                break;
            }
            // NO EVENT: the bridge's held paths are read by a call; its unwatch gives no notice to the run
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        r.set(
            "12 deleting the exempted views releases their relays",
            placed.len() == 3 && !held12.iter().any(|p| LEAKS.contains(&p.as_str()) && !alive.contains(p)),
        );
        info.insert("12_alive".into(), json!(alive));
        info.insert("12_held".into(), json!(held12));
        let errors: Vec<String> = pg.logs().into_iter().filter(|x| !x.contains("WebGL")).take(8).collect();
        r.set("11 no page errors", errors.is_empty());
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
    let (src, docs) = (rig.proj.join("src"), rig.proj.join("docs"));
    std::fs::create_dir_all(&src)?;
    std::fs::create_dir_all(&docs)?;
    std::fs::write(src.join("one.txt"), "one")?;
    std::fs::write(docs.join("a.md"), "# Title\n\nsome *text*\n")?;
    let mut r = Checks::new();
    let mut info = Map::new();
    let res: Result<()> = async {
        // seeded records: the operator's leg holds no line on `files` to hand the views
        let at = |rec: Value, x: i64, y: i64, w: i64, h: i64| with(rec, json!({"x": x, "y": y, "w": w, "h": h}));
        let cells = [
            at(cell_rec(TREE, "folder", "."), 40, 60, 320, 600),
            at(cell_rec(PIN, "file", "src/one.txt"), 600, 60, 520, 360),
            at(cell_rec(FOLLOW, "file", "src/one.txt"), 600, 460, 520, 420),
        ];
        rig.init(&cells, &[], false).await?;
        // the page sees only the canvas: the project's `files` agent is placed inside it
        rig.adopt(&["files"]).await?;
        // the sentinel view stays hidden: it only carries the page route that reads the held paths
        rig.seed(CANVAS, &cell_rec(SENTINEL, "folder", "e89_sentinel")).await?;
        rig.web_call(CANVAS, CANVAS, json!({"type": "hide", "id": SENTINEL})).await?;
        run(&mut rig, &mut r, &mut info).await
    }
    .await;
    rig.stop().await;
    res?;
    Ok(r.finish(&mut rig, info, 3000))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cell_is_a_view_of_the_files_bridge_with_a_can_line() {
        let c = cell_rec(PIN, "file", "src/one.txt");
        assert_eq!((c["view"].as_str(), c["path"].as_str(), c["bridge"].as_str()), (Some("file"), Some("src/one.txt"), Some("files")));
        assert_eq!(c["can"]["files"]["call"].as_array().unwrap().len(), 5);
    }

    #[test]
    fn the_views_are_the_file_bridge_records_with_a_path() {
        let d = oslayer::mkdtemp("e89-unit").unwrap();
        let a = d.join(".fantastic").join(FOLDER).join("agents/file_bridge_one");
        let b = d.join(".fantastic/x/other_two");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("agent.yaml"), "id: file_bridge_one\nhandler_module: file_bridge.tools\nview: folder\npath: src\n").unwrap();
        std::fs::write(b.join("agent.yaml"), "id: other_two\nhandler_module: file_bridge.tools\nview: folder\npath: docs\n").unwrap();
        let ids = view_ids(&d);
        assert_eq!(ids.len(), 1);
        assert_eq!(ids["src"], "file_bridge_one");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_row_selector_is_exact() {
        assert_eq!(row("src"), "document.querySelector('.agent-frame[data-id=\"tree_e89\"]')?.querySelector('.frame-body')?.shadowRoot?.querySelector('.ft-row[data-path=\"src\"]')");
    }
}
