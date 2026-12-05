//! E77 update_reloads — an agent's `update_agent {renderer}` re-renders its frame at once.

use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::time::Instant;

pub const PROBE: Probe = Probe { id: "update_reloads", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// A panel program with no verbs of its own: the renderer is the point.
const IDLE: &str = "import fantastic_agent as fa\n\nfa.serve({})\n";

// what a frame's renderer drew: its shadow root's markup
const SRC: &str = "(id)=>document.querySelector('.agent-frame[data-id='+JSON.stringify(id)+'] .frame-body')?.shadowRoot?.innerHTML||''";
const V2: &str = "renderer_v2.js";

/// The renderer module that draws `mark`.
fn renderer(mark: &str) -> String {
    format!("export function mount(ctx) {{\n  ctx.body.innerHTML = \"<p id=m>{mark}</p>\";\n  return () => {{}};\n}}\n")
}

/// Each panel's own bundle folder (`Rig::panel` seeds `.fantastic/bundles/<name>/`).
fn bundle(cid: &str) -> String {
    format!("e77_{cid}")
}

fn shows(cid: &str, mark: &str) -> String {
    format!("({SRC})({}).includes('{mark}')", serde_json::to_string(cid).unwrap_or_default())
}

async fn run(rig: &mut Rig, r: &mut Vec<(String, bool)>, info: &mut Map<String, Value>) -> Result<()> {
    let pg = rig.page(1400, 900, &[]).await?;
    pg.until(&format!("({SRC})('t1').includes('MARK-v1') && ({SRC})('s1').includes('MARK-v1')"), 20.0).await?;
    // no reload from here on: the page's own navigation count must stay 1
    pg.js("window.__loads = (window.__loads||0) + 1").await?;
    for cid in ["t1", "s1"] {
        std::fs::write(rig.proj.join(".fantastic/bundles").join(bundle(cid)).join(V2), renderer("MARK-v2"))?;
        // the coding agent's call: the new renderer and a new line in the same update (a
        // line the coding agent's leg holds itself: a writer hands out only what it holds)
        let rep = rig.op("kernel", json!({"type": "update_agent", "id": cid, "renderer": V2, "can": {"user": {"call": ["export_subtree"]}}})).await;
        info.insert(format!("{cid}_reply"), rep);
    }
    for cid in ["t1", "s1"] {
        r.push((format!("{cid}: shows the new body at once"), pg.until(&shows(cid, "MARK-v2"), 5.0).await?));
    }
    r.push(("no page reload happened".into(), pg.js("window.__loads === 1").await? == json!(true)));
    let t0 = Instant::now();
    let held = |rig: &Rig| ["t1", "s1"].iter().all(|c| rig.host_record(c).is_some_and(|rec| rec["renderer"] == V2));
    // the record is saved when the file system reports the write under the project's .fantastic
    fantastic_e2e::fswatch::until(&rig.proj.join(".fantastic"), || held(rig), 10.0).await;
    info.insert("saved_after_s".into(), json!((t0.elapsed().as_secs_f64() * 100.0).round() / 100.0));
    let records: Map<String, Value> = ["t1", "s1"].iter().map(|c| ((*c).to_string(), rig.host_record(c).map_or(Value::Null, |rec| rec["renderer"].clone()))).collect();
    r.push(("the record holds the new body".into(), held(rig)));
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
        rig.init(&[], &[], false).await?;
        let v1 = renderer("MARK-v1");
        rig.panel("t1", &bundle("t1"), [100, 100, 340, 240], &v1, "", IDLE, &json!({})).await?;
        rig.panel("s1", &bundle("s1"), [500, 100, 340, 240], &v1, "", IDLE, &json!({})).await?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_renderer_draws_its_mark_in_its_body() {
        let js = renderer("MARK-v2");
        assert!(js.starts_with("export function mount(ctx)"));
        assert!(js.contains("ctx.body.innerHTML = \"<p id=m>MARK-v2</p>\""));
        assert!(shows("t1", "MARK-v2").contains("includes('MARK-v2')"));
        assert!(SRC.contains(".frame-body')?.shadowRoot"));
    }
}
