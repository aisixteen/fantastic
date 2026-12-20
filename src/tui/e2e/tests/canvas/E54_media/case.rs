//! E54 media — a served video and an AudioContext, as video cuts and WebAudio instruments.
//!
//! Why whole product: a real browser plays a served video and starts an AudioContext through the canvas's deny-all file leg.
//!
//! Runs as a case of E53's group (#925): its clip ([`clip`]) is made and `media/` served at the
//! group's launch; [`case`] plays on the group's world.

use super::World;
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::group::Case;
use fantastic_e2e::ui::Ui;
use fantastic_e2e::value::truthy;
use fantastic_e2e::Result;
use serde_json::{json, Value};

/// A program with no verbs and no web handlers: the panel only draws.
const STILL_PY: &str = "import fantastic_agent as fa\n\nfa.serve({})\n";

/// The video panel's renderer: the clip, served by the canvas's file leg.
fn video_js(base: &str) -> String {
    let html = format!("<video id='v' src='{base}/static_files/file/media/clip.webm' muted autoplay loop playsinline style='width:100%'></video>");
    format!("export function mount(ctx) {{\n  ctx.body.innerHTML = {};\n}}\n", serde_json::to_string(&html).expect("a string is JSON"))
}

/// The audio panel's renderer (`audio.js`): a silent oscillator, its context's state shown; all stopped on unmount.
const AUDIO_JS: &str = include_str!("audio.js");
/// The guard of the clip's wait: E54's old `limits.seconds` (the case's budget covers the whole case).
const WAIT_SECS: u64 = 25;

/// The page, played before and after a reload: `secs` ([`WAIT_SECS`], the member's old `limits.seconds`) guards the clip's wait.
async fn drive(rig: &mut Rig, secs: u64) -> Result<Vec<Value>> {
    let url = rig.url.clone();
    let rp = rig.page(1600, 900, &[]).await?;
    let mut out = Vec::new();
    let ui = Ui::new(&rp);
    let (video, audio) = (ui.cell("video"), ui.cell("audio"));
    for _ in 0..2 {
        rp.until_fn(20.0, || async { Ok(video.guest("v").exists().await? && audio.guest("s").exists().await?) }).await?;
        // the page's own changes end the wait; `secs` is the guard around a clip that never plays
        rp.until_fn(secs as f64, || async {
            let m = video.guest("v").media().await?;
            Ok(m["t"].as_f64().unwrap_or(0.0) > 0.5 && m["w"].as_f64().unwrap_or(0.0) > 0.0)
        })
        .await?;
        let v = video.guest("v").media().await?;
        let s = audio.guest("s").text().await?;
        out.push(json!({"video": v, "audio": s}));
        rp.open(&url).await?;
    }
    // closed with its origin's storage cleared: no page after it starts with this one's view (#925)
    reset::clear_page(rig, rp).await?;
    Ok(out)
}

/// E54's clip, made before the group's boot: a 4 s VP9 clip in the project's `media/` (the
/// launch has the canvas's file leg serve it).
///
/// # Errors
/// The folder cannot be made, or ffmpeg did not make the clip (in 120 s, or at all).
pub async fn clip(rig: &Rig) -> Result<()> {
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
        return Err(format!("ffmpeg could not make the clip: {tail:?}").into());
    }
    Ok(())
}

/// E54 as a case of the group (#925): the video and audio panels made live by the page's own
/// `create` (no restart), then played before and after a reload.
///
/// # Errors
/// The launch made no clip, a panel was refused, or the page failed.
pub async fn case(w: &mut World, c: &Case) -> Result<()> {
    if let Some(why) = &w.clip {
        return Err(why.clone().into());
    }
    // the free canvas (every page before closed with its storage cleared)
    w.rig.view = Some("spatial".to_string());
    let base = w.rig.url.split("/canvas_page/").next().unwrap_or("").to_string();
    w.panel("video", "video", [700, 60, 360, 240], &video_js(&base), STILL_PY, &json!({"display_name": "Video"})).await?;
    w.panel("audio", "audio", [1100, 60, 240, 160], AUDIO_JS, STILL_PY, &json!({"display_name": "Audio"})).await?;
    let seen = drive(&mut w.rig, WAIT_SECS).await?;
    println!("before / after reload: {}", Value::Array(seen.clone()));
    let ok = seen.iter().all(|x| {
        truthy(&x["video"]) && x["video"]["t"].as_f64().unwrap_or(0.0) > 0.5 && x["video"]["w"].as_f64().unwrap_or(0.0) > 0.0 && x["audio"] == "running"
    });
    w.note(c, "seen", json!(seen));
    w.check(c, "video advancing with frames + AudioContext running, before and after a reload", ok);
    Ok(())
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
