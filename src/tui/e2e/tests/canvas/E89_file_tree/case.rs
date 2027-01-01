//! E89 file_tree — a live file tree and a read-only previewer (#106). Three cells
//! over the project's own folder: a `file tree`, a preview PINNED to `src/one.txt`,
//! and a preview that FOLLOWS the tree.
//! It runs as a case of E158's group (#925, `E158_sidebar_render/probe.rs`): one host for the
//! group, its cells made by the page's `create` at its start.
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
//! m) the marks and the double-click, pressed (#923): a Shift-click marks the range from the
//!    anchor, a ⌘/Ctrl-click unmarks one row, neither moves the selection; a double-click on a
//!    folder opens it (the bridge holds it) and a second one closes it (the bridge lets go);
//! j) collapsing `src` drops its watch from the bridge;
//! k) once the cells close, the file bridge holds no watch of theirs, except a file or
//!    folder view's own relay (the views outlive the cells, #150);
//! s) a Markdown file's previewer (a view kept hidden until the three cells close): its Source
//!    chip shows the file's source, and pressed again the file rendered (#923);
//! l) deleting the views the probe placed (the canvas's `delete`, as the page deletes a cell)
//!    releases their relays (#157): check 10 exempts their paths, so this one proves the
//!    exemption is not a leak; no page error.
//!
//! The previewer's pager (a file too large to read whole) is its unit test's
//! (`preview_vm.test.js`): a file view cannot list its folder, so the page never learns a
//! file's size and never pages.
//!
//! Thin client: the three cells are file_bridge VIEW agents (`view:
//! folder|file`, `bridge: files`) made under the canvas by the page's `create` with `meta` (the
//! line that create gives a file view on `files` is theirs); each draws with its
//! bundle's renderer in its frame body's shadow root. A cell closes with the canvas's
//! `hide` (the view agent stays, as a view outlived its cell). The canvas holds
//! `list`, `read`, `read_stream` and the watch verbs on `files`, so the previewer here only reads.

use super::{On, Pre};
use fantastic_e2e::browser::page_hook;
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::{with, Rig, FOLDER};
use fantastic_e2e::oslayer;
use fantastic_e2e::ui::tree::Tree;
use fantastic_e2e::ui::Ui;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

const FILE_VERBS: [&str; 6] = ["list", "read", "watch_path", "unwatch_path", "watch", "read_stream"];
const TREE: &str = "tree_e89";
const PIN: &str = "prev_pin";
const FOLLOW: &str = "prev_follow";
const LEAKS: [&str; 6] = ["", ".", "src", "docs", "src/one.txt", "docs/a.md"];
const CANVAS: &str = "canvas_root";
/// A hidden folder view whose page route reads the bridge's held paths (the tree views go).
const SENTINEL: &str = "view_e89_sentinel";
/// A file view of a Markdown file, hidden until the three cells close (check s).
const MD: &str = "prev_md";
/// Its file: in none of the paths checks 10 and 12 watch.
const MD_PATH: &str = "notes.md";
/// File views of a PDF and of a picture, hidden until the Markdown one is (check p).
const PDF: &str = "prev_pdf";
const PDF_PATH: &str = "brief.pdf";
const PDF_BODY: &str = "1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 144]>>endobj\ntrailer<</Root 1 0 R>>\n%%EOF\n";
/// The PDF, about 300 KB: the page reads it in several pieces (#1521), and each line of its filling has its own number, so a
/// piece lost or out of its place is seen.
fn pdf_bytes() -> String {
    let filling: String = (0..30_000).map(|i| format!("%{i:08}\n")).collect();
    format!("%PDF-1.1\n{filling}{PDF_BODY}")
}
const PIC: &str = "prev_pic";
const PIC_PATH: &str = "dot.svg";
const PIC_BYTES: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><circle cx="20" cy="20" r="18" fill="teal"/></svg>"#;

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

/// The paths of every file and folder view record still in the tree: the canvas's, and the
/// web host's own `static_files` of `.` (under the web host since #920).
fn view_paths(proj: &Path) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let all = oslayer::walk(&proj.join(".fantastic").join("agents")).into_iter().filter(|p| p.file_name().is_some_and(|n| n == "agent.yaml"));
    for f in all {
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

async fn run(rig: &mut Rig, r: &mut Pre<'_>, info: &mut Map<String, Value>) -> Result<()> {
    let src = rig.proj.join("src");
    let one = src.join("one.txt");
    let pg = rig.page(1400, 920, &[]).await?;
    let res: Result<()> = async {
        let ui = Ui::new(&pg);
        let tree = ui.tree(TREE);
        // 1 the tree opens: the project's rows
        r.set("1 the tree lists the project (src, docs; never .fantastic)", pg.until_fn(30.0, || async { Ok(tree.lists("src").await? && tree.lists("docs").await? && !tree.lists(".fantastic").await?) }).await?);
        // 2 expand src by its triangle
        tree.toggle("src").await?;
        r.set("2 opening src lists it", pg.until_fn(15.0, || async { tree.lists("src/one.txt").await }).await?);
        // 3 a file made on disk appears, without a reload
        std::fs::write(src.join("new.txt"), "n")?;
        r.set("3 a created file shows without a reload", pg.until_fn(15.0, || async { tree.lists("src/new.txt").await }).await?);
        // 4 the pinned preview follows a change on disk
        r.set("4a the pinned preview shows its file", pg.until_fn(15.0, || async { ui.tree(PIN).preview_has("one").await }).await?);
        std::fs::write(&one, "two")?;
        r.set("4 a modified file updates the pinned preview", pg.until_fn(15.0, || async { ui.tree(PIN).preview_has("two").await }).await?);
        // 5 removed on disk, gone from the tree
        std::fs::remove_file(src.join("new.txt"))?;
        r.set("5 a deleted file leaves the tree", pg.until_fn(15.0, || async { Ok(!tree.lists("src/new.txt").await?) }).await?);
        // 7 an agent row: the canvas's own reflect lists `files`
        r.set("7a the tree lists the canvas's agents (its reflect)", pg.until_fn(20.0, || async { tree.agent_row("files").present().await }).await?);
        r.set("7b the agent row carries a badge", pg.until_fn(10.0, || async { Ok(tree.badge("files").await?.is_some_and(|b| !b.trim().is_empty())) }).await?);
        // i) the filter and the keyboard
        tree.set_filter("one.txt").await?;
        r.set("i1 the filter narrows the loaded tree", pg.until_fn(10.0, || async { Ok(tree.lists("src/one.txt").await? && !tree.lists("docs").await?) }).await?);
        tree.press_key("filter", "ArrowDown").await?;
        // focus inside a shadow root: the root's own activeElement
        r.set("i2 ArrowDown from the filter goes into the tree", pg.until_fn(10.0, || async { tree.list_focused().await }).await?);
        tree.press_key("list", "ArrowDown").await?;
        r.set("i3 an arrow key moves the cursor row", pg.until_fn(10.0, || async { tree.has_cursor().await }).await?);
        tree.set_filter("").await?;
        r.set("i4 clearing the filter shows the tree again", pg.until_fn(10.0, || async { tree.lists("docs").await }).await?);
        // m) the marks and the double-click, pressed as a person does (#923); `src` stays open
        let flagged = |p: &'static str, f: &'static str| { let row = tree.row(p); async move { Tree::has_flag(&row, f).await } };
        tree.row("docs").click().await?;
        let anchored = pg.until_fn(10.0, || async { Ok(flagged("docs", "sel").await? && flagged("docs", "marked").await?) }).await?;
        tree.row("src/one.txt").click_shift().await?;
        let range = pg.until_fn(10.0, || async { Ok(flagged("docs", "marked").await? && flagged("src", "marked").await? && flagged("src/one.txt", "marked").await?) }).await?;
        let kept = flagged("docs", "sel").await? && !flagged("src/one.txt", "sel").await?;
        info.insert("m1_flags".into(), json!({"docs": Tree::flags(&tree.row("docs")).await?, "src": Tree::flags(&tree.row("src")).await?, "src/one.txt": Tree::flags(&tree.row("src/one.txt")).await?}));
        r.set("m1 a Shift-click marks the rows from the anchor to it, and moves no selection", anchored && range && kept);
        Tree::click_row(&tree.row("src"), true).await?;
        let toggled = pg.until_fn(10.0, || async { Ok(!flagged("src", "marked").await? && flagged("docs", "marked").await? && flagged("src/one.txt", "marked").await?) }).await?;
        r.set("m2 a ⌘/Ctrl-click unmarks a marked row alone, and moves no selection", toggled && flagged("docs", "sel").await? && !flagged("src", "sel").await?);
        tree.row("docs").double_click().await?;
        let opened = pg.until_fn(15.0, || async { Ok(tree.lists("docs/a.md").await? && held_paths(rig).await?.iter().any(|p| p == "docs")) }).await?;
        r.set("m3 a double-click on a folder row opens it: it lists docs/a.md, the bridge holds docs", opened);
        tree.row("docs").double_click().await?;
        // the unwatch is asynchronous: the bridge's held paths are read again at each change of the page
        let shut = pg.until_fn(10.0, || async { Ok(!tree.lists("docs/a.md").await? && !held_paths(rig).await?.iter().any(|p| p == "docs")) }).await?;
        r.set("m4 a double-click again closes it: the bridge lets go of docs", shut);
        // j) collapsing src drops its watch
        r.set("j1 src is held while open", held_paths(rig).await?.iter().any(|p| p == "src"));
        tree.toggle("src").await?;
        // the unwatch is asynchronous: the bridge's held paths are read again at each change of the page
        let gone_src = pg.until_fn(10.0, || async { Ok(!held_paths(rig).await?.iter().any(|p| p == "src")) }).await?;
        r.set("j2 collapsing src unwatches it", gone_src);
        // 10 close the cells: no watch of theirs is left on the bridge, but a view's own relay: a
        // file or folder view outlives its cells (#150, "one live object per path"), and its relay
        // lives with it until the view is deleted (`routeOf`), so its path is no leak
        // the follower's view of docs/a.md is written by its agent's writer: wait until the disk shows it
        fantastic_e2e::fswatch::until(&rig.proj, || view_ids(&rig.proj).contains_key("docs/a.md"), 10.0).await;
        // the cells close with the canvas's `hide`: the view agents stay, as views outlived their cells
        for cid in [TREE, PIN, FOLLOW] {
            rig.page_call(CANVAS, CANVAS, json!({"type": "hide", "id": cid})).await?;
        }
        r.set("10a the frames are gone", pg.until_fn(15.0, || closed(&pg, &[TREE, PIN, FOLLOW])).await?);
        let views: BTreeSet<String> = view_ids(&rig.proj).into_keys().collect();
        let leaks: BTreeSet<String> = LEAKS.iter().filter(|p| !views.contains(**p)).map(|p| (*p).to_string()).collect();
        // unmount runs asynchronously: the held paths are read again at each change of the page
        let held = std::sync::Mutex::new(Vec::<String>::new());
        pg.until_fn(10.0, || async {
            let now = held_paths(rig).await?;
            let clean = !now.iter().any(|p| leaks.contains(p));
            *held.lock().expect("lock") = now;
            Ok(clean)
        })
        .await?;
        let held = held.into_inner().expect("lock");
        r.set("10 no watch of the cells' is left", !held.iter().any(|p| leaks.contains(p)));
        info.insert("10_paths".into(), json!(held));
        info.insert("10_views".into(), json!(views));
        // s) the Markdown previewer, shown where the tree was: rendered, then its source, then rendered again
        rig.page_call(CANVAS, CANVAS, json!({"type": "show", "id": MD})).await?;
        let chip = ui.preview_source(MD);
        let rendered = || async { Ok(chip.shown().await? && ui.preview_text(MD).await?.is_none() && ui.cell(MD).text().await?.is_some_and(|t| t.contains("Notes") && t.contains("some text"))) };
        let drawn = pg.until_fn(20.0, rendered).await?;
        r.set("s1 a Markdown file's previewer draws it rendered, with a Source chip", drawn);
        let source = || async { Ok(ui.preview_text(MD).await?.is_some_and(|t| t.contains("# Notes") && t.contains("some *text*"))) };
        let mut ok = drawn;
        if ok {
            chip.click().await?;
            ok = pg.until_fn(10.0, source).await?;
        }
        info.insert("s_source".into(), json!(ui.preview_text(MD).await?));
        r.set("s2 the Source chip shows the file's source", ok);
        if ok {
            chip.click().await?;
            ok = pg.until_fn(10.0, rendered).await?;
        }
        r.set("s3 pressed again, the file rendered again", ok);
        rig.page_call(CANVAS, CANVAS, json!({"type": "hide", "id": MD})).await?;
        pg.until_fn(15.0, || closed(&pg, &[MD])).await?;
        // p) a PDF and a picture, each drawn from its file's own bytes
        for id in [PDF, PIC] {
            rig.page_call(CANVAS, CANVAS, json!({"type": "show", "id": id})).await?;
        }
        let pdf = pdf_bytes();
        let framed = || async {
            Ok(ui.framed_pdfs().await?.iter().any(|f| {
                f["cell"] == PDF && f["b64"].as_str().and_then(fantastic_e2e::value::b64_decode).is_some_and(|b| b == pdf.as_bytes())
            }))
        };
        r.set("p1 a PDF's file view frames the file's own bytes", pg.until_fn(20.0, framed).await?);
        let painted = || async { Ok(ui.painted_pictures(PIC).await? == [PIC_PATH]) };
        r.set("p2 a picture's file view paints it", pg.until_fn(20.0, painted).await?);
        // both rewritten on disk: drawn again from the new bytes, with no reload
        let (pdf, pic) = (pdf.replace("300 144", "200 100"), PIC_BYTES.replace(r#"width="40""#, r#"width="70""#));
        std::fs::write(rig.proj.join(PDF_PATH), &pdf)?;
        std::fs::write(rig.proj.join(PIC_PATH), pic)?;
        let again = || async {
            let framed = ui.framed_pdfs().await?.iter().any(|f| f["cell"] == PDF && f["b64"].as_str().and_then(fantastic_e2e::value::b64_decode).is_some_and(|b| b == pdf.as_bytes()));
            Ok(framed && ui.picture_widths(PIC).await? == [70])
        };
        r.set("p3 the PDF and the picture changed on disk are drawn again", pg.until_fn(20.0, again).await?);
        // a touchpad's pinch zooms the picture, not the page
        let body = ui.cell(PIC).body();
        let looks = || ui.picture_looks(PIC);
        let was = looks().await?.0;
        // #1399: closed to about half the size it opens at: the picture is smaller, still in the middle of its pane; opened
        // again, about as it was (p4 measures from where this one ends)
        body.pinch(0.5).await?;
        let halved = || async { Ok(looks().await.is_ok_and(|(w, page)| w / was > 0.4 && w / was < 0.6 && (page - 1.0).abs() < 1e-9)) };
        let whole = || async { Ok(looks().await.is_ok_and(|(w, page)| w / was > 0.9 && w / was < 1.1 && (page - 1.0).abs() < 1e-9)) };
        let half = pg.until_fn(10.0, halved).await?;
        let mid = ui.picture_place(PIC, 0.5).await?;
        let centred = (mid[1] - 0.5).abs() < 0.02 && (mid[2] - 0.5).abs() < 0.02 && mid[3] == 0.0 && mid[4] == 0.0;
        body.pinch(2.0).await?;
        let back = pg.until_fn(10.0, whole).await?;
        r.set("p4a a pinch closed over the picture draws it smaller than it opens, in the middle of its pane; opened again it is about the size it opened at", half && centred && back);
        info.insert("p4a".into(), json!([was, mid, looks().await?, [half, centred, back]]));
        let was = looks().await?.0;
        body.pinch(2.0).await?;
        let twice = || async { Ok(looks().await.is_ok_and(|(w, page)| (w / was - 2.0).abs() < 0.02 && (page - 1.0).abs() < 1e-9)) };
        r.set("p4 a touchpad's pinch over the picture zooms it, not the page", pg.until_fn(10.0, twice).await?);
        info.insert("p4".into(), json!([was, looks().await?]));
        // #1398: zoomed, the picture is given both its sides and fills that box (fitted into it again, WebKit draws a large one stretched)
        let fit = ui.picture_fit(PIC).await?;
        r.set("p4b the zoomed picture fills the box its zoom gives it", fit == "fill");
        info.insert("p4b".into(), json!(fit));
        // further by the wheel with Ctrl that Chrome makes of a pinch: in the middle until the picture is larger than the pane, which
        // scrolls then, and at a point off it
        let place = || ui.picture_place(PIC, 0.3);
        let near = |a: f64, b: f64, by: f64| (a - b).abs() < by;
        let mut held = place().await?;
        let mut spot = false;
        for (part, turns) in [(0.5, 8), (0.3, 4)] {
            let was = held;
            for _ in 0..turns {
                pg.cdp("Input.dispatchMouseEvent", json!({"type": "mouseWheel", "x": was[5] + part * was[7], "y": was[6] + part * was[8], "deltaX": 0, "deltaY": -22, "modifiers": 2})).await?;
            }
            held = place().await?;
            spot = held[0] > 2.0 * was[0] && near(held[1], was[1], 0.01) && near(held[2], was[2], 0.01) && held[3] > 100.0 && held[4] > 100.0;
            info.insert(format!("p5 {part}"), json!([was, held]));
        }
        r.set("p5 pinched past the pane, the spot of the picture under the pointer stays there", spot);
        // a wider picture written over it
        std::fs::write(rig.proj.join(PIC_PATH), PIC_BYTES.replace(r#"width="40""#, r#"width="84""#))?;
        let kept = || async { Ok(matches!((&held[..5], &place().await?[..5]), (&[w, _, _, left, top], &[now, _, _, l, t]) if near(now / w, 1.2, 0.01) && near(l, left, 1.5) && near(t, top, 1.5))) };
        r.set("p6 the picture changed on disk is drawn at the zoom and the place it has", pg.until_fn(10.0, kept).await?);
        info.insert("p6".into(), json!(place().await?));
        // to twice, then to half the size it opens at
        let pinched = json!([ui.safari_pinch(PDF, &[1.5, 2.0]).await?, ui.safari_pinch(PDF, &[0.5, 0.25]).await?]);
        r.set("p7 Safari's pinch over the PDF draws its viewer larger, or smaller with the room to fill the pane, and is not the page's", pinched == json!([[true, 2, 2, 2], [true, 0.5, 1, 1]]));
        info.insert("p7".into(), pinched);
        for id in [PDF, PIC] {
            rig.page_call(CANVAS, CANVAS, json!({"type": "hide", "id": id})).await?;
        }
        pg.until_fn(15.0, || closed(&pg, &[PDF, PIC])).await?;
        // 12 deleting the three views this probe placed releases their relays (#157). Other views of
        // the same paths (the web host's `static_files` of `.`) keep their own relays: a path one of
        // them still shows is theirs, so only a held path no remaining view shows is a leak.
        let on_disk: Vec<String> = view_records(&rig.proj).iter().filter_map(|f| f.parent().and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned())).collect();
        let placed: Vec<&str> = [TREE, PIN, FOLLOW].into_iter().filter(|c| on_disk.iter().any(|d| d == c)).collect();
        info.insert("12_placed".into(), json!(placed));
        // each deleted as the page deletes a cell: the canvas's `delete` (no restart, which would drop every relay)
        for c in &placed {
            let gone = rig.page_call(CANVAS, CANVAS, json!({"type": "delete", "id": c})).await?;
            if let Some(e) = gone.get("error") {
                return Err(format!("{CANVAS} delete {c}: {e}").into());
            }
        }
        // the views still in the tree are read once the deleted ones' records are off the disk: a
        // deleted view's path is no exemption
        let removed = fantastic_e2e::fswatch::until(
            &rig.proj,
            || {
                let left: Vec<String> = view_records(&rig.proj).iter().filter_map(|f| f.parent().and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned())).collect();
                !placed.iter().any(|c| left.iter().any(|d| d == c))
            },
            10.0,
        )
        .await;
        info.insert("12_removed".into(), json!(removed));
        let alive: BTreeSet<String> = view_paths(&rig.proj);
        let held12 = std::sync::Mutex::new(Vec::<String>::new());
        pg.until_fn(10.0, || async {
            let now = held_paths(rig).await?;
            let clean = !now.iter().any(|p| LEAKS.contains(&p.as_str()) && !alive.contains(p));
            *held12.lock().expect("lock") = now;
            Ok(clean)
        })
        .await?;
        let held12 = held12.into_inner().expect("lock");
        r.set(
            "12 deleting the exempted views releases their relays",
            placed.len() == 3 && removed && !held12.iter().any(|p| LEAKS.contains(&p.as_str()) && !alive.contains(p)),
        );
        info.insert("12_alive".into(), json!(alive));
        info.insert("12_held".into(), json!(held12));
        let errors: Vec<String> = pg.logs().into_iter().filter(|x| !x.contains("WebGL")).take(8).collect();
        r.set("11 no page errors", errors.is_empty());
        info.insert("page_errors".into(), json!(errors));
        Ok(())
    }
    .await;
    // the case's page clears the page's storage as it closes: the next case opens a fresh page
    reset::clear_page(rig, pg).await?;
    res
}

/// THE CASE (#925): its project files written (`docs/a.md` is this case's own), its six views and
/// the sentinel made by the page's `create` (each kept in `made` for the reset), then its play.
///
/// # Errors
/// A create was refused, or a page or a call failed.
pub async fn case(on: On<'_>) -> Result<()> {
    let On { rig, mut r, info, made } = on;
    let (src, docs) = (rig.proj.join("src"), rig.proj.join("docs"));
    std::fs::create_dir_all(&src)?;
    std::fs::create_dir_all(&docs)?;
    std::fs::write(src.join("one.txt"), "one")?;
    std::fs::write(docs.join("a.md"), "# Title\n\nsome *text*\n")?;
    std::fs::write(rig.proj.join(MD_PATH), "# Notes\n\nsome *text*\n")?;
    std::fs::write(rig.proj.join(PDF_PATH), pdf_bytes())?;
    std::fs::write(rig.proj.join(PIC_PATH), PIC_BYTES)?;
    // the cells as the page makes them (its `create`): their line on `files` is the one that create gives a file view
    let at = |rec: Value, x: i64, y: i64, w: i64, h: i64| with(rec, json!({"x": x, "y": y, "w": w, "h": h}));
    let cells = [
        at(cell_rec(TREE, "folder", "."), 40, 60, 320, 600),
        at(cell_rec(PIN, "file", "src/one.txt"), 600, 60, 520, 360),
        at(cell_rec(FOLLOW, "file", "src/one.txt"), 600, 460, 520, 420),
        at(cell_rec(MD, "file", MD_PATH), 40, 60, 520, 400),
        at(cell_rec(PDF, "file", PDF_PATH), 40, 60, 520, 400),
        at(cell_rec(PIC, "file", PIC_PATH), 600, 60, 520, 400),
        // the sentinel view stays hidden: it only carries the page route that reads the held paths
        cell_rec(SENTINEL, "folder", "e89_sentinel"),
    ];
    for c in &cells {
        made.push(reset::create(rig, CANVAS, c).await?);
    }
    rig.page_call(CANVAS, CANVAS, json!({"type": "hide", "id": SENTINEL})).await?;
    // the Markdown, PDF and picture previewers wait hidden until the three cells close (checks s and p)
    for id in [MD, PDF, PIC] {
        rig.page_call(CANVAS, CANVAS, json!({"type": "hide", "id": id})).await?;
    }
    run(rig, &mut r, info).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cell_is_a_view_of_the_files_bridge_with_a_can_line() {
        let c = cell_rec(PIN, "file", "src/one.txt");
        assert_eq!((c["view"].as_str(), c["path"].as_str(), c["bridge"].as_str()), (Some("file"), Some("src/one.txt"), Some("files")));
        assert_eq!(c["can"]["files"]["call"], json!(FILE_VERBS));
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
        // the web host's own folder view is a view of the tree, not of the canvas (#920)
        let w = d.join(".fantastic/agents/web/agents/static_files");
        std::fs::create_dir_all(&w).unwrap();
        std::fs::write(w.join("agent.yaml"), "id: static_files\nhandler_module: file_bridge.tools\nview: folder\npath: .\n").unwrap();
        assert_eq!(view_ids(&d).len(), 1);
        assert_eq!(view_paths(&d), BTreeSet::from([".".to_string(), "src".to_string()]));
        let _ = std::fs::remove_dir_all(&d);
    }
}
