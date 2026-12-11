//! E46 embed_live — the AI frames a running service's page in a panel.
//!
//! Why whole product: a real model frames a real running server's page in a panel, and the iframe is read in a real browser.

use fantastic_e2e::browser::dev_surface::{frame_urls, py};
use fantastic_e2e::browser::rig::{ask, Rig, DEFAULT_SIZE};
use fantastic_e2e::host::free_port;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{py_bool};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use regex::Regex;
use serde_json::json;
use std::process::Stdio;
use tokio::process::Command;
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "embed_live", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// Every `src="…"` / `src='…'` in `html` that starts with `prefix`.
fn srcs_with(html: &str, prefix: &str) -> Vec<String> {
    let re = Regex::new(r#"src=["']([^"']+)["']"#).expect("a valid pattern");
    re.captures_iter(html).map(|m| m[1].to_string()).filter(|m| m.starts_with(prefix)).collect()
}

/// Every frame body's shadow-root html: what each renderer drew.
const BODIES: &str = "[...document.querySelectorAll('.agent-frame .frame-body')].map(b=>b.shadowRoot ? b.shadowRoot.innerHTML : '')";

async fn drive(rig: &mut Rig, url: &str) -> Result<(String, Vec<String>, Vec<String>)> {
    let rp = rig.page(DEFAULT_SIZE.0, DEFAULT_SIZE.1, &[]).await?;
    let total = rig.limits["total_seconds"].as_f64().unwrap_or(0.0);
    let quiet = rig.limits["quiet_seconds"].as_f64().unwrap_or(0.0);
    let (_done, said) = ask(rig, &rp, 250, 300, &format!("Show the page at {url} in a panel next to you."), total, quiet).await?;
    // the embedded page's frame is in the page's DOM: its changes wake each read (10 s is the guard)
    rp.until_fn(10.0, || async { Ok(!frame_urls(&rp).await?.is_empty()) }).await?;
    rp.settled().await?;
    let urls = frame_urls(&rp).await?;
    let bodies: Vec<String> = rp.js(BODIES).await?.as_array().into_iter().flatten().filter_map(|h| h.as_str().map(str::to_string)).collect();
    rig.close_page(rp).await?;
    Ok((said, urls, bodies))
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, true)?;
    if let Some(why) = rig.plug_or_refusal()? {
        return Ok(rig.finish(false, &why));
    }
    rig.build(&[], None).await?;
    let record = rig.plug_record();
    rig.make_home(Some(&record), "plug")?;

    std::fs::create_dir(rig.art.join("srv"))?;
    std::fs::write(rig.art.join("srv").join("index.html"), "<h1>E46 service</h1>")?;
    let port = free_port()?;
    let mut srv = Command::new(py())
        .args(["-m", "http.server", &port.to_string(), "--directory"])
        .arg(rig.art.join("srv"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let res: Result<(String, Vec<String>, Vec<String>)> = async {
        rig.init(&[], &[], false).await?;
        let url = format!("http://127.0.0.1:{port}/");
        drive(&mut rig, &url).await
    }
    .await;
    rig.stop().await;
    let _ = srv.kill().await;
    let (said, urls, bodies) = res?;
    let url = format!("http://127.0.0.1:{port}/");
    // THE RENDERERS are the evidence: a frame body whose shadow root frames the URL; the
    // live frame tree is reported too
    let base = url.trim_end_matches('/');
    let srcs: Vec<String> = bodies.iter().flat_map(|h| srcs_with(h, base)).collect();
    let live = urls.iter().any(|u| u.starts_with(base));
    rig.summary.insert("answer".into(), json!(said));
    rig.summary.insert("frames".into(), json!(urls));
    rig.summary.insert("srcs".into(), json!(srcs));
    println!("panel srcs: {srcs:?} · live frames: {urls:?}");
    Ok(rig.finish(!srcs.is_empty(), &format!("a panel frames {url}: {} (live in the frame tree: {})", py_bool(!srcs.is_empty()), py_bool(live))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_srcs_under_the_url_count() {
        let h = r#"<iframe src="http://127.0.0.1:9/a"></iframe><img src='http://other/x'><iframe src="http://127.0.0.1:9/">"#;
        assert_eq!(srcs_with(h, "http://127.0.0.1:9"), vec!["http://127.0.0.1:9/a", "http://127.0.0.1:9/"]);
        assert!(srcs_with("<p>x</p>", "http").is_empty());
    }
}
