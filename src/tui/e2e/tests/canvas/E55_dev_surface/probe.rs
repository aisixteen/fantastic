//! E55 dev_surface — the AI builds the reflective surface; E56's check scores it.
//!
//! The Rust twin of `probe.py` (#779 wave 5a). `test.yaml` still runs the Python probe
//! until the canvas phase validates this one; run it by hand with
//! `fantastic-e2e probe src/tui/e2e/tests/canvas/E55_dev_surface`.

use fantastic_e2e::browser::dev_surface::{build_argv, exec_record, reactive_check, run_argv, shlex_join, write_project};
use fantastic_e2e::browser::rig::{ask, Rig, FOLDER};
use fantastic_e2e::host::free_port;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "dev_surface", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

async fn drive(rig: &mut Rig, ask_text: &str, port: u16) -> Result<(String, Vec<String>, Map<String, Value>)> {
    let rp = rig.page(1900, 1100, &[]).await?;
    // the AI's time: its limit, less what the reactive checks need (≈130 s)
    let total = rig.budget(rig.limits["total_seconds"].as_f64().unwrap_or(0.0), 150.0);
    let quiet = rig.limits["quiet_seconds"].as_f64().unwrap_or(0.0);
    let (_done, said) = ask(rig, &rp, 250, 300, ask_text, total, quiet).await?;
    tokio::time::sleep(Duration::from_secs(3)).await;
    let made: Vec<String> = rig
        .cells()
        .iter()
        .filter(|c| ["html_agent.ts", "agent_view.ts", "terminal_view.ts"].contains(&c["handler_module"].as_str().unwrap_or("")))
        .map(|c| c["id"].as_str().unwrap_or("").to_string())
        .collect();
    let checks = reactive_check(&rp, &rig.proj, port).await?;
    rig.close_page(rp).await?;
    Ok((said, made, checks))
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, true)?;
    if let Some(why) = rig.plug_or_refusal()? {
        return Ok(rig.finish(false, &why));
    }
    rig.build(&[], None).await?;
    let record = rig.plug_record();
    rig.make_home(Some(&record), "plug")?;

    let port = free_port()?;
    write_project(&rig.proj, "Hello v1")?;
    rig.init(&[], &[(FOLDER.to_string(), exec_record(port))], false).await?;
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
