//! E54 media — a served video and an AudioContext, as gaus_arta's final cuts and dawee's instruments.
//!
//! The Rust twin of `probe.py` (#779 wave 5a). `test.yaml` still runs the Python probe
//! until the canvas phase validates this one; run it by hand with
//! `fantastic-e2e probe src/tui/e2e/tests/canvas/E54_media`.

use fantastic_e2e::browser::rig::{html_cell, in_frame, Rig};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::truthy;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Value};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "media", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

async fn drive(rig: &mut Rig) -> Result<Vec<Value>> {
    let secs = rig.limits["seconds"].as_u64().unwrap_or(0);
    let url = rig.url.clone();
    let rp = rig.page(1600, 900, &[]).await?;
    let mut out = Vec::new();
    for _ in 0..2 {
        rp.until("document.querySelectorAll('.agent-frame iframe').length >= 2", 20.0).await?;
        let mut v = Value::Null;
        for _ in 0..secs * 2 {
            v = in_frame(&rp, "video", "(()=>{const v=doc.getElementById('v');return v?{t:v.currentTime,w:v.videoWidth,err:v.error&&v.error.code}:null})()").await?;
            if truthy(&v) && v["t"].as_f64().unwrap_or(0.0) > 0.5 && v["w"].as_f64().unwrap_or(0.0) > 0.0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        let s = in_frame(&rp, "audio", "doc.getElementById('s').textContent").await?;
        out.push(json!({"video": v, "audio": s}));
        rp.open(&url).await?;
    }
    rig.close_page(rp).await?;
    Ok(out)
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    std::fs::create_dir(rig.proj.join("media"))?;
    let clip = rig.proj.join("media").join("clip.webm");
    let ff = tokio::process::Command::new("ffmpeg")
        .kill_on_drop(true)
        .args(["-loglevel", "error", "-f", "lavfi", "-i", "testsrc=duration=4:size=320x180:rate=15", "-c:v", "libvpx-vp9", "-b:v", "200k"])
        .arg(&clip)
        .output();
    let r = tokio::time::timeout(std::time::Duration::from_secs(120), ff).await.map_err(|_| "ffmpeg did not make the clip in 120 s")??;
    if !r.status.success() {
        let e = String::from_utf8_lossy(&r.stderr);
        let tail: String = e.chars().rev().take(300).collect::<Vec<_>>().into_iter().rev().collect();
        return Ok(rig.finish(false, &format!("ffmpeg could not make the clip: {tail:?}")));
    }
    // the canvas's one file leg, `static_files` (deny-all): expose media/
    rig.init(&[], &[], false).await?;
    let base = rig.url.split("/canvas_page/").next().unwrap_or("").to_string();
    rig.stop().await;
    rig.patch_host_agent("static_files", &json!({"allow": ["media/"]}))?;
    rig.seed_cells(&[
        html_cell("video", "Video", 700, 60, &format!("<video id='v' src='{base}/static_files/file/media/clip.webm' muted autoplay loop playsinline style='width:100%'></video>"), 360, 240),
        html_cell("audio", "Audio", 1100, 60, "<p id='s'>?</p><script>const a=new AudioContext();const o=a.createOscillator();const g=a.createGain();g.gain.value=0;o.connect(g).connect(a.destination);o.start();setInterval(()=>document.getElementById('s').textContent=a.state,300)</script>", 240, 160),
    ])?;
    rig.start().await?;
    let res = drive(&mut rig).await;
    rig.stop().await;
    let seen = res?;
    rig.summary.insert("seen".into(), json!(seen));
    println!("before / after reload: {}", Value::Array(seen.clone()));
    let ok = seen.iter().all(|x| {
        truthy(&x["video"]) && x["video"]["t"].as_f64().unwrap_or(0.0) > 0.5 && x["video"]["w"].as_f64().unwrap_or(0.0) > 0.0 && x["audio"] == "running"
    });
    Ok(rig.finish(ok, &format!("video advancing with frames + AudioContext running, before and after a reload: {}", if ok { "True" } else { "False" })))
}
