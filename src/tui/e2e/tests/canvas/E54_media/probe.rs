//! E54 media — a served video and an AudioContext, as gaus_arta's final cuts and dawee's instruments.
//!
//! Why whole product: a real browser plays a served video and starts an AudioContext through the canvas's deny-all file leg.

use fantastic_e2e::browser::rig::{in_frame, Rig};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::truthy;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Value};

pub const PROBE: Probe = Probe { id: "media", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// A program with no verbs and no web handlers: the panel only draws.
const STILL_PY: &str = "import fantastic_agent as fa\n\nfa.serve({})\n";

/// The video panel's renderer: the clip, served by the canvas's file leg.
fn video_js(base: &str) -> String {
    let html = format!("<video id='v' src='{base}/static_files/file/media/clip.webm' muted autoplay loop playsinline style='width:100%'></video>");
    format!("export function mount(ctx) {{\n  ctx.body.innerHTML = {};\n}}\n", serde_json::to_string(&html).expect("a string is JSON"))
}

/// The audio panel's renderer: a silent oscillator, its context's state shown; all stopped on unmount.
const AUDIO_JS: &str = "export function mount(ctx) {
  ctx.body.innerHTML = \"<p id='s'>?</p>\";
  const a = new AudioContext(); const o = a.createOscillator(); const g = a.createGain(); g.gain.value = 0;
  o.connect(g).connect(a.destination); o.start();
  const t = setInterval(() => { ctx.root.getElementById('s').textContent = a.state; }, 300);
  return () => { clearInterval(t); a.close(); };
}
";

/// Both panels drawn: their frame bodies hold the video and the state line.
const BOTH: &str = "[...document.querySelectorAll('.agent-frame .frame-body')].filter(b=>b.shadowRoot && (b.shadowRoot.getElementById('v') || b.shadowRoot.getElementById('s'))).length >= 2";

async fn drive(rig: &mut Rig) -> Result<Vec<Value>> {
    let secs = rig.limits["seconds"].as_u64().unwrap_or(0);
    let url = rig.url.clone();
    let rp = rig.page(1600, 900, &[]).await?;
    let mut out = Vec::new();
    for _ in 0..2 {
        rp.until(BOTH, 20.0).await?;
        // the page's own changes end the wait; `secs` is the guard around a clip that never plays
        rp.until("(()=>{const v=document.querySelector('.agent-frame[data-id=\"video\"] .frame-body')?.shadowRoot?.getElementById('v'); return !!v && v.currentTime > 0.5 && v.videoWidth > 0;})()", secs as f64).await?;
        let v = in_frame(&rp, "video", "(()=>{const v=doc.getElementById('v');return v?{t:v.currentTime,w:v.videoWidth,err:v.error&&v.error.code}:null})()").await?;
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
    rig.start().await?;
    rig.panel("video", "video", [700, 60, 360, 240], &video_js(&base), "", STILL_PY, &json!({"display_name": "Video"})).await?;
    rig.panel("audio", "audio", [1100, 60, 240, 160], AUDIO_JS, "", STILL_PY, &json!({"display_name": "Audio"})).await?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_video_reads_the_served_clip() {
        assert!(video_js("http://127.0.0.1:9").contains("src='http://127.0.0.1:9/static_files/file/media/clip.webm'"));
        assert!(AUDIO_JS.contains("a.close()"));
    }
}
