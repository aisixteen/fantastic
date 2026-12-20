//! E46 embed_live — the AI frames a running service's page in a panel.
//!
//! Why whole product: a real model frames a real running server's page in a panel, and the iframe is read in a real browser.

use fantastic_e2e::browser::dev_surface::py;
use fantastic_e2e::browser::rig::{ask_seeded, Rig, DEFAULT_SIZE};
use fantastic_e2e::host::bound_port;
use fantastic_e2e::oslayer::read_lossy;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::value::{py_bool};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use regex::Regex;
use serde_json::json;
use tokio::process::Command;

pub const PROBE: Probe = Probe { id: "embed_live", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// The port `http.server` says it serves on (`Serving HTTP on <host> port <n> …`).
fn served_port(log: &str) -> Option<u16> {
    let re = Regex::new(r"Serving HTTP on \S+ port (\d+)").expect("a valid pattern");
    re.captures(log).and_then(|m| m[1].parse().ok())
}

/// Every `src="…"` / `src='…'` in `html` that starts with `prefix`.
fn srcs_with(html: &str, prefix: &str) -> Vec<String> {
    let re = Regex::new(r#"src=["']([^"']+)["']"#).expect("a valid pattern");
    re.captures_iter(html).map(|m| m[1].to_string()).filter(|m| m.starts_with(prefix)).collect()
}

async fn drive(rig: &mut Rig, url: &str) -> Result<(String, Vec<String>, Vec<String>)> {
    let rp = rig.page(DEFAULT_SIZE.0, DEFAULT_SIZE.1, &[]).await?;
    let total = rig.limits["total_seconds"].as_f64().unwrap_or(0.0);
    let quiet = rig.limits["quiet_seconds"].as_f64().unwrap_or(0.0);
    let (_done, said) = ask_seeded(&rp, &format!("Show the page at {url} in a panel next to you."), total, quiet).await?;
    // the embedded page's frame is in the page's DOM: its changes wake each read (10 s is the guard)
    rp.until_fn(10.0, || async { Ok(!Ui::new(&rp).frame_urls().await?.is_empty()) }).await?;
    rp.settled().await?;
    let urls = Ui::new(&rp).frame_urls().await?;
    // every frame's renderer markup: what each renderer drew
    let ui = Ui::new(&rp);
    let mut bodies = Vec::new();
    for id in ui.frames().await? {
        bodies.extend(ui.cell(&id).html().await?);
    }
    rig.close_page(rp).await?;
    Ok((said, urls, bodies))
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, true)?;
    if let Some(why) = rig.plug_or_refusal()? {
        return Ok(rig.finish(false, &why));
    }
    rig.page_hook = true;
    rig.build(&[], None).await?;
    rig.make_home()?;

    std::fs::create_dir(rig.art.join("srv"))?;
    std::fs::write(rig.art.join("srv").join("index.html"), "<h1>E46 service</h1>")?;
    // the server binds a port the OS picks (`0`) and says it on its output
    let log = rig.art.join("srv.log");
    let out = std::fs::File::create(&log)?;
    let mut srv = Command::new(py())
        .args(["-u", "-m", "http.server", "0", "--directory"])
        .arg(rig.art.join("srv"))
        .stdout(out.try_clone()?)
        .stderr(out)
        .kill_on_drop(true)
        .spawn()?;
    let port = bound_port(&log, || served_port(&read_lossy(&log)), async { match srv.wait().await { Ok(st) => st.to_string(), Err(e) => e.to_string() } }, &log).await?;
    let res: Result<(String, Vec<String>, Vec<String>)> = async {
        rig.init_with_chat((250, 300), &json!({}), &[], &[]).await?;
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
    fn the_served_port_is_read_from_the_server_line() {
        assert_eq!(served_port("Serving HTTP on :: port 43567 (http://[::]:43567/) ...\n"), Some(43567));
        assert_eq!(served_port("Serving HTTP on 0.0.0.0 port 8000 (http://0.0.0.0:8000/) ...\n"), Some(8000));
        assert_eq!(served_port(""), None);
    }

    #[test]
    fn only_srcs_under_the_url_count() {
        let h = r#"<iframe src="http://127.0.0.1:9/a"></iframe><img src='http://other/x'><iframe src="http://127.0.0.1:9/">"#;
        assert_eq!(srcs_with(h, "http://127.0.0.1:9"), vec!["http://127.0.0.1:9/a", "http://127.0.0.1:9/"]);
        assert!(srcs_with("<p>x</p>", "http").is_empty());
    }
}
