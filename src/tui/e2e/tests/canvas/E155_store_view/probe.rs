//! E155 store_view — the canvas store view over a real `append` (#505, #508).
//!
//! The view reads `dump` (`tables.rows`) and counts per owner; an `appended` event of the
//! store makes it read again, so rows appended by an agent show with no click.
//!
//! The Rust twin of `probe.py` (#779 wave 5b). `test.yaml` still runs the Python probe
//! until the canvas phase validates this one; run it by hand with
//! `fantastic-e2e probe src/tui/e2e/tests/canvas/E155_store_view`.

use fantastic_e2e::browser::canvas::host_call;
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

/// The distinct owners of a dump's rows, sorted; an owner that is no string reads as empty.
fn owners_of(rows: &[Value]) -> Vec<String> {
    rows.iter()
        .filter(|x| x.is_object())
        .map(|x| x["owner"].as_str().unwrap_or("").to_string())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

async fn body(port: u16, guid: &str, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let placed = host_call(port, &format!("{guid}|view_root"), json!({"type": "place", "backend_id": ID, "x": 40, "y": 40, "width": 520, "height": 360})).await?;
    r.set("0b it is placed", placed.get("placed").is_some());
    r.set("0c the view reads the empty store", until_line(pg, VIEW, |t| t == "no rows yet", 30.0).await?);
    let got = host_call(port, ID, json!({"type": "append", "rows": [{"text": "first e155"}, {"text": "second e155"}]})).await?;
    info.insert("append".into(), got.clone());
    r.set("1 a real append answers appended: 2", got["appended"].as_i64() == Some(2) && got["ids"].as_array().map_or(0, Vec::len) == 2);
    let dump = host_call(port, ID, json!({"type": "dump"})).await?;
    let rows: Vec<Value> = dump["tables"]["rows"].as_array().cloned().unwrap_or_default();
    let owners = owners_of(&rows);
    info.insert("dump_owners".into(), json!(owners));
    info.insert("dump_rows".into(), json!(rows.len()));
    r.set("2 dump answers the rows under tables.rows, each with its owner", rows.len() == 2 && owners.len() == 1 && !owners[0].is_empty());
    let owner = owners.first().cloned().unwrap_or_else(|| "?".to_string());
    r.set("3a the view shows the rows with no click", until_line(pg, VIEW, |t| t == "OWNERS · 1 · 2 rows", 30.0).await?);
    let want = format!("{owner}  2 rows  0 folds");
    r.set("3b the owner's line counts them", until_line(pg, VIEW, |t| t == want, 10.0).await?);
    host_call(port, ID, json!({"type": "append", "rows": [{"text": "third e155"}]})).await?;
    r.set("4 a second append shows by itself", until_line(pg, VIEW, |t| t == "OWNERS · 1 · 3 rows", 30.0).await?);
    shown(info, "view_rows", &lines(pg, VIEW).await?);
    let errs = page_errors(&pg.logs());
    r.set("5 no page error", errs.is_empty());
    info.insert("page_errors".into(), json!(errs));
    Ok(())
}

async fn run(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let guid = rig.page_guid();
    let made = host_call(
        rig.port,
        "kernel",
        json!({"type": "create_agent", "parent_id": "user", "id": ID, "handler_module": "ram_store.tools", "callable_by": {"user": ["append", "dump", "search", "watch"]}}),
    )
    .await?;
    r.set("0a the store is made", made.get("error").is_none());
    let rp = rig.page(1200, 800, &[]).await?;
    let res = body(rig.port, &guid, &rp, r, info).await;
    rig.close_page(rp).await?;
    res
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    rig.init(&[], &[], false).await?;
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
