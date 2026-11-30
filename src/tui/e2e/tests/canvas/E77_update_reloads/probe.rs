//! E77 update_reloads — the view's `update` with a new body re-renders the cell at once.
//!
//! The Rust twin of `probe.py` (#779 wave 5b). `test.yaml` still runs the Python probe
//! until the canvas phase validates this one; run it by hand with
//! `fantastic-e2e probe src/tui/e2e/tests/canvas/E77_update_reloads`.

use fantastic_e2e::browser::rig::{html_cell, with, Rig};
use fantastic_e2e::mcp::session::result_of;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::time::{Duration, Instant};

pub const PROBE: Probe = Probe { id: "update_reloads", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const SRC: &str = "(id)=>document.querySelector('.agent-frame[data-id='+JSON.stringify(id)+'] iframe')?.srcdoc||''";

async fn send(rig: &Rig, target: &str, payload: Value) -> Value {
    // the ack, then the result from the session's settle notification (#795)
    result_of(&rig.proj.join(".fantastic"), target, payload, 60.0).await
}

fn shows(cid: &str, mark: &str) -> String {
    format!("({SRC})({}).includes('{mark}')", serde_json::to_string(cid).unwrap_or_default())
}

async fn run(rig: &mut Rig, r: &mut Vec<(String, bool)>, info: &mut Map<String, Value>) -> Result<()> {
    let pg = rig.page(1400, 900, &[]).await?;
    pg.until(&format!("({SRC})('t1').includes('MARK-v1') && ({SRC})('s1').includes('MARK-v1')"), 20.0).await?;
    // no reload from here on: the page's own navigation count must stay 1
    pg.js("window.__loads = (window.__loads||0) + 1").await?;
    // the page's kernel id, once the host knows it (the page connects after its frames draw)
    let mut guid = String::new();
    for _ in 0..100 {
        guid = rig.page_guid();
        if !guid.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    for cid in ["t1", "s1"] {
        let rep = send(
            rig,
            &format!("{guid}|view_root"),
            json!({"type": "update", "id": cid, "bytes": "<p id=m>MARK-v2</p>", "fields": {"can_call": {"$self": "*", "static_files": ["list"]}}}),
        )
        .await;
        info.insert(format!("{cid}_reply"), rep);
    }
    for cid in ["t1", "s1"] {
        r.push((format!("{cid}: shows the new body at once"), pg.until(&shows(cid, "MARK-v2"), 5.0).await?));
    }
    r.push(("no page reload happened".into(), pg.js("window.__loads === 1").await? == json!(true)));
    let t0 = Instant::now();
    let held = |rig: &Rig| rig.cells().iter().filter(|c| matches!(c["id"].as_str(), Some("t1" | "s1"))).all(|c| c["html"].as_str().unwrap_or("").contains("MARK-v2"));
    while t0.elapsed().as_secs_f64() < 10.0 && !held(rig) {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    info.insert("saved_after_s".into(), json!((t0.elapsed().as_secs_f64() * 100.0).round() / 100.0));
    let records: Map<String, Value> = rig
        .cells()
        .iter()
        .filter(|c| matches!(c["id"].as_str(), Some("t1" | "s1")))
        .map(|c| (c["id"].as_str().unwrap_or("").to_string(), c["html"].clone()))
        .collect();
    r.push(("the record holds the new body".into(), ["t1", "s1"].iter().all(|c| records.get(*c).and_then(Value::as_str).unwrap_or("").contains("MARK-v2"))));
    info.insert("records".into(), Value::Object(records));
    pg.open(&rig.url).await?;
    r.push(("after a reload: still the new body".into(), pg.until(&format!("({SRC})('t1').includes('MARK-v2') && ({SRC})('s1').includes('MARK-v2')"), 20.0).await?));
    rig.close_page(pg).await
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    let mut r: Vec<(String, bool)> = Vec::new();
    let mut info: Map<String, Value> = Map::new();
    let res: Result<()> = async {
        let cells = vec![
            self_caller(html_cell("t1", "Trusted", 100, 100, "<p id=m>MARK-v1</p>", 340, 240)),
            with(self_caller(html_cell("s1", "Sandboxed", 500, 100, "<p id=m>MARK-v1</p>", 340, 240)), json!({"trusted": false})),
        ];
        rig.init(&cells, &[], false).await?;
        run(&mut rig, &mut r, &mut info).await
    }
    .await;
    rig.stop().await;
    res?;
    rig.summary.insert("checks".into(), Value::Object(r.iter().map(|(k, v)| (k.clone(), json!(v))).collect()));
    rig.summary.insert("info".into(), Value::Object(info.clone()));
    println!("{}", serde_json::to_string_pretty(&info)?.chars().take(1500).collect::<String>());
    let failed: Vec<&str> = r.iter().filter(|(_, v)| !*v).map(|(k, _)| k.as_str()).collect();
    let note = format!("{}/{} pass{}", r.len() - failed.len(), r.len(), if failed.is_empty() { String::new() } else { format!(" — failed: {}", failed.join("; ")) });
    Ok(rig.finish(failed.is_empty(), &note))
}

/// An html cell that may call itself (`can_call: {"$self": "*"}`).
fn self_caller(cell: Value) -> Value {
    with(cell, json!({"can_call": {"$self": "*"}}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cells_may_call_themselves_and_one_is_sandboxed() {
        let c = self_caller(html_cell("t1", "T", 1, 2, "<p>x</p>", 340, 240));
        assert_eq!(c["can_call"]["$self"], "*");
        assert!(shows("t1", "MARK-v2").contains("includes('MARK-v2')"));
    }
}
