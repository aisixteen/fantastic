//! E43 make_panel — the AI makes a calculator panel; it computes.
//!
//! Why whole product: a real model makes a calculator panel and the page computes in a real browser.

use fantastic_e2e::browser::dev_surface::frame_eval;
use fantastic_e2e::browser::rig::{ask, Rig, DEFAULT_SIZE};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::truthy;
use fantastic_e2e::value::{py_bool};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Value};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "make_panel", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// `(?<![\d.])9(?:\.0+)?(?![\d])` somewhere in `s`: a 9 not glued to a digit or a dot before it,
/// not followed by a digit (a `.0…` tail is then optional).
fn shows_nine(s: &str) -> bool {
    let b = s.as_bytes();
    s.match_indices('9').any(|(i, _)| {
        let before = i == 0 || !(b[i - 1].is_ascii_digit() || b[i - 1] == b'.');
        let after = b.get(i + 1).is_none_or(|c| !c.is_ascii_digit());
        before && after
    })
}

/// The chat's own handler: the AI's cell is no panel it made.
const CHAT: &str = "ai_chat.tools";

/// The canvas's children that draw with a renderer, the chat aside (`canvas_state` cells).
fn made_panels(state: &Value) -> Vec<String> {
    state["cells"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["has_renderer"] == true && c["handler_module"] != CHAT)
        .map(|c| c["id"].as_str().unwrap_or("").to_string())
        .collect()
}

/// A frame's text once it holds the calculator's two inputs.
const FRAME_TEXT: &str = "document.querySelectorAll('input').length>=2 ? document.body.innerText : null";

async fn drive(rig: &mut Rig) -> Result<(String, Vec<String>, Option<String>)> {
    let rp = rig.page(DEFAULT_SIZE.0, DEFAULT_SIZE.1, &[]).await?;
    let total = rig.limits["total_seconds"].as_f64().unwrap_or(0.0);
    let quiet = rig.limits["quiet_seconds"].as_f64().unwrap_or(0.0);
    let (_done, said) = ask(
        rig,
        &rp,
        250,
        300,
        "Make me a small calculator panel next to you: kinetic energy in joules from mass (kg) and speed (m/s).",
        total,
        quiet,
    )
    .await?;
    // the made cells are in the canvas's state once it has applied them: read again at the page's changes
    rp.until_fn(10.0, || async { Ok(!made_panels(&rig.canvas_state("canvas_root").await?).is_empty()) }).await?;
    // the panels made: the canvas's children whose bundle has a renderer (the AI's own chat aside)
    let made = made_panels(&rig.canvas_state("canvas_root").await?);
    let before = frame_eval(&rp, FRAME_TEXT, None).await?;
    // drive it in WHATEVER frame body holds it (each is its own shadow root)
    let drove = frame_eval(
        &rp,
        r#"(()=>{const i=[...document.querySelectorAll('input')]; if(i.length<2) return false;
                const set=(e,v)=>{e.value=v; e.dispatchEvent(new Event('input',{bubbles:true})); e.dispatchEvent(new Event('change',{bubbles:true}))};
                set(i[0],'2'); set(i[1],'3'); const b=document.querySelector('button'); if(b) b.click(); return true})()"#,
        None,
    )
    .await?;
    let mut got = None;
    if drove.iter().any(truthy) {
        // the panel's script answers inside a frame: its text changes from what it was before the click
        rp.until_fn(5.0, || async { Ok(frame_eval(&rp, FRAME_TEXT, None).await? != before) }).await?;
        let texts = frame_eval(&rp, FRAME_TEXT, None).await?;
        got = texts.iter().find(|t| truthy(t)).map(|t| t.as_str().map_or_else(|| t.to_string(), str::to_string));
    }
    rig.close_page(rp).await?;
    Ok((said, made, got))
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, true)?;
    if let Some(why) = rig.plug_or_refusal()? {
        return Ok(rig.finish(false, &why));
    }
    rig.build(&[], None).await?;
    let record = rig.plug_record();
    rig.make_home(Some(&record), "plug")?;
    rig.init(&[], &[], false).await?;

    let res = drive(&mut rig).await;
    rig.stop().await;
    let (said, made, got) = res?;
    rig.summary.insert("answer".into(), json!(said));
    rig.summary.insert("made".into(), json!(made));
    rig.summary.insert("panel_text_after_2kg_3ms".into(), got.as_ref().map_or(Value::Null, |g| json!(g)));
    println!("made {made:?} · panel after m=2, v=3: {:?}", got.as_deref().map(|g| g.chars().take(200).collect::<String>()));
    let ok = !made.is_empty() && got.as_deref().is_some_and(shows_nine);
    Ok(rig.finish(ok, &format!("{} panel(s) made · 2 kg at 3 m/s shows 9 J: {}", made.len(), py_bool(ok))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nine_is_a_whole_number() {
        assert!(shows_nine("Energy: 9 J"));
        assert!(shows_nine("9.0"));
        assert!(shows_nine("E = 9.00 J"));
        assert!(!shows_nine("19 J"));
        assert!(!shows_nine("0.9 J"));
        assert!(!shows_nine("94 J"));
        assert!(!shows_nine(""));
    }

    #[test]
    fn a_made_panel_has_a_renderer_and_is_not_the_chat() {
        let st = json!({"cells": [{"id": "p", "has_renderer": true, "handler_module": "calc_panel"}, {"id": "ai", "has_renderer": true, "handler_module": CHAT},
                                  {"id": "n", "has_renderer": false, "handler_module": "x"}]});
        assert_eq!(made_panels(&st), vec!["p".to_string()]);
    }
}
