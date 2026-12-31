//! E360 file_agent_view — A FILE AGENT'S OWN VIEW (#1460): see README.
//!
//! Why whole product: the view is served by the bundle, mounted by the page into a cell, and follows a real folder.

use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::capture::png;
use fantastic_e2e::cdp::{Page, Rect};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe {
    id: "file_agent_view",
    endpoints: &[],
    roster: &[],
    run: |ctx| Box::pin(main(ctx)),
};

const CANVAS: &str = "canvas_root";
/// The file agent the case plays with, and the one that only reads.
const DOCS: &str = "docs";
const SEALED: &str = "sealed";
/// The two sizes of the cell of [`DOCS`].
const SMALL: [i64; 4] = [40, 40, 300, 560];
const LARGE: [i64; 4] = [40, 40, 900, 560];
/// What the file a click opens says.
const NOTE: &str = "the note a click opens";

/// A folder only [`SEALED`] shows, of one entry more than a folder draws at once.
const MANY: &str = "many";
const MANY_FILES: usize = 201;

/// The folder the agents serve.
fn folder(rig: &Rig) -> Result<()> {
    let at = rig.proj.join("work");
    std::fs::create_dir_all(at.join("guide/more"))?;
    std::fs::create_dir_all(at.join("private"))?;
    std::fs::create_dir_all(at.join(MANY))?;
    for n in 0..MANY_FILES {
        std::fs::write(at.join(MANY).join(format!("{n:03}.txt")), "x\n")?;
    }
    for (path, text) in [
        ("guide/start.md", "# Start\n"),
        ("guide/more/deep.md", "deep\n"),
        ("notes.txt", NOTE),
        ("a file with quite a long name for a narrow cell.txt", "x\n"),
        ("private/hidden.txt", "hidden\n"),
    ] {
        std::fs::write(at.join(path), text)?;
    }
    Ok(())
}

/// The page's leg may ask the project's file agent where a folder is: the line, under its host's cap.
fn page_reads_files(rig: &Rig) -> Result<()> {
    for (id, verbs) in [
        (
            "web",
            json!([
                "reflect",
                "list",
                "read",
                "watch_path",
                "unwatch_path",
                "watch",
                "read_stream"
            ]),
        ),
        ("canvas_ws", json!(["reflect", "list"])),
    ] {
        let mut can = rig.host_record(id).ok_or("no such record")?["can"].clone();
        can["files"] = json!({"call": verbs});
        rig.patch_host_agent(id, &json!({"can": can}))?;
    }
    Ok(())
}

/// The entries of folder `path` as `list` answers them, in the view's order.
async fn listed(rig: &Rig, id: &str, path: &str) -> Result<Vec<String>> {
    let r = rig
        .cell_call(id, json!({"type": "list", "path": path}))
        .await?;
    let files = r["files"]
        .as_array()
        .ok_or_else(|| format!("list {path}: {r}"))?;
    let mut of: Vec<(bool, String)> = files
        .iter()
        .map(|f| {
            (
                f["type"] != "dir",
                f["name"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect();
    of.sort();
    let under = if path == "." {
        String::new()
    } else {
        format!("{path}/")
    };
    Ok(of.into_iter().map(|(_, n)| format!("{under}{n}")).collect())
}

/// What the view of `id` has to say with the folders `open` open, asked of the agent now.
async fn wanted(rig: &Rig, id: &str, open: &[&str]) -> Result<Value> {
    let r = rig
        .cell_call(id, json!({"type": "reflect", "detail": "full"}))
        .await?;
    let allow: Vec<String> = r["tree"]["allow"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|p| {
            if p == "." {
                "the whole folder".to_string()
            } else {
                p.to_string()
            }
        })
        .collect();
    let top = listed(rig, id, ".").await?;
    let count = top.len();
    let mut entries = Vec::new();
    for e in top {
        let inside = if open.contains(&e.as_str()) {
            listed(rig, id, &e).await?
        } else {
            Vec::new()
        };
        entries.push(e);
        entries.extend(inside);
    }
    let root = r["root"].as_str().ok_or_else(|| format!("no root: {r}"))?;
    Ok(json!({
        "title": root.rsplit('/').next(),
        "root": root,
        "allow": allow,
        "access": if r["readonly"] == json!(true) { "Read only" } else { "Read and write" },
        "count": count.to_string(),
        "entries": entries,
    }))
}

/// What the view of `id` says.
async fn drawn(ui: &Ui<'_>, id: &str) -> Result<Value> {
    let v = ui.facts(id);
    let mut allow = v.keys("pill").await?;
    allow.retain(|k| k != "access");
    Ok(json!({
        "title": v.title().text().await?,
        "root": v.fact("root").text().await?,
        "allow": allow,
        "access": v.pill("access").text().await?,
        "count": v.count("entries").text().await?,
        "entries": v.keys("entry").await?,
    }))
}

/// The view of `id` comes to say what the agent answers: both, for the run's record.
async fn agrees(rig: &Rig, ui: &Ui<'_>, id: &str, open: &[&str]) -> Result<(bool, Value)> {
    let want = wanted(rig, id, open).await?;
    let ok = ui
        .until(10.0, || async { Ok(drawn(ui, id).await? == want) })
        .await?;
    Ok((ok, json!({"agent": want, "view": drawn(ui, id).await?})))
}

/// Whether the cell of [`DOCS`] holds its view without a sideways scroll.
async fn fits(ui: &Ui<'_>) -> Result<bool> {
    Ok(ui
        .cell(DOCS)
        .overflows()
        .await?
        .is_some_and(|[across, _]| !across))
}

/// The pictures of the cell at its size now, from its top, in both skins, the pointer away from it.
async fn pictures(rig: &Rig, pg: &Page, ui: &Ui<'_>, size: &str) -> Result<()> {
    ui.facts(DOCS)
        .title()
        .eval("(e) => (e.scrollIntoView({block: 'end'}), true)")
        .await?;
    pg.mouse("mouseMoved", 1390.0, 880.0, 0, 0).await?;
    for skin in ["day", "dark"] {
        let r = rig
            .page_call(
                CANVAS,
                "kernel",
                json!({"type": "update_agent", "id": "skin", "skin": skin}),
            )
            .await?;
        if r.get("error").is_some() {
            return Err(format!("skin {skin}: {r}").into());
        }
        ui.expect(&format!("the {skin} skin"), 10.0, || async {
            Ok(ui.skin().await?.as_deref() == Some(skin))
        })
        .await?;
        pg.settled().await?;
        let Rect { x, y, w, h, .. } = ui
            .cell(DOCS)
            .frame()
            .rect()
            .await?
            .ok_or("no cell to picture")?;
        let shot = pg
            .cdp("Page.captureScreenshot", json!({"format": "png", "clip": {"x": x - 12.0, "y": y - 12.0, "width": w + 24.0, "height": h + 24.0, "scale": 2}}))
            .await?;
        std::fs::write(
            rig.art.join(format!("file-{size}-{skin}.png")),
            png::base64(shot["data"].as_str().unwrap_or_default())?,
        )?;
    }
    Ok(())
}

async fn view(rig: &Rig, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let ui = Ui::new(pg);
    let docs = ui.facts(DOCS);
    let title = docs.title();
    ui.expect("the view of the file agent", 30.0, || title.present())
        .await?;
    let (a, seen) = agrees(rig, &ui, DOCS, &[]).await?;
    let (b, sealed) = agrees(rig, &ui, SEALED, &[]).await?;
    let hidden = seen["view"]["entries"].to_string().contains("private");
    let access = [&seen, &sealed].map(|s| s["view"]["access"].clone());
    info.insert("first".into(), json!([seen, sealed]));
    r.set(
        "1 the folder, the allowed paths, the access and the entries are what the agent answers",
        a && b && !hidden && access == [json!("Read and write"), json!("Read only")],
    );

    let guide = docs.part("entry:guide");
    let mut opened = Vec::new();
    for (by, open) in [("click", true), ("click", false), ("Enter", true)] {
        if by == "click" {
            guide.click().await?;
        } else {
            guide.focus().await?;
            pg.enter().await?;
        }
        let (ok, seen) = agrees(rig, &ui, DOCS, if open { &["guide"] } else { &[] }).await?;
        let says = guide.attr("aria-expanded").await?.as_deref()
            == Some(if open { "true" } else { "false" });
        opened.push(json!({"by": by, "ok": ok && says, "seen": seen}));
    }
    r.set(
        "2 a folder opens and closes in place, by a click and by the keyboard",
        opened.iter().all(|o| o["ok"] == json!(true)),
    );
    info.insert("folders".into(), json!(opened));

    let sealed = ui.facts(SEALED);
    sealed.part("entry:many").click().await?;
    let more = sealed.part("more:many");
    ui.expect("the long folder's button", 10.0, || more.present())
        .await?;
    let first = sealed.keys("entry").await?;
    more.eval("(e) => (e.scrollIntoView({block: 'center'}), true)")
        .await?;
    pg.settled().await?;
    more.click().await?;
    let (all, _) = agrees(rig, &ui, SEALED, &[MANY]).await?;
    r.set(
        "2b a long folder draws its first entries, and the rest by a click",
        !first.contains(&"many/200.txt".to_string()) && all && !more.present().await?,
    );

    let before = reset::children(rig, CANVAS).await?;
    let note = docs.part("entry:notes.txt");
    // a file's row is a button once the page knows where the folder is
    ui.expect("the file's row takes a click", 10.0, || async {
        Ok(note.attr("title").await?.is_some())
    })
    .await?;
    // it stands under the facts and the open folder: scrolled to
    note.eval("(e) => (e.scrollIntoView({block: 'center'}), true)")
        .await?;
    pg.settled().await?;
    note.click().await?;
    let shown = ui
        .until(15.0, || async {
            Ok(ui.preview_showing(NOTE).await?.is_some())
        })
        .await?;
    r.set("3 a click on a file opens it on the canvas", shown);
    reset::delete_new(rig, CANVAS, CANVAS, &before).await?;

    let work = rig.proj.join("work");
    std::fs::write(work.join("guide/new.md"), "new\n")?;
    let (came, _) = agrees(rig, &ui, DOCS, &["guide"]).await?;
    let there = docs.part("entry:guide/new.md").present().await?;
    std::fs::remove_file(work.join("guide/start.md"))?;
    let (went, seen) = agrees(rig, &ui, DOCS, &["guide"]).await?;
    let gone = !docs.part("entry:guide/start.md").present().await?;
    r.set(
        "4 a file made in the open folder shows, a deleted one goes",
        came && there && went && gone,
    );
    info.insert("disk".into(), seen);

    let small = fits(&ui).await?;
    pictures(rig, pg, &ui, "small").await?;
    let set = rig
        .page_call(
            CANVAS,
            "kernel",
            json!({"type": "update_agent", "id": DOCS, "allow": ["guide", "notes.txt", "private"]}),
        )
        .await?;
    let (ok, seen) = agrees(rig, &ui, DOCS, &["guide"]).await?;
    let now = seen["view"]["entries"].to_string();
    r.set(
        "5 another `allow` in the record shows in the facts and the entries",
        set.get("error").is_none() && ok && now.contains("private") && !now.contains("a file with"),
    );
    info.insert("allow".into(), json!({"update": set, "seen": seen}));

    let [x, y, w, h] = LARGE;
    reset::hide_except(rig, CANVAS, &[DOCS]).await?;
    rig.move_cell(CANVAS, DOCS, &json!({"x": x, "y": y, "w": w, "h": h}))
        .await?;
    ui.expect("the large cell", 10.0, || async {
        Ok(ui.cell(DOCS).size().await?.is_some_and(|[w, _]| w > 800.0))
    })
    .await?;
    let (ok, _) = agrees(rig, &ui, DOCS, &["guide"]).await?;
    let large = fits(&ui).await?;
    pictures(rig, pg, &ui, "large").await?;
    r.set(
        "6 the large cell says the same, and neither size scrolls sideways",
        ok && small && large,
    );
    info.insert("fits".into(), json!({"small": small, "large": large}));

    let errors = page_errors(&pg.logs());
    r.set("7 the page has no error", errors.is_empty());
    info.insert("console".into(), json!(errors));
    Ok(())
}

async fn play(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    rig.build(&[], None).await?;
    rig.make_home()?;
    rig.init(&[], &[], false).await?;
    rig.stop().await;
    folder(rig)?;
    page_reads_files(rig)?;
    rig.start().await?;
    let [x, y, w, h] = SMALL;
    let cell = |id: &str, x: i64, w: i64, more: Value| {
        let mut c = json!({"id": id, "handler_module": "file_bridge.tools", "root": "work", "x": x, "y": y, "w": w, "h": h});
        for (k, v) in more.as_object().into_iter().flatten() {
            c[k] = v.clone();
        }
        c
    };
    for c in [
        cell(
            DOCS,
            x,
            w,
            json!({"allow": ["guide", "notes.txt", "a file with quite a long name for a narrow cell.txt"]}),
        ),
        cell(SEALED, 1000, 320, json!({"allow": ["."], "readonly": true})),
    ] {
        let id = c["id"].as_str().unwrap_or_default().to_string();
        rig.seed(CANVAS, &c)
            .await
            .map_err(|e| format!("seed {id}: {e}"))?;
    }
    reset::hide_except(rig, CANVAS, &[DOCS, SEALED]).await?;
    let rp = rig.page(1400, 900, &[]).await?;
    let res = view(rig, &rp, r, info).await;
    reset::clear_page(rig, rp).await?;
    res
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    let (mut r, mut info) = (Checks::new(), Map::new());
    let res = play(&mut rig, &mut r, &mut info).await;
    rig.stop().await;
    if let Err(e) = res {
        r.set(&format!("the run ended: {e}"), false);
    }
    Ok(r.finish(&mut rig, info, 6000))
}
