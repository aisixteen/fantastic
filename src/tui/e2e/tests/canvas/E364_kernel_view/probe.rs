//! E364 kernel_view — THE KERNEL ROOT'S OWN VIEW (#1464): see README.
//!
//! Why whole product: the view is served by the root's bundle, mounted by the page, and follows a real kernel's tree.

use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::capture::png;
use fantastic_e2e::cdp::{Page, Rect};
use fantastic_e2e::oslayer;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

pub const PROBE: Probe = Probe {
    id: "kernel_view",
    endpoints: &[],
    roster: &[],
    run: |ctx| Box::pin(main(ctx)),
};

const CANVAS: &str = "canvas_root";
/// The sub-canvas a new agent is made on (the blueprint's).
const GARAGE: &str = "canvas_garage";
const ROOT: &str = "kernel_state";
/// The cell that shows the root's view.
const PANEL: &str = "kernel_panel";
const NEW: &str = "made_deep";
const NEW_KIND: &str = "exec_bridge.tools";
/// The two sizes of the cell.
const SMALL: [i64; 4] = [40, 40, 300, 640];
const LARGE: [i64; 4] = [40, 40, 900, 640];
/// The root's name and description after the change of its record.
const NAME: &str = "Workshop kernel";
const ABOUT: &str = "Holds the agents of one project";

const PANEL_JS: &str = r#"export function mount(ctx) {
  const el = document.createElement("div");
  el.style.cssText = "position:absolute;inset:0;overflow:auto";
  ctx.body.appendChild(el);
  return ctx.page.mount("kernel_state", el);
}
"#;
/// The panel's program: it answers nothing, only its renderer is shown.
const PANEL_PY: &str = "import fantastic_agent as fa\n\nfa.serve({})\n";

/// The page's leg may read and follow the root: the line, under its host's cap.
fn page_reads_root(rig: &Rig) -> Result<()> {
    for id in ["web", "canvas_ws"] {
        let mut can = rig.host_record(id).ok_or("no such record")?["can"].clone();
        can[ROOT] = json!({"call": ["reflect", "watch"]});
        rig.patch_host_agent(id, &json!({"can": can}))?;
    }
    Ok(())
}

/// How many agents the kernel keeps a record of, the root left out.
fn on_disk(rig: &Rig) -> usize {
    oslayer::walk(&rig.state().join("agents"))
        .into_iter()
        .filter(|f| f.file_name().is_some_and(|n| n == "agent.yaml"))
        .count()
}

fn agents<'a>(node: &'a Value, out: &mut Vec<&'a Value>) {
    for c in node["children"].as_array().into_iter().flatten() {
        out.push(c);
        agents(c, out);
    }
}

/// What the view has to say, asked of the root now.
async fn wanted(rig: &Rig) -> Result<Value> {
    let r = rig
        .cell_call(ROOT, json!({"type": "reflect", "detail": "full"}))
        .await?;
    let mut all = Vec::new();
    agents(&r["tree"], &mut all);
    if all.is_empty() {
        return Err(format!("the root answers no tree: {r}").into());
    }
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    for a in &all {
        *kinds
            .entry(a["handler_module"].as_str().unwrap_or("").to_string())
            .or_default() += 1;
    }
    let folder = all
        .iter()
        .find(|a| a["id"] == r["store_id"])
        .map(|a| a["root"].clone());
    Ok(json!({
        "title": r["display_name"],
        "work": r["workdir"],
        "store": r["memory_store_id"],
        "keeper": r["store_id"],
        "folder": if folder == Some(json!("@state")) { Some(json!("the state folder")) } else { folder },
        "count": all.len().to_string(),
        "kinds": kinds.into_iter().map(|(k, n)| (k, json!(n.to_string()))).collect::<Map<_, _>>(),
    }))
}

/// What the view says.
async fn drawn(ui: &Ui<'_>) -> Result<Value> {
    let v = ui.facts(PANEL);
    let mut kinds = Map::new();
    for k in v.keys("kind").await? {
        let n = v
            .part(&format!("kind:{k}"))
            .part("kind-count")
            .text()
            .await?;
        kinds.insert(k, json!(n));
    }
    kinds.sort_keys();
    Ok(json!({
        "title": v.title().text().await?,
        "work": v.fact("work").text().await?,
        "store": v.fact("store").text().await?,
        "keeper": v.fact("keeper").text().await?,
        "folder": v.fact("folder").text().await?,
        "count": v.count("agents").text().await?,
        "kinds": kinds,
    }))
}

/// The view comes to say what the root answers: both, for the run's record.
async fn agrees(rig: &Rig, ui: &Ui<'_>) -> Result<(bool, Value)> {
    let want = wanted(rig).await?;
    let ok = ui
        .until(15.0, || async { Ok(drawn(ui).await? == want) })
        .await?;
    Ok((ok, json!({"agent": want, "view": drawn(ui).await?})))
}

/// Whether nothing in the view is wider than it.
async fn fits(ui: &Ui<'_>) -> Result<bool> {
    let wide = ui
        .cell(PANEL)
        .part("agent-view")
        .eval("(e) => [e.clientWidth, e.scrollWidth]")
        .await?;
    Ok(wide[0].as_i64().is_some_and(|w| w > 0) && wide[1].as_i64() <= wide[0].as_i64())
}

/// The pictures of the cell at its size now, in both skins, the pointer away from it.
async fn pictures(rig: &Rig, pg: &Page, ui: &Ui<'_>, size: &str) -> Result<()> {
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
            .cell(PANEL)
            .frame()
            .rect()
            .await?
            .ok_or("no cell to picture")?;
        let shot = pg
            .cdp("Page.captureScreenshot", json!({"format": "png", "clip": {"x": x - 12.0, "y": y - 12.0, "width": w + 24.0, "height": h + 24.0, "scale": 2}}))
            .await?;
        std::fs::write(
            rig.art.join(format!("core-{size}-{skin}.png")),
            png::base64(shot["data"].as_str().unwrap_or_default())?,
        )?;
    }
    Ok(())
}

/// The root's record on disk with another name and a description, the host stopped and started again.
async fn rename(rig: &mut Rig) -> Result<()> {
    rig.stop().await;
    let at = rig.state().join("agent.yaml");
    let mut rec: Value = serde_yaml::from_str(&std::fs::read_to_string(&at)?)?;
    rec["display_name"] = json!(NAME);
    rec["description"] = json!(ABOUT);
    std::fs::write(&at, serde_yaml::to_string(&rec)?)?;
    rig.start().await
}

async fn view(
    rig: &mut Rig,
    pg: &Page,
    r: &mut Checks,
    info: &mut Map<String, Value>,
) -> Result<()> {
    let ui = Ui::new(pg);
    let root = ui.facts(PANEL);
    let title = root.title();
    ui.expect("the view of the root", 30.0, || title.present())
        .await?;
    let (ok, seen) = agrees(rig, &ui).await?;
    let disk = on_disk(rig);
    r.set(
        "1 the name, the folders, the store, the records' keeper and the agents by kind are what the root answers",
        ok && seen["view"]["count"] == json!(disk.to_string())
            && ["work", "store", "keeper", "folder"].iter().all(|k| seen["view"][k].is_string()),
    );
    info.insert("first".into(), json!({"seen": seen, "on_disk": disk}));

    // the page is the same one to the end
    pg.js("window.__same_page = true").await?;
    let of_kind =
        |seen: &Value| -> Option<i64> { seen["view"]["kinds"][NEW_KIND].as_str()?.parse().ok() };
    let before = of_kind(&seen).ok_or("no agent of the kind to be made")?;
    let made = rig
        .page_call(CANVAS, GARAGE, json!({"type": "create", "record": {"id": NEW, "handler_module": NEW_KIND}, "meta": {"x": 40, "y": 40, "w": 300, "h": 200}}))
        .await?;
    let (more, seen) = agrees(rig, &ui).await?;
    let gone = rig
        .page_call(CANVAS, GARAGE, json!({"type": "delete", "id": NEW}))
        .await?;
    let (less, after) = agrees(rig, &ui).await?;
    r.set(
        "2 an agent made deep in the tree is counted, a deleted one is not",
        more && less
            && of_kind(&seen) == Some(before + 1)
            && of_kind(&after) == Some(before)
            && [&made, &gone].iter().all(|x| x.get("error").is_none()),
    );
    info.insert(
        "deep".into(),
        json!({"made": made, "seen": seen, "gone": gone, "after": after}),
    );

    let small = fits(&ui).await?;
    pictures(rig, pg, &ui, "small").await?;
    let errors = page_errors(&pg.logs());
    r.set("5 the page has no error", errors.is_empty());
    info.insert("console".into(), json!(errors));

    rename(rig).await?;
    let (ok, seen) = agrees(rig, &ui).await?;
    let same = pg.js_true("window.__same_page === true").await?;
    r.set(
        "3 another name in the root's record shows once the socket is back, on the same page",
        ok && same
            && seen["view"]["title"] == json!(NAME)
            && root.fact("id").text().await? == Some(ROOT.to_string()),
    );
    info.insert("renamed".into(), seen);

    let [x, y, w, h] = LARGE;
    rig.move_cell(CANVAS, PANEL, &json!({"x": x, "y": y, "w": w, "h": h}))
        .await?;
    ui.expect("the large cell", 10.0, || async {
        Ok(ui.cell(PANEL).size().await?.is_some_and(|[w, _]| w > 800.0))
    })
    .await?;
    let (ok, _) = agrees(rig, &ui).await?;
    let large = fits(&ui).await?;
    pictures(rig, pg, &ui, "large").await?;
    r.set(
        "4 the large cell says the same, and neither size scrolls sideways",
        ok && small && large,
    );
    info.insert("fits".into(), json!({"small": small, "large": large}));
    Ok(())
}

async fn play(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    rig.build(&[], None).await?;
    rig.make_home()?;
    rig.init(&[], &[], false).await?;
    rig.stop().await;
    page_reads_root(rig)?;
    rig.panel(PANEL, "kernel", SMALL, PANEL_JS, "", PANEL_PY, &json!({}))
        .await?;
    reset::hide_except(rig, CANVAS, &[PANEL]).await?;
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
