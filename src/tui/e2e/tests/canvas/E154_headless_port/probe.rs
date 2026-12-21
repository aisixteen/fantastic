//! E154 headless_port — #580: `--port` and `--host` with `--headless`; a port-less `web` picks one.
//!
//! Why whole product: real server processes bind the ports `--port` and `--host` name and a port-less `web` picks a free one.
//!
//! One `canvas` run records `web` (and the canvas page it serves). Then, in the same folder:
//! a) `--headless --port N --host 127.0.0.1` (N another port): the recorded `web` serves the page on N and its
//!    record names N.
//! b) `--headless` again, no flags: it serves on N again (the record is reused).
//! c) the recorded `web` loses its `port` (stopped): `--headless` picks a free port, records it and serves on it;
//!    the next `--headless` serves on the same one.
//! d) #1296: each `--headless` start prints `fantastic: the canvas: <url>`, and that URL answers 200 with the page.

use fantastic_e2e::browser::host_proc::Proc;
use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::rig::{http_get, Rig};
use fantastic_e2e::host::free_port;
use fantastic_e2e::oslayer::read_text;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::io::Write;
use std::process::Stdio;
use tokio::process::Command;
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "headless_port", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const PAGE: &str = "/canvas_page/file/index.html";

/// The port the recorded `web` names, when it names one.
fn recorded(web: &std::path::Path) -> Option<u16> {
    let rec: Value = serde_yaml::from_str(&read_text(web).ok()?).ok()?;
    rec.get("port").and_then(Value::as_u64).and_then(|p| u16::try_from(p).ok())
}

/// The URL the last `--headless` start printed (`fantastic: the canvas: <url>`), from the log since its marker.
fn printed(log: &str) -> Option<String> {
    log.rsplit("\n=== headless").next()?.lines().find_map(|l| l.strip_prefix("fantastic: the canvas: ").map(|u| u.trim().to_string()))
}

/// Run `--headless` and wait for the page: on `want`, or on whatever the record then names.
/// Returns (the port that served, whether it served, whether the URL it printed answered 200 with the page).
async fn headless(rig: &Rig, web: &std::path::Path, flags: &[String], want: Option<u16>) -> Result<(Option<u16>, bool, bool)> {
    {
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&rig.log)?;
        writeln!(f, "\n=== headless {}", flags.join(" "))?;
    }
    let out = std::fs::OpenOptions::new().create(true).append(true).open(&rig.log)?;
    let err = out.try_clone()?;
    let mut cmd = Command::new(&rig.binary);
    cmd.arg("--headless").args(flags).current_dir(&rig.proj).envs(rig.env()).stdout(out).stderr(err).stdin(Stdio::null());
    let mut host = Proc::spawn(&mut cmd)?;
    let res = async {
        let watch = fantastic_e2e::fswatch::Watch::tree(&rig.proj.join(".fantastic"));
        for _ in 0..150 {
            if let Some(c) = host.exited() {
                return Err(format!("headless exited {c}: {}", fantastic_e2e::browser::canvas::tail_of(&fantastic_e2e::oslayer::read_lossy(&rig.log), 800)).into());
            }
            if let Some(port) = want.or_else(|| recorded(web)) {
                let (status, body) = http_get(&format!("http://127.0.0.1:{port}{PAGE}"), 5.0).await;
                if status == 200 && body.to_lowercase().contains("<html") {
                    // the announce line is written once the web settled: give it the same bound as the page
                    for _ in 0..50 {
                        if let Some(url) = printed(&fantastic_e2e::oslayer::read_lossy(&rig.log)) {
                            // the URL names the port that served, not only some live page
                            let on_port = url.contains(&format!(":{port}/"));
                            let (status, body) = http_get(&url, 5.0).await;
                            return Ok((Some(port), true, on_port && status == 200 && body.to_lowercase().contains("<html")));
                        }
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                    return Ok((Some(port), true, false));
                }
            }
            // the host's record lands in its folder: the file system's events wake the next read (200 ms bounds a silent start)
            let _ = tokio::time::timeout(Duration::from_millis(200), watch.event()).await;
        }
        Ok((want.or_else(|| recorded(web)), false, false))
    }
    .await;
    host.stop().await;
    res
}

async fn run(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let web = rig.proj.join(".fantastic").join("agents").join("web").join("agent.yaml");
    // the first `canvas` records `web` and the canvas page
    rig.start().await?;
    rig.stop().await;
    let first = rig.port;
    let n = free_port()?;
    info.insert("canvas_port".into(), json!(first));
    info.insert("N".into(), json!(n));
    // a) the flags move the recorded web onto N
    let (got, served, url_a) = headless(rig, &web, &["--port".into(), n.to_string(), "--host".into(), "127.0.0.1".into()], Some(n)).await?;
    r.set("a1 --headless --port N --host 127.0.0.1 serves the recorded web's page on N", served && got == Some(n));
    r.set("a2 the record names N", recorded(&web) == Some(n));
    // b) a restart without flags reuses N
    let (got, served, url_b) = headless(rig, &web, &[], None).await?;
    r.set("b1 a restart with no flags serves on N again", served && got == Some(n));
    r.set("b2 the record still names N", recorded(&web) == Some(n));
    // c) a web with no port picks a free one, once
    let mut rec: Value = serde_yaml::from_str(&read_text(&web)?)?;
    if let Some(o) = rec.as_object_mut() {
        o.remove("port");
    }
    std::fs::write(&web, serde_yaml::to_string(&rec)?)?;
    let (got, served, url_c1) = headless(rig, &web, &[], None).await?;
    let picked = recorded(&web);
    info.insert("picked".into(), json!(picked));
    r.set("c1 a port-less web picks a port, records it and serves on it", served && picked.is_some() && got == picked);
    let (got2, served2, url_c2) = headless(rig, &web, &[], None).await?;
    r.set("c2 the next start reuses the picked port", served2 && got2 == picked && recorded(&web) == picked);
    // d) every start above printed its page's URL, and it answered 200
    r.set("d1 each --headless start prints the canvas page's URL, and it answers 200", url_a && url_b && url_c1 && url_c2);
    Ok(())
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home()?;
    let (mut r, mut info) = (Checks::default(), Map::new());
    let res = run(&mut rig, &mut r, &mut info).await;
    rig.stop().await;
    res?;
    rig.summary.insert("checks".into(), r.to_value());
    rig.summary.insert("info".into(), Value::Object(info));
    Ok(rig.finish(r.all(), &r.note_all()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_recorded_port_is_read_from_the_web_record() {
        let d = fantastic_e2e::oslayer::mkdtemp("e154-").unwrap();
        let f = d.join("agent.yaml");
        std::fs::write(&f, "id: web\nport: 4321\n").unwrap();
        assert_eq!(recorded(&f), Some(4321));
        std::fs::write(&f, "id: web\n").unwrap();
        assert_eq!(recorded(&f), None);
        assert_eq!(recorded(&d.join("none.yaml")), None);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_printed_url_is_the_last_headless_starts() {
        let log = "=== start\nfantastic: the canvas: http://127.0.0.1:1/a\n\n=== headless --port 2\n[1] web call boot\nfantastic: the canvas: http://127.0.0.1:2/b \n\n=== headless \nnoise\n";
        assert_eq!(printed(log), None, "the last start printed none");
        let log = format!("{log}fantastic: the canvas: http://127.0.0.1:3/c\n");
        assert_eq!(printed(&log).as_deref(), Some("http://127.0.0.1:3/c"));
    }
}
