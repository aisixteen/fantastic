//! E45 run_service — the AI starts a web server through an exec agent, reports the port, stops it. — Rust twin of `probe.py` (#779 wave 5a). `test.yaml` still runs the Python probe
//! until the canvas phase validates this one; run it by hand with
//! `fantastic-e2e probe src/tui/e2e/tests/canvas/E45_run_service`.

use fantastic_e2e::browser::rig::{ask, http_get, say, wait_quiet, Rig, DEFAULT_SIZE, FOLDER};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{py_bool};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::json;
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "run_service", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// `(?<!\d)(\d{4,5})(?!\d)`: every digit run of exactly 4 or 5 digits, in order.
fn ports_in(s: &str) -> Vec<u32> {
    let mut out = Vec::new();
    let mut run = String::new();
    for c in s.chars().chain(std::iter::once(' ')) {
        if c.is_ascii_digit() {
            run.push(c);
        } else {
            if (4..=5).contains(&run.len()) {
                out.push(run.parse().expect("digits"));
            }
            run.clear();
        }
    }
    out
}

async fn drive(rig: &mut Rig) -> Result<(String, Option<u32>, bool)> {
    let rp = rig.page(DEFAULT_SIZE.0, DEFAULT_SIZE.1, &[]).await?;
    let total = rig.budget(rig.limits["total_seconds"].as_f64().unwrap_or(0.0), 0.0);
    let quiet = rig.limits["quiet_seconds"].as_f64().unwrap_or(0.0);
    let (_done, said) = ask(
        rig,
        &rp,
        250,
        300,
        "Using the exec agent `svc`, start a web server for the `site` directory on a free port, and tell me the port.",
        total,
        quiet,
    )
    .await?;
    let mut up = None;
    for p in ports_in(&said) {
        if http_get(&format!("http://127.0.0.1:{p}/"), 5.0).await.1.contains("E45-OK") {
            up = Some(p);
            break;
        }
    }
    say(&rp, "Now stop that server.", 0).await?;
    wait_quiet(&rp, rig.budget(rig.limits["total_seconds"].as_f64().unwrap_or(0.0), 0.0), quiet, 0).await?;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let down = match up {
        Some(p) => http_get(&format!("http://127.0.0.1:{p}/"), 3.0).await.0 == 0,
        None => false,
    };
    rig.close_page(rp).await?;
    Ok((said, up, down))
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, true)?;
    if let Some(why) = rig.plug_or_refusal()? {
        return Ok(rig.finish(false, &why));
    }
    rig.build(&[], None).await?;
    let record = rig.plug_record();
    rig.make_home(Some(&record), "plug")?;

    std::fs::create_dir(rig.proj.join("site"))?;
    std::fs::write(rig.proj.join("site").join("index.html"), "<p>E45-OK</p>")?;
    let svc = json!({"id": "svc", "handler_module": "exec_bridge.tools", "parent_id": "canvas_root",
                     "allowed": [r"^python3 -m http\.server [0-9]+ --directory site$"], "cwd": ".", "inherit_env": ["*"]});
    rig.init(&[], &[(FOLDER.to_string(), svc)], false).await?;

    let res = drive(&mut rig).await;
    rig.stop().await;
    let (said, up, down) = res?;
    rig.summary.insert("answer".into(), json!(said));
    rig.summary.insert("port_served".into(), json!(up));
    rig.summary.insert("stopped".into(), json!(down));
    println!("served on {} · stopped after 'stop it': {}", up.map_or("None".to_string(), |p| p.to_string()), py_bool(down));
    Ok(rig.finish(up.is_some() && down, &format!("the reported port served the site: {} · stopped: {}", py_bool(up.is_some()), py_bool(down))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ports_are_four_or_five_digit_runs() {
        assert_eq!(ports_in("port 8123 and 40001, not 123 or 123456 or a1234b"), vec![8123, 40001, 1234]);
        assert_eq!(ports_in("8000"), vec![8000]);
        assert!(ports_in("none").is_empty());
    }
}
