//! E44 bus_wire — the AI wires cells over the message bus (the generic outputs=>inputs surface); noise stays unwired.
//!
//! Why whole product: a real model wires cells over the message bus and real clicks in a real browser drive the counts.

use fantastic_e2e::browser::rig::{ask_seeded, Rig, AI};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::value::{py_bool};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Value};

pub const PROBE: Probe = Probe { id: "bus_wire", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// A dict of counts printed with single quotes: `{'kick': 1, 'hat': 2}`.
fn py_dict(c: &Value) -> String {
    let m = c.as_object().cloned().unwrap_or_default();
    format!("{{{}}}", m.iter().map(|(k, v)| format!("'{k}': {v}")).collect::<Vec<_>>().join(", "))
}

fn count(c: &Value, k: &str) -> i64 {
    c.get(k).and_then(Value::as_i64).unwrap_or(0)
}

/// A source's renderer (`source.js`): its name and a `hit` button; a click asks its own agent to hit.
fn source_js(name: &str) -> String {
    include_str!("source.js").replace("NAME", name)
}

/// A source's verb `hit` (what its button calls).
const SOURCE_VERBS: &str = "hit: {doc: \"Sends a hit to the mixer as this source. Returns the mixer's answer.\", schema: {type: object, properties: {}, additionalProperties: false}}";

/// A source's program: its `hit` sends `hit` to the mixer AS this agent — its own
/// lines decide (none until the AI wires it).
fn source_py(cid: &str) -> String {
    format!("import fantastic_agent as fa\n\n\ndef hit(p):\n    return fa.send(\"mixer\", {{\"type\": \"hit\", \"from\": \"{cid}\"}})\n\n\nfa.serve({{\"hit\": hit}})\n")
}

/// The mixer's renderer (`mixer.js`): its counts, redrawn on every count it emits.
const MIXER_JS: &str = include_str!("mixer.js");

/// The mixer's verbs: `hit` (what a wired source calls) and `state` (what its renderer reads).
const MIXER_VERBS: &str = "hit: {doc: \"A hit from a source: counts it. Returns {counts}.\", schema: {type: object, properties: {from: {type: string}}, required: [from]}}\n\
state: {doc: \"The counts per source. Returns {counts}.\", schema: {type: object, properties: {}, additionalProperties: false}}";

/// The mixer's program: counts per source; `state` reads them.
const MIXER_PY: &str = "import fantastic_agent as fa

counts = {}


def hit(p):
    counts[p[\"from\"]] = counts.get(p[\"from\"], 0) + 1
    fa.emit({\"type\": \"counts\", \"counts\": counts})
    return {\"counts\": counts}


def state(p):
    return {\"counts\": counts}


fa.serve({\"hit\": hit, \"state\": state})
";

async fn drive(rig: &mut Rig) -> Result<(String, Option<String>)> {
    let rp = rig.page(1800, 1000, &[]).await?;
    let total = rig.limits["total_seconds"].as_f64().unwrap_or(0.0);
    let quiet = rig.limits["quiet_seconds"].as_f64().unwrap_or(0.0);
    let (_done, said) = ask_seeded(&rp, "Wire Kick, Snare and Hat to the Mixer so their hits reach it. Leave Noise unwired.", total, quiet).await?;
    for cid in ["kick", "snare", "hat", "noise"] {
        // the cell's frame has drawn its hit button
        let hit = Ui::new(&rp).cell(cid).guest("hit");
        rp.until_fn(10.0, || async { hit.exists().await }).await?;
        hit.click().await?;
    }
    // the three wired hits are in the mixer's own count (10 s is the guard); the unwired one has no
    // event of its own that says it did NOT arrive (NO EVENT: an absence has no mark): the page's next frames are its turn to
    rp.until_fn(10.0, || async {
        let c = rig.page_call("canvas_root", "mixer", json!({"type": "state"})).await?;
        Ok(c["counts"].as_object().is_some_and(|m| m.len() >= 3))
    })
    .await?;
    rp.frames(12).await?;
    // what reached the mixer: its own count, asked through the canvas
    let counts = rig.page_call("canvas_root", "mixer", json!({"type": "state"})).await?;
    rig.close_page(rp).await?;
    Ok((said, counts.get("counts").filter(|c| c.is_object()).map(Value::to_string)))
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, true)?;
    if let Some(why) = rig.plug_or_refusal()? {
        return Ok(rig.finish(false, &why));
    }
    rig.build(&[], None).await?;
    rig.make_home()?;

    // the AI's lines on the panels it wires: the sources and the mixer
    let panels: Vec<&str> = vec!["kick", "snare", "hat", "noise", "mixer"];
    rig.init_with_chat((250, 300), &json!({}), &[], &[]).await?;
    for (cid, name, x) in [("kick", "Kick", 700), ("snare", "Snare", 950), ("hat", "Hat", 1200), ("noise", "Noise", 1450)] {
        rig.panel(cid, cid, [x, 80, 220, 150], &source_js(name), SOURCE_VERBS, &source_py(cid), &json!({"display_name": name})).await?;
    }
    rig.panel("mixer", "mixer", [1150, 420, 300, 220], MIXER_JS, MIXER_VERBS, MIXER_PY, &json!({"display_name": "Mixer"})).await?;
    // a line names an agent that exists: the chat gets its lines once the panels are made
    rig.stop().await;
    let mut can = rig.host_record(AI).and_then(|r| r["can"].as_object().cloned()).unwrap_or_default();
    can.extend(panels.iter().map(|p| ((*p).to_string(), json!({"call": ["*"]}))));
    rig.patch_host_agent(AI, &json!({"can": can}))?;
    rig.start().await?;

    let res = drive(&mut rig).await;
    rig.stop().await;
    let (said, counts) = res?;
    let c: Value = counts.as_deref().filter(|s| !s.is_empty()).and_then(|s| serde_json::from_str(s).ok()).filter(Value::is_object).unwrap_or_else(|| json!({}));
    rig.summary.insert("answer".into(), json!(said));
    rig.summary.insert("mixer_counts".into(), c.clone());
    println!("mixer counts after one hit each: {}", py_dict(&c));
    let ok = ["kick", "snare", "hat"].iter().all(|k| count(&c, k) >= 1) && count(&c, "noise") == 0;
    Ok(rig.finish(ok, &format!("kick/snare/hat reach the mixer, noise does not: {} ({})", py_bool(ok), py_dict(&c))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_print_with_single_quoted_keys() {
        assert_eq!(py_dict(&json!({"kick": 1, "hat": 2})), "{'kick': 1, 'hat': 2}");
        assert_eq!(py_dict(&json!({})), "{}");
        assert_eq!(count(&json!({"a": 3}), "a"), 3);
        assert_eq!(count(&json!({}), "a"), 0);
    }

    #[test]
    fn a_source_hits_the_mixer_as_itself() {
        let py = source_py("kick");
        assert!(py.contains(r#"fa.send("mixer", {"type": "hit", "from": "kick"})"#), "{py}");
        assert!(py.ends_with("fa.serve({\"hit\": hit})\n") && SOURCE_VERBS.starts_with("hit:"));
        assert!(source_js("Kick").contains("<h2>Kick</h2><button id='hit'>hit</button>"));
        assert!(MIXER_PY.contains("fa.serve({\"hit\": hit, \"state\": state})") && MIXER_VERBS.contains("state:"));
    }
}
