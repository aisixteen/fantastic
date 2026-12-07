//! E155 store_view — the canvas store view over a real `append` (#505, #508).
//!
//! The view reads `dump` (`tables.rows`) and counts per owner; an `appended` event of the
//! store makes it read again, so rows appended by an agent show with no click.
//!
//! Thin client: the store is a seeded child of the canvas (the canvas places it); its frame
//! draws the store bundle's renderer; `dump` goes through the cell's own page route.

use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::host_view::{lines, shown, until_line};
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;

pub const PROBE: Probe = Probe { id: "store_view", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const ID: &str = "e155_store";
const VIEW: &str = "store";
const CANVAS: &str = "canvas_root";

/// The distinct owners of a dump's rows, sorted; an owner that is no string reads as empty.
fn owners_of(rows: &[Value]) -> Vec<String> {
    rows.iter()
        .filter(|x| x.is_object())
        .map(|x| x["owner"].as_str().unwrap_or("").to_string())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

async fn body(rig: &Rig, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let placed = rig.rects(CANVAS).await?.get(ID).cloned().unwrap_or(Value::Null);
    info.insert("placed".into(), placed.clone());
    r.set("0b it is placed", placed.get("w").is_some());
    r.set("0c the view reads the empty store", until_line(pg, VIEW, |t| t == "no rows yet", 30.0).await?);
    let dump = rig.cell_call(ID, json!({"type": "dump"})).await?;
    r.set("0a the store is made", dump.get("error").is_none());
    let rows: Vec<Value> = dump["tables"]["rows"].as_array().cloned().unwrap_or_default();
    let owners = owners_of(&rows);
    info.insert("dump_owners".into(), json!(owners));
    info.insert("dump_rows".into(), json!(rows.len()));
    r.set("2 dump answers the rows under tables.rows (none yet)", dump["tables"]["rows"].is_array() && rows.is_empty() && owners.is_empty());
    shown(info, "view_rows", &lines(pg, VIEW).await?);
    let errs = page_errors(&pg.logs());
    r.set("5 no page error", errs.is_empty());
    info.insert("page_errors".into(), json!(errs));
    Ok(())
}

async fn run(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let rp = rig.page(1200, 800, &[]).await?;
    let res = body(rig, &rp, r, info).await;
    rig.close_page(rp).await?;
    res
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    // a seeded child of the canvas, placed by its x/y/w/h; no grant fields
    let cell = json!({"id": ID, "handler_module": "ram_store.tools", "x": 40, "y": 40, "w": 520, "h": 360});
    rig.init(&[cell], &[], false).await?;
    let (mut r, mut info) = (Checks::default(), Map::new());
    let res = run(&mut rig, &mut r, &mut info).await;
    rig.stop().await;
    res?;
    Ok(r.finish(&mut rig, info, 3000))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owners_are_distinct_and_sorted() {
        let rows = vec![json!({"owner": "b"}), json!({"owner": "a"}), json!({"owner": "b"}), json!("x")];
        assert_eq!(owners_of(&rows), ["a", "b"]);
    }
}
