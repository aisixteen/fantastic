//! E89 file_tree — a live file tree, a previewer and an editor (#106). Three cells
//! over the project's own folder: a `file tree`, a preview PINNED to `src/one.txt`,
//! and a preview that FOLLOWS the tree.
//!
//! a) the tree lists the project; opening `src` lists it;
//! b) a file made on disk appears in the open folder, without a reload;
//! c) a file changed on disk updates the pinned preview;
//! d) a file removed on disk leaves the tree;
//! e) an AI-style `select` (`<guid>|<tree>`) moves the selection, and the follower
//!    renders the Markdown it selects;
//! f) an agent's folder carries its badge; the follower shows its `agent.yaml`, and
//!    its ⇄ chip switches it to the live agent;
//! g) edit and save (⌘S / Ctrl-S): the disk has the new text, another preview of the
//!    file follows it;
//! h) the file changed on disk under unsaved edits: the conflict is shown, NOTHING is
//!    overwritten, `save` is refused as a conflict, and Reload takes the disk's text;
//!    Compare shows `.pv-diff`; Keep mine overwrites the disk with the editor's text;
//! i) the filter narrows the loaded tree, and ↓ from it goes into the tree;
//! j) collapsing `src` drops its watch from the bridge;
//! k) once the cells close, the file bridge holds no watch of theirs, except a file or
//!    folder view's own relay (the views outlive the cells, #150);
//! l) deleting those exempted views releases their relays (#157): check 10 exempts
//!    their paths, so this one proves the exemption is not a leak; no page error.
//!
//! The Rust twin of `probe.py` (#779 wave 5b). `test.yaml` still runs the Python probe
//! until the canvas phase validates this one; run it by hand with
//! `fantastic-e2e probe src/tui/e2e/tests/canvas/E89_file_tree`.

use fantastic_e2e::browser::canvas::host_call;
use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::oslayer;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::{Duration, Instant};

pub const PROBE: Probe = Probe { id: "file_tree", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const FILE_VERBS: [&str; 9] = ["list", "read", "read_stream", "watch_path", "unwatch_path", "write", "edit", "undo", "watch"];
const TREE: &str = "tree_e89";
const PIN: &str = "prev_pin";
const FOLLOW: &str = "prev_follow";
const LEAKS: [&str; 6] = ["", ".", "src", "docs", "src/one.txt", "docs/a.md"];

fn cell_rec(cid: &str, handler: &str, x: i64, y: i64, w: i64, h: i64, extra: Value) -> Value {
    let mut c = json!({"id": cid, "handler_module": handler, "display_name": cid, "can_call": {"files": FILE_VERBS}, "x": x, "y": y, "width": w, "height": h});
    if let (Some(c), Some(e)) = (c.as_object_mut(), extra.as_object()) {
        c.extend(e.clone());
    }
    c
}

/// Every `file_bridge_*/agent.yaml` on the host.
fn view_records(proj: &Path) -> Vec<std::path::PathBuf> {
    oslayer::walk(&proj.join(".fantastic"))
        .into_iter()
        .filter(|p| p.file_name().is_some_and(|n| n == "agent.yaml") && p.parent().and_then(Path::file_name).is_some_and(|n| n.to_string_lossy().starts_with("file_bridge_")))
        .collect()
}

/// The live file and folder views as `{path: id}` (`file_bridge_*`, #150).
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

fn code(cid: &str) -> String {
    format!("{}?.querySelector('.pv-code')?.textContent || ''", frame(cid))
}

fn row(path: &str) -> String {
    format!("{}?.querySelector('.ft-row[data-path=\"{path}\"]')", frame(TREE))
}

async fn disk_is(p: &Path, text: &str, secs: f64) -> bool {
    let end = Instant::now() + Duration::from_secs_f64(secs);
    while Instant::now() < end {
        if p.exists() && std::fs::read_to_string(p).is_ok_and(|t| t == text) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

fn disk(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_default()
}

/// The paths the bridge holds, read through an `unwatch_path` of a path nobody holds.
async fn held_paths(port: u16) -> Result<Vec<String>> {
    let u = host_call(port, "files", json!({"type": "unwatch_path", "path": "e89_sentinel"})).await?;
    Ok(u["paths"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect())
}

async fn type_at_end(pg: &Page, cid: &str, text: &str) -> Result<()> {
    pg.js(&format!("(()=>{{const t={}.querySelector('.pv-input'); t.focus(); t.setSelectionRange(t.value.length, t.value.length);}})()", frame(cid))).await?;
    pg.cdp("Input.insertText", json!({"text": text})).await?;
    Ok(())
}

fn click_chip(cid: &str, label: &str) -> String {
    format!("[...{}.querySelectorAll('.pv-conflict .pv-chip')].find(b=>b.textContent==='{label}')?.click()", frame(cid))
}

fn conflict_shown(cid: &str) -> String {
    format!("{f}?.querySelector('.pv-conflict') && !{f}.querySelector('.pv-conflict').hidden", f = frame(cid))
}

async fn run(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let src = rig.proj.join("src");
    let one = src.join("one.txt");
    let port = rig.port;
    let guid = rig.page_guid();
    let call = |cid: &str, payload: Value| {
        let target = format!("{guid}|{cid}");
        async move { host_call(port, &target, payload).await }
    };
    let pg = rig.page(1400, 920, &[]).await?;
    let res: Result<()> = async {
        let mod_key = if pg.js_true("/Mac|iPhone|iPad/.test(navigator.platform)").await? { 4 } else { 2 };

        // 1 the tree opens: the project's rows
        r.set("1 the tree lists the project (src, docs, .fantastic)", pg.until(&format!("!!{} && !!{} && !!{}", row("src"), row("docs"), row(".fantastic")), 30.0).await?);
        r.set("1b .fantastic is highlighted", pg.js_true(&format!("{}?.classList.contains('fantastic')", row(".fantastic"))).await?);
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
        // 6 an AI-style select
        let a = call(TREE, json!({"type": "select", "path": "docs/a.md"})).await?;
        r.set("6a select replies selected", a["selected"] == "docs/a.md" && a["kind"] == "file");
        info.insert("6_select".into(), a);
        r.set("6b the row is the selection", pg.until(&format!("!!{}?.querySelector('.ft-row.sel[data-path=\"docs/a.md\"]')", frame(TREE)), 10.0).await?);
        r.set("6c the follower renders the Markdown", pg.until(&format!("{}?.querySelector('.pv-md h1')?.textContent === 'Title'", frame(FOLLOW)), 15.0).await?);
        // 7 an agent folder: badge, agent.yaml, then the agent
        let mut sel = Value::Null;
        let end = Instant::now() + Duration::from_secs(30); // the agent folders are read from disk a moment after the tree mounts
        while Instant::now() < end {
            sel = call(TREE, json!({"type": "select", "agent": "files"})).await?;
            if sel.get("selected").is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        r.set("7a select by agent id finds its folder", sel["selected"].as_str().unwrap_or("").ends_with("/files") && sel["agent"] == "files");
        info.insert("7_select_agent".into(), sel);
        r.set(
            "7b the folder row carries a badge",
            pg.until(&format!("({}?.querySelector('.ft-row.agent[data-agent=\"files\"] .gl')?.textContent || '').trim().length > 0", frame(TREE)), 10.0).await?,
        );
        r.set("7c the follower shows the agent's agent.yaml", pg.until(&format!("({}).includes('file_bridge')", code(FOLLOW)), 15.0).await?);
        pg.js(&format!("[...{}.querySelectorAll('.pv-chip')].find(b=>b.textContent.includes('⇄'))?.click()", frame(FOLLOW))).await?;
        r.set(
            "7d the ⇄ chip shows the live agent",
            pg.until(&format!("({}?.querySelector('.reflect-view')?.textContent || '').includes('files')", frame(FOLLOW)), 20.0).await?,
        );
        // 8 edit, type, save
        let e = call(PIN, json!({"type": "edit"})).await?;
        r.set("8a edit replies editing", e["editing"] == "src/one.txt");
        info.insert("8_edit".into(), e);
        r.set("8b the editor opens", pg.until(&format!("!!{}?.querySelector('.pv-input')", frame(PIN)), 10.0).await?);
        type_at_end(&pg, PIN, " three").await?;
        r.set("8c unsaved edits are marked", pg.until(&format!("!!{}?.querySelector('.pv-unsaved')", frame(PIN)), 10.0).await?);
        for typ in ["keyDown", "keyUp"] {
            pg.cdp("Input.dispatchKeyEvent", json!({"type": typ, "key": "s", "code": "KeyS", "windowsVirtualKeyCode": 83, "modifiers": mod_key})).await?;
        }
        let disk_ok = disk_is(&one, "two three", 10.0).await;
        r.set("8 the save reaches the disk", disk_ok);
        // diagnostic only: what the PIN cell shows when the save did not land
        let note = pg.js(&format!("{}?.querySelector('.pv-note')?.textContent || ''", frame(PIN))).await?;
        if disk_ok {
            info.insert("8_note".into(), note);
        } else {
            info.insert("8_note".into(), json!({"dom": note, "save": call(PIN, json!({"type": "save"})).await?}));
        }
        let s = call(TREE, json!({"type": "select", "path": "src/one.txt"})).await?;
        info.insert("8_select".into(), s);
        r.set("8d another preview of the file shows it", pg.until(&format!("({}).includes('two three')", code(FOLLOW)), 15.0).await?);
        info.insert("8d_follow".into(), pg.js(&code(FOLLOW)).await?);
        // 9 a change on disk under unsaved edits: loud, nothing overwritten
        type_at_end(&pg, PIN, " four").await?;
        r.set("9a unsaved again", pg.until(&format!("!!{}?.querySelector('.pv-unsaved')", frame(PIN)), 10.0).await?);
        std::fs::write(&one, "disk wins")?;
        r.set("9b the conflict is shown", pg.until(&conflict_shown(PIN), 15.0).await?);
        r.set("9c nothing was overwritten", disk(&one) == "disk wins");
        let sv = call(PIN, json!({"type": "save"})).await?;
        r.set("9d save is refused as locked", sv["reason"] == "locked");
        info.insert("9_save".into(), sv);
        r.set("9e still nothing overwritten", disk(&one) == "disk wins");
        pg.js(&click_chip(PIN, "Reload")).await?;
        r.set(
            "9 Reload takes the disk's text and clears the banner",
            pg.until(&format!("{f}?.querySelector('.pv-input')?.value === 'disk wins' && {f}.querySelector('.pv-conflict').hidden", f = frame(PIN)), 15.0).await?,
        );
        // 9f Compare, 9g Keep mine
        type_at_end(&pg, PIN, " five").await?;
        r.set("9f unsaved before the next conflict", pg.until(&format!("!!{}?.querySelector('.pv-unsaved')", frame(PIN)), 10.0).await?);
        std::fs::write(&one, "disk two")?;
        r.set("9g the conflict is shown again", pg.until(&conflict_shown(PIN), 15.0).await?);
        pg.js(&click_chip(PIN, "Compare")).await?;
        r.set("9h Compare shows mine and the disk's side by side", pg.until(&format!("!!{}?.querySelector('.pv-diff')", frame(PIN)), 15.0).await?);
        r.set("9i Compare overwrote nothing", disk(&one) == "disk two");
        pg.js(&click_chip(PIN, "Keep mine")).await?;
        r.set("9j Keep mine overwrites the disk with the editor's text", disk_is(&one, "disk wins five", 10.0).await);
        // i) the filter and the keyboard
        pg.js(&format!("(()=>{{const f={}.querySelector('.ft-filter'); f.value='one.txt'; f.dispatchEvent(new Event('input',{{bubbles:true}}));}})()", frame(TREE))).await?;
        r.set("i1 the filter narrows the loaded tree", pg.until(&format!("!!{} && !{}", row("src/one.txt"), row(".fantastic")), 10.0).await?);
        pg.js(&format!("{}.querySelector('.ft-filter').dispatchEvent(new KeyboardEvent('keydown',{{key:'ArrowDown',bubbles:true}}))", frame(TREE))).await?;
        r.set("i2 ArrowDown from the filter goes into the tree", pg.until(&format!("document.activeElement === {}.querySelector('.ft-tree')", frame(TREE)), 10.0).await?);
        pg.js(&format!("{}.querySelector('.ft-tree').dispatchEvent(new KeyboardEvent('keydown',{{key:'ArrowDown',bubbles:true}}))", frame(TREE))).await?;
        r.set("i3 an arrow key moves the cursor row", pg.until(&format!("!!{}.querySelector('.ft-row.cur')", frame(TREE)), 10.0).await?);
        pg.js(&format!("(()=>{{const f={}.querySelector('.ft-filter'); f.value=''; f.dispatchEvent(new Event('input',{{bubbles:true}}));}})()", frame(TREE))).await?;
        r.set("i4 clearing the filter shows the tree again", pg.until(&format!("!!{}", row(".fantastic")), 10.0).await?);
        // j) collapsing src drops its watch
        r.set("j1 src is held while open", held_paths(port).await?.iter().any(|p| p == "src"));
        pg.js(&format!("{}.querySelector('.tw').click()", row("src"))).await?;
        let mut gone_src = false;
        let end = Instant::now() + Duration::from_secs(10); // the unwatch is asynchronous
        while Instant::now() < end {
            if !held_paths(port).await?.iter().any(|p| p == "src") {
                gone_src = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        r.set("j2 collapsing src unwatches it", gone_src);
        // 10 close the cells: no watch of theirs is left on the bridge, but a view's own relay: a
        // file or folder view outlives its cells (#150, "one live object per path"), and its relay
        // lives with it until the view is deleted (`routeOf`), so its path is no leak
        for cid in [TREE, PIN, FOLLOW] {
            call("view_root", json!({"type": "remove", "id": cid})).await?;
        }
        r.set("10a the frames are gone", pg.until(&format!("!{} && !{} && !{}", frame(TREE), frame(PIN), frame(FOLLOW)), 15.0).await?);
        let views: BTreeSet<String> = view_ids(&rig.proj).into_keys().collect();
        let leaks: BTreeSet<String> = LEAKS.iter().filter(|p| !views.contains(**p)).map(|p| (*p).to_string()).collect();
        let mut held: Vec<String> = Vec::new();
        let end = Instant::now() + Duration::from_secs(10); // unmount runs asynchronously
        while Instant::now() < end {
            held = held_paths(port).await?;
            if !held.iter().any(|p| leaks.contains(p)) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        r.set("10 no watch of the cells' is left", !held.iter().any(|p| leaks.contains(p)));
        info.insert("10_paths".into(), json!(held));
        info.insert("10_views".into(), json!(views));
        // 12 deleting the views the check above exempted releases their relays (#157)
        let ids = view_ids(&rig.proj);
        let exempt: Vec<&str> = LEAKS.iter().copied().filter(|p| ids.contains_key(*p)).collect();
        info.insert("12_exempt".into(), json!(exempt));
        for p in &exempt {
            host_call(port, "kernel", json!({"type": "delete_agent", "id": ids[*p]})).await?;
        }
        let mut held12: Vec<String> = Vec::new();
        let end = Instant::now() + Duration::from_secs(10);
        while Instant::now() < end {
            held12 = held_paths(port).await?;
            if !held12.iter().any(|p| exempt.contains(&p.as_str())) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        r.set("12 deleting the exempted views releases their relays", !exempt.is_empty() && !held12.iter().any(|p| exempt.contains(&p.as_str())));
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
        rig.init(
            &[
                cell_rec(TREE, "files_view.ts", 40, 60, 320, 600, json!({})),
                cell_rec(PIN, "preview_view.ts", 600, 60, 520, 360, json!({"pinned": "src/one.txt", "follow": false})),
                cell_rec(FOLLOW, "preview_view.ts", 600, 460, 520, 420, json!({"follow": true})),
            ],
            &[],
            false,
        )
        .await?;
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
    fn a_cell_record_merges_its_extras() {
        let c = cell_rec(PIN, "preview_view.ts", 1, 2, 3, 4, json!({"pinned": "src/one.txt", "follow": false}));
        assert_eq!(c["pinned"], "src/one.txt");
        assert_eq!(c["follow"], false);
        assert_eq!(c["can_call"]["files"].as_array().unwrap().len(), 9);
    }

    #[test]
    fn the_views_are_the_file_bridge_records_with_a_path() {
        let d = oslayer::mkdtemp("e89-unit").unwrap();
        let a = d.join(".fantastic/x/file_bridge_one");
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
    fn the_selectors_are_the_python_ones() {
        assert_eq!(row("src"), "document.querySelector('.agent-frame[data-id=\"tree_e89\"]')?.querySelector('.ft-row[data-path=\"src\"]')");
        assert!(click_chip(PIN, "Reload").contains("b.textContent==='Reload'"));
    }
}
