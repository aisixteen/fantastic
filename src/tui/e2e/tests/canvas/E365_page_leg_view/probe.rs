//! E365 page_leg_view — A PAGE CONNECTION'S OWN VIEW (#1465): see README.
//!
//! Why whole product: the view is served by the bundle, mounted by the page into a cell, and follows a real record.

use fantastic_e2e::browser::canvas::CANVAS;
use fantastic_e2e::browser::leg_views::{page_rights, pictures, rights_of, says, sized};
use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe {
    id: "page_leg_view",
    endpoints: &[],
    roster: &[],
    run: |ctx| Box::pin(main(ctx)),
};

/// The connection the case plays with, and the one every page of the shipped tree calls as.
const DESK: &str = "desk";
const SHIPPED: &str = "canvas_ws";
const SMALL: [i64; 4] = [40, 40, 300, 560];
const LARGE: [i64; 4] = [40, 40, 900, 560];

/// What the view of `id` has to say, asked of the agent now.
async fn wanted(rig: &Rig, id: &str) -> Result<Value> {
    let r = rig.cell_call(id, json!({"type": "reflect"})).await?;
    let routes = rig.cell_call(id, json!({"type": "get_routes"})).await?;
    let path = routes["routes"][0]["path"]
        .as_str()
        .ok_or_else(|| format!("{id}: no route: {routes}"))?;
    let rights = rights_of(&r["can"]);
    Ok(json!({
        "address": path,
        "serves": if path.contains('{') { "The page of any agent, by its id" } else { "Pages at this address only" },
        "host": r["parent_id"],
        "count": rights.as_array().map_or(0, Vec::len).to_string(),
        "rights": rights,
    }))
}

async fn view(rig: &Rig, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let ui = Ui::new(pg);
    let title = ui.facts(DESK).title();
    ui.expect("the view of the connection", 30.0, || title.present())
        .await?;
    let (ok, first) = says(&ui, DESK, &wanted(rig, DESK).await?).await?;
    r.set(
        "1 the address, what it serves, the web host and the rights are what the agent answers",
        ok && first["view"]["address"] == json!("/desk/ws") && first["view"]["count"] == json!("3"),
    );
    info.insert("first".into(), first);
    let small = sized(rig, &ui, DESK, SMALL).await?;
    pictures(rig, pg, &ui, DESK, "web-ws-small").await?;

    let set = rig
        .page_call(
            CANVAS,
            "kernel",
            json!({"type": "update_agent", "id": DESK, "route": "/other/ws", "can": {"skin": {"update": ["skin"]}, "background": {"update": ["background"]}}}),
        )
        .await?;
    let (ok, seen) = says(&ui, DESK, &wanted(rig, DESK).await?).await?;
    r.set(
        "2 another address and other lines in the record show",
        set.get("error").is_none()
            && ok
            && seen["view"]["address"] == json!("/other/ws")
            && seen["view"]["count"] == json!("2"),
    );
    info.insert("changed".into(), json!({"update": set, "seen": seen}));

    let large = sized(rig, &ui, DESK, LARGE).await?;
    let (ok, _) = says(&ui, DESK, &wanted(rig, DESK).await?).await?;
    pictures(rig, pg, &ui, DESK, "web-ws-large").await?;
    r.set(
        "3 the large cell says the same, and neither size scrolls sideways",
        ok && small && large,
    );
    info.insert("fits".into(), json!({"small": small, "large": large}));

    ui.canvas().set_view_mode("fit").await?;
    // the kernel's own agents are in the list's full view
    ui.agents_list().set_full(true).await?;
    let row = ui.agents_list().row(SHIPPED);
    ui.expect("the shipped connection's row", 20.0, || row.present())
        .await?;
    row.eval("(e) => (e.scrollIntoView({block: 'center'}), true)")
        .await?;
    pg.settled().await?;
    ui.agents_list().click(SHIPPED).await?;
    let title = ui.facts(SHIPPED).title();
    ui.expect("the view of the shipped connection", 20.0, || {
        title.present()
    })
    .await?;
    let (ok, seen) = says(&ui, SHIPPED, &wanted(rig, SHIPPED).await?).await?;
    pictures(rig, pg, &ui, SHIPPED, "web-ws-shipped").await?;
    r.set(
        "4 the shipped connection, opened from the agents list, says its own address and rights",
        ok && seen["view"]["address"] == json!("/{host_id}/ws"),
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
    rig.view = Some("spatial".into());
    rig.init(&[], &[], false).await?;
    let [x, y, w, h] = SMALL;
    rig.seed(CANVAS, &json!({"id": DESK, "handler_module": "web_ws.tools", "route": "/desk/ws",
        "can": {
            "files": {"call": ["list", "read", "watch_path", "unwatch_path"]},
            "skin": {"update": ["skin"]},
            "canvas_root": {"call": ["*"], "create": {"who": ["*"], "what": {"file_bridge.tools": {"root": "*", "allow": "*"}, "exec_bridge.tools": {"cwd": "*"}}}},
        },
        "x": x, "y": y, "w": w, "h": h}))
        .await?;
    rig.stop().await;
    page_rights(rig, DESK, &["route", "can"])?;
    rig.start().await?;
    reset::hide_except(rig, CANVAS, &[DESK]).await?;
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
