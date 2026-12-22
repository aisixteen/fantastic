//! E55 dev_surface — the AI builds the reflective surface; E56's check scores it.
//!
//! Why whole product: a real model builds the reflective surface in the canvas and E56's reactive check runs it in a real browser.

use fantastic_e2e::browser::dev_surface::{build_argv, exec_record, run_argv, shlex_join, write_project};
use fantastic_e2e::browser::rig::{ask_seeded, exec_line, Rig, FOLDER};
use fantastic_e2e::host::free_port;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "dev_surface", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// The chat's own handler: the AI's cell is not one it made.
const CHAT: &str = "ai_chat.tools";
/// The seeded exec agent: on the canvas before the AI.
const SEEDED: &str = "dev";

/// The cells the AI made: the canvas's children that draw with a renderer, the chat and
/// the seeded `dev` aside (`canvas_state` cells).
fn made_cells(state: &Value) -> Vec<String> {
    state["cells"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["has_renderer"] == true && c["handler_module"] != CHAT && c["id"] != SEEDED)
        .map(|c| c["id"].as_str().unwrap_or("").to_string())
        .collect()
}

async fn drive(rig: &mut Rig, ask_text: &str, port: u16) -> Result<(String, Vec<String>, Map<String, Value>)> {
    let rp = rig.page(1900, 1100, &[]).await?;
    // the AI's time: its limit, less what the reactive checks need (≈130 s)
    let total = rig.limits["total_seconds"].as_f64().unwrap_or(0.0);
    let quiet = rig.limits["quiet_seconds"].as_f64().unwrap_or(0.0);
    let (_done, said) = ask_seeded(&rp, ask_text, total, quiet).await?;
    // the made cells are in the canvas's state once it has applied them: read again at the page's changes
    rp.until_fn(10.0, || async { Ok(!made_cells(&rig.canvas_state("canvas_root").await?).is_empty()) }).await?;
    let made = made_cells(&rig.canvas_state("canvas_root").await?);
    // the AI may leave the app running after its own check: Run is pressed on a stopped app
    Ui::new(&rp).press_panel_button("stop", 2.0).await?;
    let checks = Ui::new(&rp).reactive_check(&rig.proj, port).await?;
    rig.close_page(rp).await?;
    Ok((said, made, checks))
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, true)?;
    if let Some(why) = rig.plug_or_refusal()? {
        return Ok(rig.finish(false, &why));
    }
    rig.build(&[], None).await?;
    rig.make_home()?;

    let port = free_port()?;
    write_project(&rig.proj, "Hello v1")?;
    rig.init_with_chat((250, 300), &json!({SEEDED: exec_line()}), &[], &[(FOLDER.to_string(), exec_record(port))]).await?;
    // the same surface in fewer panels (owner 2026-10-06: less filler, same
    // complexity): buttons drive `dev`, its events update the page by themselves
    let ask_text = format!(
        "Using the exec agent `dev` (it may run exactly `{}` and `{}`), build: a panel with Build, Run and Stop buttons, a live log and a status line (built / running / stopped), and a panel showing the running app — all updating by themselves.",
        shlex_join(&build_argv()),
        shlex_join(&run_argv(port))
    );
    let res = drive(&mut rig, &ask_text, port).await;
    rig.stop().await;
    let (said, made, checks) = res?;
    rig.summary.insert("answer".into(), json!(said));
    rig.summary.insert("made".into(), json!(made));
    rig.summary.insert("checks".into(), Value::Object(checks.clone()));
    println!("made {} cells: {made:?}", made.len());
    println!("reactive checks: {}", Value::Object(checks.clone()));
    let ok = made.len() >= 2 && checks.values().all(fantastic_e2e::value::truthy);
    let marks: Vec<String> = checks.iter().map(|(k, v)| format!("{k}={}", if fantastic_e2e::value::truthy(v) { "✓" } else { "✗" })).collect();
    Ok(rig.finish(ok, &format!("{} cells · {}", made.len(), marks.join(" "))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_made_cell_draws_and_is_neither_the_chat_nor_dev() {
        let st = json!({"cells": [{"id": "ctl", "has_renderer": true, "handler_module": "controls"}, {"id": "dev", "has_renderer": true, "handler_module": "exec_bridge.tools"},
                                  {"id": "ai", "has_renderer": true, "handler_module": CHAT}, {"id": "x", "has_renderer": false, "handler_module": "y"}]});
        assert_eq!(made_cells(&st), vec!["ctl".to_string()]);
    }
}
