//! E367 canvas_page_view — THE CANVAS PAGE'S OWN VIEW (#1467): see README.
//!
//! Why whole product: the links open real tabs of the served page, and the canvases come and go in a real kernel.

use fantastic_e2e::browser::canvas::CANVAS;
use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::browser::small_view::{alone, fits, page_reads, pictures};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

pub const PROBE: Probe = Probe {
    id: "canvas_page_view",
    endpoints: &[],
    roster: &[],
    run: |ctx| Box::pin(main(ctx)),
};

/// The canvas page agent the case plays with, and the shipped one.
const PAGES: &str = "pages";
const SHIPPED: &str = "canvas_page";
/// The two sizes of the cell of [`PAGES`].
const SMALL: [i64; 4] = [40, 40, 300, 620];
const LARGE: [i64; 4] = [40, 40, 900, 620];
/// The canvas the case makes, and the name it gets later.
const MADE: &str = "canvas_plans";
const RENAMED: &str = "Plans of the week";

fn address(rig: &Rig, id: &str) -> String {
    format!("http://127.0.0.1:{}/{id}/file/index.html", rig.port)
}

/// What the view has to say, asked of the agents now: the address, the files by folder, and of each canvas its name and
/// the address it tells itself, on this page.
async fn wanted(rig: &Rig) -> Result<Value> {
    let r = rig.cell_call(PAGES, json!({"type": "reflect"})).await?;
    let files = r["files"]
        .as_array()
        .ok_or_else(|| format!("no files: {r}"))?;
    let mut folders: BTreeMap<&str, usize> = BTreeMap::new();
    for f in files.iter().filter_map(Value::as_str) {
        if let Some((folder, _)) = f.split_once('/') {
            *folders.entry(folder).or_default() += 1;
        }
    }
    let all = rig.cell_call(CANVAS, json!({"type": "canvases"})).await?;
    let mut canvases = Vec::new();
    for c in all["canvases"]
        .as_array()
        .ok_or_else(|| format!("no canvases: {all}"))?
    {
        let id = c["id"].as_str().unwrap_or_default();
        let own = rig.cell_call(id, json!({"type": "reflect"})).await?;
        let url = own["url"].as_str().unwrap_or_default();
        let here = url.replace(&format!("/{SHIPPED}/"), &format!("/{PAGES}/"));
        canvases.push(json!([id, c["name"], here, c["main"]]));
    }
    let folders: Vec<Value> = folders
        .iter()
        .map(|(f, n)| json!([f, format!("{n} {}", if *n == 1 { "file" } else { "files" })]))
        .collect();
    Ok(json!({
        "address": address(rig, PAGES),
        "files": files.len().to_string(),
        "folders": folders,
        "count": canvases.len().to_string(),
        "canvases": canvases,
    }))
}

/// What the view says.
async fn drawn(ui: &Ui<'_>) -> Result<Value> {
    let v = ui.facts(PAGES);
    let mut folders = Vec::new();
    for key in v.keys("fact").await? {
        if let Some(folder) = key.strip_prefix("folder:") {
            folders.push(json!([folder, v.fact(&key).text().await?]));
        }
    }
    let mut canvases = Vec::new();
    for id in v.keys("canvas").await? {
        let link = v.part(&format!("canvas:{id}"));
        let name = link.part("canvas-name").text().await?;
        let main = link.part("canvas-main").present().await?;
        canvases.push(json!([id, name, link.attr("href").await?, main]));
    }
    Ok(json!({
        "address": v.fact("address").text().await?,
        "files": v.count("files").text().await?,
        "folders": folders,
        "count": v.count("canvases").text().await?,
        "canvases": canvases,
    }))
}

/// The view comes to say what the agents answer: both, for the run's record.
async fn agrees(rig: &Rig, ui: &Ui<'_>) -> Result<(bool, Value)> {
    let want = wanted(rig).await?;
    let ok = ui
        .until(10.0, || async { Ok(drawn(ui).await? == want) })
        .await?;
    Ok((ok, json!({"agent": want, "view": drawn(ui).await?})))
}

/// The tab open at `url`: its target; the tab is closed again.
async fn opened(pg: &Page, url: &str) -> Result<bool> {
    let find = || async {
        let all = pg.cdp("Target.getTargets", json!({})).await?;
        let tabs = all["targetInfos"].as_array().cloned().unwrap_or_default();
        Ok::<_, fantastic_e2e::Error>(
            tabs.into_iter()
                .find(|t| t["type"] == "page" && t["url"] == url)
                .map(|t| t["targetId"].clone()),
        )
    };
    let came = pg
        .until_fn(10.0, || async { Ok(find().await?.is_some()) })
        .await?;
    if let Some(id) = find().await? {
        pg.cdp("Target.closeTarget", json!({"targetId": id}))
            .await?;
    }
    Ok(came)
}

async fn view(rig: &Rig, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let ui = Ui::new(pg);
    let pages = ui.facts(PAGES);
    let title = pages.title();
    ui.expect("the view of the canvas page", 30.0, || title.present())
        .await?;
    let (ok, seen) = agrees(rig, &ui).await?;
    let served = pg
        .js(&format!(
            "fetch({}).then(async (r) => r.status === 200 && (await r.text()).includes('client/boot.js'))",
            json!(address(rig, PAGES))
        ))
        .await?;
    info.insert("first".into(), json!({"seen": seen, "served": served}));
    let links: Vec<(String, String)> = seen["view"]["canvases"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| {
            let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
            (text(&c[0]), text(&c[2]))
        })
        .collect();
    r.set(
        "1 the address, the canvases and the files are what the agents answer, and the address answers",
        ok && served == json!(true) && links.len() == 2,
    );
    let small = fits(&ui, PAGES).await?;
    pictures(rig, pg, &ui, PAGES, "canvas-page-small").await?;

    let mut tabs = Vec::new();
    for (id, url) in &links {
        let link = pages.part(&format!("canvas:{id}"));
        link.eval("(e) => (e.scrollIntoView({block: 'center'}), true)")
            .await?;
        pg.settled().await?;
        link.click().await?;
        tabs.push(json!(["click", url, opened(pg, url).await?]));
    }
    if let Some((id, url)) = links.first() {
        pages.part(&format!("canvas:{id}")).focus().await?;
        pg.enter().await?;
        tabs.push(json!(["Enter", url, opened(pg, url).await?]));
    }
    r.set(
        "2 a click on each link, and Enter on one, opens its canvas in a new tab",
        tabs.len() == 3 && tabs.iter().all(|t| t[2] == json!(true)),
    );
    info.insert("tabs".into(), json!(tabs));

    pg.js("(window.__same = true)").await?;
    let link = pages.part(&format!("canvas:{MADE}"));
    let make = json!({"type": "new_canvas", "name": MADE.trim_start_matches("canvas_")});
    let made = rig.cell_call(CANVAS, make).await?;
    let (came, _) = agrees(rig, &ui).await?;
    let there = link.present().await?;
    let named = rig
        .page_call(
            CANVAS,
            "kernel",
            json!({"type": "update_agent", "id": MADE, "display_name": RENAMED}),
        )
        .await?;
    let (follows, seen) = agrees(rig, &ui).await?;
    let says = link.text().await?.is_some_and(|t| t.contains(RENAMED));
    let gone = rig
        .cell_call(CANVAS, json!({"type": "delete", "id": MADE}))
        .await?;
    let (went, _) = agrees(rig, &ui).await?;
    let left = link.present().await?;
    let same = pg.js_true("window.__same === true").await?;
    r.set(
        "3 a canvas made, named anew and deleted shows without a reload",
        came && there && follows && says && went && !left && same,
    );
    info.insert(
        "changes".into(),
        json!({"made": made, "named": named, "gone": gone, "seen": seen, "steps": [came, there, follows, says, went, !left, same]}),
    );

    alone(rig, &ui, PAGES, LARGE).await?;
    let (ok, _) = agrees(rig, &ui).await?;
    let large = fits(&ui, PAGES).await?;
    pictures(rig, pg, &ui, PAGES, "canvas-page-large").await?;
    r.set(
        "4 the large cell says the same, and neither size scrolls sideways",
        ok && small && large,
    );
    info.insert("fits".into(), json!({"small": small, "large": large}));

    // one agent at a time, picked in the list; the compact list has the AI agents only
    ui.canvas().switch("fit").click().await?;
    ui.agents_list().set_full(true).await?;
    let row = ui.agents_list().row(SHIPPED);
    ui.expect("the shipped agent's row", 10.0, || row.present())
        .await?;
    row.eval("(e) => (e.scrollIntoView({block: 'center'}), true)")
        .await?;
    pg.settled().await?;
    ui.agents_list().click(SHIPPED).await?;
    let at = ui.facts(SHIPPED).fact("address");
    let want = address(rig, SHIPPED);
    let shows = ui
        .until(15.0, || async {
            Ok(at.text().await?.as_deref() == Some(want.as_str()))
        })
        .await?;
    r.set(
        "5 the shipped agent opens from the agents list and shows its address",
        shows,
    );

    let errors = page_errors(&pg.logs());
    r.set("6 the page has no error", errors.is_empty());
    info.insert("console".into(), json!(errors));
    Ok(())
}

async fn play(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    rig.build(&[], None).await?;
    rig.make_home()?;
    rig.lists = true;
    rig.init(&[], &[], false).await?;
    rig.stop().await;
    page_reads(rig, &[SHIPPED])?;
    rig.start().await?;
    let [x, y, w, h] = SMALL;
    let cell = json!({"id": PAGES, "handler_module": "canvas_page.tools", "verbs": {"read_stream": {}}, "x": x, "y": y, "w": w, "h": h});
    rig.seed(CANVAS, &cell).await?;
    reset::hide_except(rig, CANVAS, &[PAGES]).await?;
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
