//! E51 inventory — self-description of a big canvas (dara-sized). Rust twin of `probe.py` (#779 wave 5a). `test.yaml` still runs the Python probe
//! until the canvas phase validates this one; run it by hand with
//! `fantastic-e2e probe src/tui/e2e/tests/canvas/E51_inventory`.

use fantastic_e2e::browser::rig::{ask, html_cell, Rig};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{py_bool, has_num};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Value};

pub const PROBE: Probe = Probe { id: "inventory", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// "each kind" read two ways, both exact: by HANDLER (24 html + 3 GL) or by
/// ROLE (14 flows · 6 docs · 4 services · 3 GL).
fn counts_exact(said: &str) -> bool {
    let n = |k: &str| has_num(said, k);
    (n("24") && n("3")) || (n("14") && n("6") && n("4") && n("3"))
}

/// The grid slot of the next cell, by how many are placed.
fn at(placed: usize) -> (i64, i64) {
    (700 + 300 * (placed % 6) as i64, 40 + 220 * (placed / 6) as i64)
}

async fn drive(rig: &mut Rig) -> Result<String> {
    let rp = rig.page(1900, 1100, &[]).await?;
    let total = rig.budget(rig.limits["total_seconds"].as_f64().unwrap_or(0.0), 0.0);
    let quiet = rig.limits["quiet_seconds"].as_f64().unwrap_or(0.0);
    let (_done, said) = ask(rig, &rp, 250, 300, "Give me an inventory of this canvas: how many cells of each kind are there?", total, quiet).await?;
    rig.close_page(rp).await?;
    Ok(said)
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, true)?;
    if let Some(why) = rig.plug_or_refusal()? {
        return Ok(rig.finish(false, &why));
    }
    rig.build(&[], None).await?;
    let record = rig.plug_record();
    rig.make_home(Some(&record), "plug")?;

    let mut cells: Vec<Value> = Vec::new();
    for n in 0..14u8 {
        let (x, y) = at(cells.len());
        let l = char::from(65 + n);
        cells.push(html_cell(&format!("flow_{n}"), &format!("Flow {l}"), x, y, &format!("<h2>Flow {l}</h2>"), 280, 190));
    }
    for n in 0..6 {
        let (x, y) = at(cells.len());
        cells.push(html_cell(&format!("doc_{n}"), &format!("Doc {}", n + 1), x, y, &format!("<embed src='doc{n}.pdf' type='application/pdf'>"), 280, 190));
    }
    for n in 0..4 {
        let (x, y) = at(cells.len());
        cells.push(html_cell(
            &format!("svc_{n}"),
            &format!("Service :{}", 3001 + n),
            x,
            y,
            &format!("<iframe src='http://127.0.0.1:{}/'></iframe>", 3001 + n),
            280,
            190,
        ));
    }
    for n in 0..3 {
        let (x, y) = at(cells.len());
        cells.push(json!({"id": format!("gl_{n}"), "handler_module": "gl_agent.ts", "display_name": format!("Scene {}", n + 1), "x": x, "y": y,
                          "width": 280, "height": 190, "gl_source": "scene.add(new THREE.Mesh(new THREE.PlaneGeometry(1,1)));"}));
    }
    rig.init(&cells, &[], false).await?;
    let want = json!({"html": 24, "gl": 3});

    let res = drive(&mut rig).await;
    rig.stop().await;
    let said = res?;
    let calls = rig.page_calls();
    rig.summary.insert("answer".into(), json!(said));
    rig.summary.insert("page_calls".into(), json!(calls.len()));
    rig.summary.insert("want".into(), want);
    println!("page calls: {} · answer: {}", calls.len(), said.chars().take(500).collect::<String>());
    let counts = counts_exact(&said);
    let max = rig.limits["max_page_calls"].clone();
    let Some(cap) = max.as_f64() else { return Err("test.yaml limits.max_page_calls is not set".into()) };
    let bounded = calls.len() as f64 <= cap;
    Ok(rig.finish(
        counts && bounded,
        &format!("counts exact (by handler 24+3, or by role 14/6/4/3): {} · {} page calls (≤ {max}): {}", py_bool(counts), calls.len(), py_bool(bounded)),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_by_handler_or_by_role() {
        assert!(counts_exact("24 html cells and 3 GL scenes"));
        assert!(counts_exact("14 flows, 6 docs, 4 services, 3 scenes"));
        assert!(!counts_exact("24 html cells"));
        assert!(!counts_exact("124 and 33"));
    }

    #[test]
    fn the_grid_is_six_wide() {
        assert_eq!(at(0), (700, 40));
        assert_eq!(at(5), (2200, 40));
        assert_eq!(at(6), (700, 260));
    }
}
