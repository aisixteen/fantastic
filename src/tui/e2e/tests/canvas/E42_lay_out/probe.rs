//! E42 lay_out — move cells spatially: slides into one row, in order.
//!
//! Why whole product: a real model moves slide cells with canvas verbs and the cells' positions are read from the canvas's own state.

use fantastic_e2e::browser::rig::{ask_seeded, Rig};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{py_bool};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "lay_out", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// A program with no verbs and no web handlers: the panel only draws.
const STILL_PY: &str = "import fantastic_agent as fa\n\nfa.serve({})\n";

/// A renderer that draws `html` into its frame body.
fn html_renderer(html: &str) -> String {
    format!("export function mount(ctx) {{\n  ctx.body.innerHTML = {};\n}}\n", serde_json::to_string(html).expect("a string is JSON"))
}

async fn drive(rig: &mut Rig) -> Result<((bool, String), Map<String, Value>)> {
    let rp = rig.page(1800, 1000, &[]).await?;
    let total = rig.limits["total_seconds"].as_f64().unwrap_or(0.0);
    let quiet = rig.limits["quiet_seconds"].as_f64().unwrap_or(0.0);
    let r = ask_seeded(&rp, "Put the six slides in one row, in order, left to right.", total, quiet).await?;
    // the canvas applies its children's `agent_updated` after the model's pass ends: each read of
    // its state is asked again at the page's next change, until the six x's rise (10 s is the guard)
    rp.until_fn(10.0, || async {
        let rects = rig.rects("canvas_root").await?;
        let xs: Vec<f64> = (1..=6).map(|n| rects.get(&format!("s{n}")).and_then(|r| r["x"].as_f64()).unwrap_or(f64::NAN)).collect();
        Ok(xs.windows(2).all(|w| w[0] < w[1]))
    })
    .await?;
    // where the cells sit: the canvas's own state, read while the host runs
    let rects = rig.rects("canvas_root").await?;
    rig.close_page(rp).await?;
    Ok((r, rects))
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, true)?;
    if let Some(why) = rig.plug_or_refusal()? {
        return Ok(rig.finish(false, &why));
    }
    rig.build(&[], None).await?;
    let record = rig.plug_record();
    rig.make_home(Some(&record), "plug")?;

    let spots = [(1300, 600), (760, 120), (1120, 380), (820, 700), (1500, 200), (980, 520)];
    let order = [4, 1, 6, 2, 5, 3];
    rig.init_with_chat((250, 300), &json!({}), &[], &[]).await?;
    for (n, (x, y)) in order.iter().zip(spots) {
        let id = format!("s{n}");
        rig.panel(&id, &id, [x, y, 260, 180], &html_renderer(&format!("<h1>Slide {n}</h1>")), "", STILL_PY, &json!({"display_name": format!("Slide {n}")})).await?;
    }

    let res = drive(&mut rig).await;
    rig.stop().await;
    let ((_done, said), rects) = res?;
    let at = |id: &str, k: &str| rects.get(id).and_then(|r| r[k].as_f64()).unwrap_or(0.0);
    let pos: Vec<(String, (f64, f64))> = rects.keys().filter(|id| id.starts_with('s')).map(|id| (id.clone(), (at(id, "x"), at(id, "y")))).collect();
    let get = |n: usize| pos.iter().find(|(id, _)| *id == format!("s{n}")).map_or((0.0, 0.0), |(_, p)| *p);
    let xs: Vec<f64> = (1..=6).map(|n| get(n).0).collect();
    let ys: Vec<f64> = (1..=6).map(|n| get(n).1).collect();
    let in_order = xs.windows(2).all(|w| w[0] < w[1]);
    let spread = ys.iter().cloned().fold(f64::MIN, f64::max) - ys.iter().cloned().fold(f64::MAX, f64::min);
    let one_row = spread <= 180.0;
    let shown: serde_json::Map<String, serde_json::Value> = pos.iter().map(|(id, (x, y))| (id.clone(), json!([x, y]))).collect();
    rig.summary.insert("answer".into(), json!(said));
    rig.summary.insert("positions".into(), json!(shown));
    println!("positions after: {}", serde_json::Value::Object(shown));
    Ok(rig.finish(in_order && one_row, &format!("x strictly increasing 1..6: {} · one row (dy {}): {}", py_bool(in_order), spread, py_bool(one_row))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slide_draws_its_title() {
        assert!(html_renderer("<h1>a \"b\"</h1>").contains(r#"ctx.body.innerHTML = "<h1>a \"b\"</h1>";"#));
    }
}
