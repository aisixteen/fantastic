//! E368 tui_channel_view — THE TERMINAL CHANNEL'S OWN VIEW (#1468): see README.
//!
//! Why whole product: the view is served by the bundle, mounted by the page into a cell, and follows a real record.

use fantastic_e2e::browser::canvas::CANVAS;
use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::browser::small_view::{alone, fits, page_reads, pictures, rights_of};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe {
    id: "tui_channel_view",
    endpoints: &[],
    roster: &[],
    run: |ctx| Box::pin(main(ctx)),
};

/// The channel the case plays with, and the shipped one.
const CHANNEL: &str = "channel";
const SHIPPED: &str = "tui";
/// The agent its other line names.
const GARAGE: &str = "canvas_garage";
/// The two sizes of the cell of [`CHANNEL`].
const SMALL: [i64; 4] = [40, 40, 300, 420];
const LARGE: [i64; 4] = [40, 40, 900, 420];

/// The view of `id` comes to show the rights its reflect names now: both, for the run's record.
async fn agrees(rig: &Rig, ui: &Ui<'_>, id: &str) -> Result<(bool, Value)> {
    let own = rig.cell_call(id, json!({"type": "reflect"})).await?;
    let want: Vec<Value> = rights_of(&own)
        .into_iter()
        .map(|(target, call)| json!([target, format!("maycall{}", call.concat())]))
        .collect();
    let want = json!({"count": want.len().to_string(), "rights": want});
    let v = ui.facts(id);
    let drawn = || async {
        let mut rights = Vec::new();
        for target in v.keys("right").await? {
            let said = v.right(&target).text().await?.unwrap_or_default();
            let said: String = said.split_whitespace().collect();
            rights.push(json!([target, said]));
        }
        Ok::<_, fantastic_e2e::Error>(
            json!({"count": v.count("rights").text().await?, "rights": rights}),
        )
    };
    let ok = ui
        .until(15.0, || async { Ok(drawn().await? == want) })
        .await?;
    Ok((ok, json!({"agent": want, "view": drawn().await?})))
}

async fn view(rig: &Rig, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let ui = Ui::new(pg);
    let title = ui.facts(CHANNEL).title();
    ui.expect("the view of the channel", 30.0, || title.present())
        .await?;
    let (ok, seen) = agrees(rig, &ui, CHANNEL).await?;
    r.set(
        "1 the rights, by agent, are the lines of the agent's reflect",
        ok && seen["view"]["count"] == json!("2"),
    );
    info.insert("first".into(), seen);
    let small = fits(&ui, CHANNEL).await?;
    pictures(rig, pg, &ui, CHANNEL, "tui-channel-small").await?;

    pg.js("(window.__same = true)").await?;
    let can = json!({GARAGE: {"call": ["reflect", "state"]}});
    let set = json!({"type": "update_agent", "id": CHANNEL, "can": can});
    let set = rig.page_call(CANVAS, "kernel", set).await?;
    let (ok, seen) = agrees(rig, &ui, CHANNEL).await?;
    let same = pg.js_true("window.__same === true").await?;
    r.set(
        "2 another `can` in the record shows without a reload",
        ok && same && seen["view"]["count"] == json!("1"),
    );
    info.insert("changed".into(), json!({"update": set, "seen": seen}));

    alone(rig, &ui, CHANNEL, LARGE).await?;
    let (ok, _) = agrees(rig, &ui, CHANNEL).await?;
    let large = fits(&ui, CHANNEL).await?;
    pictures(rig, pg, &ui, CHANNEL, "tui-channel-large").await?;
    r.set(
        "3 the large cell says the same, and neither size scrolls sideways",
        ok && small && large,
    );
    info.insert("fits".into(), json!({"small": small, "large": large}));

    // one agent at a time, picked in the list; the compact list has the AI agents only
    ui.canvas().switch("fit").click().await?;
    ui.agents_list().set_full(true).await?;
    let row = ui.agents_list().row(SHIPPED);
    ui.expect("the shipped channel's row", 10.0, || row.present())
        .await?;
    row.eval("(e) => (e.scrollIntoView({block: 'center'}), true)")
        .await?;
    pg.settled().await?;
    ui.agents_list().click(SHIPPED).await?;
    let (ok, seen) = agrees(rig, &ui, SHIPPED).await?;
    r.set(
        "4 the shipped channel opens from the agents list and shows its own rights",
        ok && seen["view"]["count"] != json!("0"),
    );
    info.insert("shipped".into(), seen);

    let errors = page_errors(&pg.logs());
    r.set("5 the page has no error", errors.is_empty());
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
    // lines its canvas may hand out
    let can = json!({"web": {"call": ["reflect"]}, "memory": {"call": ["read", "search"]}});
    let cell = json!({"id": CHANNEL, "handler_module": "tui_channel.tools", "can": can, "x": x, "y": y, "w": w, "h": h});
    rig.seed(CANVAS, &cell).await?;
    // the case changes the lines of its own channel over the page's connection
    rig.stop().await;
    for id in ["web", "canvas_ws"] {
        let mut can = rig.host_record(id).ok_or("no such record")?["can"].clone();
        can[CHANNEL] = json!({"update": ["can"]});
        rig.patch_host_agent(id, &json!({"can": can}))?;
    }
    rig.start().await?;
    reset::hide_except(rig, CANVAS, &[CHANNEL]).await?;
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
