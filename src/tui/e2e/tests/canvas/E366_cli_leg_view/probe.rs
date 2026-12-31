//! E366 cli_leg_view — THE CODING CLI'S CONNECTION, ITS OWN VIEW (#1466): see README.
//!
//! Why whole product: the view is served by the bundle, mounted by the page into a cell, and follows a real record and
//! the config file the leg writes.

use fantastic_e2e::browser::canvas::CANVAS;
use fantastic_e2e::browser::leg_views::{page_rights, pictures, rights_of, says, sized};
use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::{Rig, FOLDER};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::path::PathBuf;

pub const PROBE: Probe = Probe {
    id: "cli_leg_view",
    endpoints: &[],
    roster: &[],
    run: |ctx| Box::pin(main(ctx)),
};

const LEG: &str = "mcp";
/// The leg's folder on the canvas, and its config in the folder of its file agent.
fn folder(rig: &Rig) -> PathBuf {
    rig.state().join(FOLDER).join("agents").join(LEG)
}
fn config(rig: &Rig) -> PathBuf {
    folder(rig).join("agents/mcp_config/.mcp.json")
}
const SMALL: [i64; 4] = [40, 40, 300, 560];
const LARGE: [i64; 4] = [40, 40, 900, 560];

/// What the view has to say, asked of the agent now.
async fn wanted(rig: &Rig) -> Result<Value> {
    let r = rig
        .cell_call(LEG, json!({"type": "reflect", "detail": "full"}))
        .await?;
    let by = &r["tree"]["children"][0];
    let rights = rights_of(&r["can"]);
    Ok(json!({
        "protocol": format!("MCP {}", r["protocol"].as_str().ok_or_else(|| format!("no protocol: {r}"))?),
        "config": format!("{} in the folder of its agent {}", by["allow"][0].as_str().unwrap_or("?"), by["id"].as_str().unwrap_or("?")),
        "count": rights.as_array().map_or(0, Vec::len).to_string(),
        "rights": rights,
    }))
}

/// The leg's lines set to `can`: the refusal, when it is one.
async fn set(rig: &Rig, can: Value) -> Result<Option<Value>> {
    let r = rig
        .page_call(
            CANVAS,
            "kernel",
            json!({"type": "update_agent", "id": LEG, "can": can}),
        )
        .await?;
    Ok(r.get("error").cloned())
}

/// The config file written as `text`, the leg booted, its lines set to `can`: the view's pill comes to say `pill` (none: it
/// goes).
async fn booted(
    rig: &Rig,
    ui: &Ui<'_>,
    text: &str,
    can: Value,
    pill: Option<&str>,
) -> Result<Value> {
    std::fs::write(config(rig), text)?;
    let boot = rig.cell_call(LEG, json!({"type": "boot"})).await?;
    let refused = set(rig, can).await?;
    let view = ui.facts(LEG);
    let ok = ui
        .until(10.0, || async {
            Ok(view.pill("config").text().await?.as_deref() == pill)
        })
        .await?;
    let why = rig.cell_call(LEG, json!({"type": "reflect"})).await?["mcp_config_error"].clone();
    let said = view.refused().text().await?.unwrap_or_default();
    let told = why
        .as_str()
        .map_or(said.is_empty(), |w| !w.is_empty() && said.contains(w));
    Ok(
        json!({"ok": ok && told && refused.is_none(), "boot": boot, "update": refused, "agent": why, "view": said}),
    )
}

async fn view(rig: &Rig, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let ui = Ui::new(pg);
    let title = ui.facts(LEG).title();
    ui.expect("the view of the connection", 30.0, || title.present())
        .await?;
    let (ok, first) = says(&ui, LEG, &wanted(rig).await?).await?;
    let written = std::fs::read_to_string(config(rig))?;
    let pill = ui.facts(LEG).pill("config").text().await?;
    r.set(
        "1 the protocol, the config file and the rights are what the agent answers",
        ok && first["view"]["count"] == json!("2") && pill.is_none(),
    );
    info.insert("first".into(), first);
    let small = sized(rig, &ui, LEG, SMALL).await?;
    pictures(rig, pg, &ui, LEG, "web-mcp-small").await?;

    let lines = json!({"files": {"call": ["list"]}, "skin": {"update": ["skin"]}, "background": {"update": ["background"]}});
    let refused = set(rig, lines.clone()).await?;
    let (ok, seen) = says(&ui, LEG, &wanted(rig).await?).await?;
    r.set(
        "2 other lines in the record show",
        refused.is_none() && ok && seen["view"]["count"] == json!("3"),
    );
    info.insert("changed".into(), json!({"update": refused, "seen": seen}));

    let broken = booted(
        rig,
        &ui,
        "[]\n",
        json!({"files": {"call": ["list"]}, "skin": {"update": ["skin"]}}),
        Some("Config not written"),
    )
    .await?;
    pictures(rig, pg, &ui, LEG, "web-mcp-refused").await?;
    let right = booted(rig, &ui, &written, lines, None).await?;
    r.set(
        "3 a config the leg could not write is said in its words, and that it is right again",
        broken["ok"] == json!(true) && broken["agent"].is_string() && right["ok"] == json!(true),
    );
    info.insert("config".into(), json!([broken, right]));

    let large = sized(rig, &ui, LEG, LARGE).await?;
    let (ok, _) = says(&ui, LEG, &wanted(rig).await?).await?;
    pictures(rig, pg, &ui, LEG, "web-mcp-large").await?;
    r.set(
        "4 the large cell says the same, and neither size scrolls sideways",
        ok && small && large,
    );
    info.insert("fits".into(), json!({"small": small, "large": large}));

    let errors = page_errors(&pg.logs());
    r.set("5 the page has no error", errors.is_empty());
    info.insert("console".into(), json!(errors));
    Ok(())
}

async fn play(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    rig.build(&[], None).await?;
    rig.make_home()?;
    rig.init(&[], &[], false).await?;
    rig.stop().await;
    // a tree has one such leg: the shipped one is moved onto the canvas, its file agent with it
    std::fs::rename(rig.state().join("agents/web/agents").join(LEG), folder(rig))?;
    // it holds there what the canvas may hand out
    rig.patch_host_agent(LEG, &json!({"can": {
        "files": {"call": ["list", "read"]},
        "canvas_root": {"create": {"who": ["*"], "what": {"file_bridge.tools": {"root": "*", "allow": "*"}}}},
    }}))?;
    page_rights(rig, LEG, &["can"])?;
    rig.start().await?;
    let [x, y, w, h] = SMALL;
    rig.move_cell(CANVAS, LEG, &json!({"x": x, "y": y, "w": w, "h": h}))
        .await?;
    reset::hide_except(rig, CANVAS, &[LEG]).await?;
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
