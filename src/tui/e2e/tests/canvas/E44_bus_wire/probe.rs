//! E44 bus_wire — the AI wires cells over the message bus (the generic outputs=>inputs surface); noise stays unwired. — Rust twin of `probe.py` (#779 wave 5a). `test.yaml` still runs the Python probe
//! until the canvas phase validates this one; run it by hand with
//! `fantastic-e2e probe src/tui/e2e/tests/canvas/E44_bus_wire`.

use fantastic_e2e::browser::rig::{ask, html_cell, in_frame, Rig};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{py_bool};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Value};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "bus_wire", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// A dict of counts as Python prints it: `{'kick': 1, 'hat': 2}`.
fn py_dict(c: &Value) -> String {
    let m = c.as_object().cloned().unwrap_or_default();
    format!("{{{}}}", m.iter().map(|(k, v)| format!("'{k}': {v}")).collect::<Vec<_>>().join(", "))
}

fn count(c: &Value, k: &str) -> i64 {
    c.get(k).and_then(Value::as_i64).unwrap_or(0)
}

async fn drive(rig: &mut Rig) -> Result<(String, Option<String>)> {
    let rp = rig.page(1800, 1000, &[]).await?;
    let total = rig.budget(rig.limits["total_seconds"].as_f64().unwrap_or(0.0), 0.0);
    let quiet = rig.limits["quiet_seconds"].as_f64().unwrap_or(0.0);
    let (_done, said) = ask(rig, &rp, 250, 300, "Wire Kick, Snare and Hat to the Mixer so their hits reach it. Leave Noise unwired.", total, quiet).await?;
    tokio::time::sleep(Duration::from_secs(2)).await;
    for cid in ["kick", "snare", "hat", "noise"] {
        in_frame(&rp, cid, "(doc.getElementById('hit')?.click(), true)").await?;
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let counts = in_frame(&rp, "mixer", "doc.getElementById('c').textContent").await?;
    rig.close_page(rp).await?;
    Ok((said, counts.as_str().map(str::to_string)))
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, true)?;
    if let Some(why) = rig.plug_or_refusal()? {
        return Ok(rig.finish(false, &why));
    }
    rig.build(&[], None).await?;
    let record = rig.plug_record();
    rig.make_home(Some(&record), "plug")?;

    let source = |cid: &str, name: &str, x: i64, y: i64| {
        html_cell(
            cid,
            name,
            x,
            y,
            &format!("<h2>{name}</h2><button id='hit' onclick=\"fantastic.emit('mixer',{{type:'hit',from:'{cid}'}})\">hit</button>"),
            220,
            150,
        )
    };
    let mixer = html_cell(
        "mixer",
        "Mixer",
        1150,
        420,
        "<h2>Mixer</h2><pre id='c'>{}</pre><script>const c={};fantastic.onMessage(p=>{if(p&&p.type==='hit'){c[p.from]=(c[p.from]||0)+1;document.getElementById('c').textContent=JSON.stringify(c)}})</script>",
        300,
        220,
    );
    let cells = [
        source("kick", "Kick", 700, 80),
        source("snare", "Snare", 950, 80),
        source("hat", "Hat", 1200, 80),
        source("noise", "Noise", 1450, 80),
        mixer,
    ];
    rig.init(&cells, &[], false).await?;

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
    fn counts_print_like_a_python_dict() {
        assert_eq!(py_dict(&json!({"kick": 1, "hat": 2})), "{'kick': 1, 'hat': 2}");
        assert_eq!(py_dict(&json!({})), "{}");
        assert_eq!(count(&json!({"a": 3}), "a"), 3);
        assert_eq!(count(&json!({}), "a"), 0);
    }
}
