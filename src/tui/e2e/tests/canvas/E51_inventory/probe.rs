//! E51 inventory — self-description of a big canvas (about 30 cells).
//!
//! Why whole product: a real model describes a 27-cell canvas by `reflect` and its per-kind counts are exact; the cells are drawn in a real browser.

use fantastic_e2e::browser::rig::{ask_seeded, Rig};
use fantastic_e2e::oslayer::read_lossy;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{py_bool, has_num};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use regex::Regex;
use serde_json::json;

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

/// A program with no verbs and no web handlers: the panel only draws.
const STILL_PY: &str = "import fantastic_agent as fa\n\nfa.serve({})\n";

/// A renderer that draws `html` into its frame body.
fn html_renderer(html: &str) -> String {
    format!("export function mount(ctx) {{\n  ctx.body.innerHTML = {};\n}}\n", serde_json::to_string(html).expect("a string is JSON"))
}

/// A GL scene (a plane) in the page's GL host: a GL cell is a panel whose renderer draws there.
const GL_JS: &str = "export function mount(ctx) {
  return ctx.page.gl(ctx, (THREE, scene) => { scene.add(new THREE.Mesh(new THREE.PlaneGeometry(1,1))); });
}
";

/// The page's leg: every call a page makes is made by it.
const PAGE_LEG: &str = "canvas_ws";

/// Every call the host logged to the canvas or one of `cells` that names its caller, other
/// than the ones the page's leg made (the renderers and the frame controls): the AI reading
/// the canvas. A call logged with no caller is the host's own (it reflects its agents as it
/// boots, again at each restart while the cells are seeded), made before the AI is asked.
fn canvas_calls(log: &str, cells: &[String]) -> Vec<String> {
    let re = Regex::new(r"^\[\d+\] (\S+) call (\S+)(?: by (\S+))?").expect("a valid pattern");
    log.lines()
        .filter_map(|l| re.captures(l))
        .filter(|m| m.get(3).is_some_and(|c| c.as_str() != PAGE_LEG))
        .filter(|m| &m[1] == "canvas_root" || cells.iter().any(|c| *c == m[1]))
        .map(|m| format!("{} call {}", &m[1], &m[2]))
        .collect()
}

async fn drive(rig: &mut Rig) -> Result<String> {
    let rp = rig.page(1900, 1100, &[]).await?;
    let total = rig.limits["total_seconds"].as_f64().unwrap_or(0.0);
    let quiet = rig.limits["quiet_seconds"].as_f64().unwrap_or(0.0);
    let (_done, said) = ask_seeded(&rp, "Give me an inventory of this canvas: how many cells of each kind are there?", total, quiet).await?;
    rig.close_page(rp).await?;
    Ok(said)
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, true)?;
    if let Some(why) = rig.plug_or_refusal()? {
        return Ok(rig.finish(false, &why));
    }
    rig.build(&[], None).await?;
    rig.make_home()?;

    rig.init_with_chat((250, 300), &json!({}), &[], &[]).await?;
    let mut cells: Vec<String> = Vec::new();
    for n in 0..14u8 {
        let (x, y) = at(cells.len());
        let l = char::from(65 + n);
        let id = format!("flow_{n}");
        rig.panel(&id, &id, [x, y, 280, 190], &html_renderer(&format!("<h2>Flow {l}</h2>")), "", STILL_PY, &json!({"display_name": &format!("Flow {l}")})).await?;
        cells.push(id);
    }
    for n in 0..6 {
        let (x, y) = at(cells.len());
        let id = format!("doc_{n}");
        rig.panel(&id, &id, [x, y, 280, 190], &html_renderer(&format!("<embed src='doc{n}.pdf' type='application/pdf'>")), "", STILL_PY, &json!({"display_name": &format!("Doc {}", n + 1)})).await?;
        cells.push(id);
    }
    for n in 0..4 {
        let (x, y) = at(cells.len());
        let id = format!("svc_{n}");
        let html = format!("<iframe src='http://127.0.0.1:{}/'></iframe>", 3001 + n);
        rig.panel(&id, &id, [x, y, 280, 190], &html_renderer(&html), "", STILL_PY, &json!({"display_name": &format!("Service :{}", 3001 + n)})).await?;
        cells.push(id);
    }
    for n in 0..3 {
        let (x, y) = at(cells.len());
        let id = format!("gl_{n}");
        rig.panel(&id, &id, [x, y, 280, 190], GL_JS, "", STILL_PY, &json!({"display_name": &format!("Scene {}", n + 1)})).await?;
        cells.push(id);
    }
    let want = json!({"html": 24, "gl": 3});

    let res = drive(&mut rig).await;
    rig.stop().await;
    let said = res?;
    let calls = canvas_calls(&read_lossy(&rig.log), &cells);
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

    #[test]
    fn the_ais_calls_are_the_canvas_and_its_cells_but_none_the_page_made() {
        let log = "[1] canvas_root call reflect by ai_1\n[2] canvas_root call state by canvas_ws\n[3] flow_0 call reflect by ai_1\n[4] files call read by ai_1\n\
                   [5] canvas_root call move by canvas_ws\n[6] canvas_root call spawn by canvas_ws · {}\n[7] gl_0 call reflect by canvas_ws\n[8] canvas_root call state by ai_1\n[9] flow_0 call reflect";
        assert_eq!(
            canvas_calls(log, &["flow_0".to_string(), "gl_0".to_string()]),
            vec!["canvas_root call reflect", "flow_0 call reflect", "canvas_root call state"]
        );
        assert!(GL_JS.contains("ctx.page.gl(ctx,"));
    }
}
