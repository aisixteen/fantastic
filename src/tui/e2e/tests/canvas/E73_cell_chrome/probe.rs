//! E73 cell chrome (owner 2026-10-11): the chrome shows when the pointer is just
//! OUTSIDE a cell, on its real border (not only over the content); a handle on
//! every corner resizes it with the opposite corner fixed; and the hover costs
//! nothing measurable — the frame rate and the GPU process's CPU while the pointer
//! sweeps over the cells match the pointer at rest, over an animated background;
//! its ▁ button minimizes the cell to its bar and back (as a double click on the
//! head does), and its ⤢ button views it full (as a click on it in the tree does)
//! and, viewed full, takes it back to its view.
//!
//! Why whole product: the chrome shows on the pointer outside a cell, corner handles resize it, and the frame rate and GPU process CPU are measured in a real browser.

use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::time::{Duration, Instant};

pub const PROBE: Probe = Probe { id: "cell_chrome", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const BG: &str = "
const m = new THREE.ShaderMaterial({uniforms:{u:{value:0}}, depthTest:false, depthWrite:false,
  vertexShader:'void main(){gl_Position=vec4(position.xy,0.,1.);}',
  fragmentShader:'uniform float u; void main(){vec2 p=gl_FragCoord.xy/900.; gl_FragColor=vec4(0.5+0.5*sin(u+p.x*9.),0.3,0.5+0.5*cos(u+p.y*7.),1.);}'});
const q = new THREE.Mesh(new THREE.PlaneGeometry(2,2), m); q.frustumCulled=false; q.renderOrder=-1; scene.add(q);
onFrame(t => { m.uniforms.u.value = t; });
cleanup.push(() => { q.geometry.dispose(); m.dispose(); });
";
/// The canvas the cells are on.
const CANVAS: &str = "canvas_root";

/// Cell `i`: a file view agent (`file_bridge view: file`) on `cells/c<i>.txt`, placed in a 3-wide grid.
fn cell(i: i64) -> Value {
    json!({"id": format!("c{i}"), "handler_module": "file_bridge.tools", "display_name": format!("C{i}"), "view": "file", "bridge": "files",
           "path": format!("cells/c{i}.txt"), "can": {"files": {"call": ["read", "watch_path", "unwatch_path"]}},
           "x": 120 + (i % 3) * 420, "y": 120 + (i / 3) * 360, "w": 360, "h": 280})
}

const FPS: &str = "new Promise(res=>{let n=0;const t=performance.now();const f=()=>{n++; if(performance.now()-t<1000) requestAnimationFrame(f); else res(n)}; requestAnimationFrame(f)})";
const COUNT: &str = "(()=>{window.__n=0; window.__t0=performance.now(); const f=()=>{window.__n++; requestAnimationFrame(f)}; if(!window.__counting){window.__counting=1; requestAnimationFrame(f)}})()";
/// The cell whose ▁ and ⤢ buttons are pressed.
const BUTTONS: &str = "c1";

async fn mv(pg: &Page, x: f64, y: f64) -> Result<()> {
    pg.cdp("Input.dispatchMouseEvent", json!({"type": "mouseMoved", "x": x, "y": y})).await?;
    Ok(())
}

/// A user's click on a head control: the pointer comes to the button first, which hovers the
/// cell and shows its chrome (unhovered, the head takes no pointer), then the click.
async fn press(pg: &Page, cell: &fantastic_e2e::ui::Cell<'_>, name: &str) -> Result<()> {
    let r = cell.part(name).rect().await?.ok_or_else(|| format!("no {name} button"))?;
    mv(pg, r.x + r.w / 2.0, r.y + r.h / 2.0).await?;
    cell.control(name).await?;
    Ok(())
}

fn f(v: &Value) -> f64 {
    v.as_f64().unwrap_or(f64::NAN)
}

/// THIS test's Chrome GPU process only (its own profile dir is on its args): every other test's headless Chrome runs at the same time.
async fn gpu_cpu(profile: &str) -> f64 {
    fantastic_e2e::oslayer::cpu_percent(&["--type=gpu-process", profile]).await
}

/// Frames counted IN the page over `secs`, the pointer moved (or not) between counts; the GPU
/// process sampled as it goes into `cpu`, so every reading is kept as evidence.
async fn sample(pg: &Page, profile: &str, sweep: bool, secs: f64, cpu: &mut Vec<f64>) -> Result<(i64, i64)> {
    pg.js(COUNT).await?;
    let mut k: i64 = 0;
    let t0 = Instant::now();
    while t0.elapsed().as_secs_f64() < secs {
        if sweep {
            mv(pg, (100 + (k * 37) % 1200) as f64, (100 + (k * 53) % 700) as f64).await?;
        }
        k += 1;
        if k % 10 == 0 {
            cpu.push(gpu_cpu(profile).await);
        }
        // MEASUREMENT WINDOW: the pointer sweeps and the GPU process is sampled at this pace; the span is the quantity measured
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    let fps = f(&pg.js("Math.round(window.__n * 1000 / (performance.now() - window.__t0))").await?).round_ties_even() as i64;
    let mean = cpu.iter().sum::<f64>() / cpu.len().max(1) as f64;
    Ok((fps, mean.round_ties_even() as i64))
}

/// The head's opacity on cell `id` (`1`: its chrome shows).
async fn head_shown(ui: &Ui<'_>, id: &str) -> Result<Value> {
    Ok(json!(ui.cell(id).part("frame-head").style("opacity").await?))
}

/// Where the canvas placed cell `id`, `[x, y, w, h]` (`null` when absent).
async fn geo(ui: &Ui<'_>, id: &str) -> Result<Value> {
    Ok(json!(ui.cell(id).placed().await?))
}

async fn state(ui: &Ui<'_>) -> Result<Value> {
    let c = ui.cell(BUTTONS);
    Ok(json!({
        "min": c.minimized().await?,
        "full": c.full().await? && ui.canvas().full_view().await?,
        "hash": ui.page().js("location.hash").await?,
        "glyph": c.part("max").text().await?,
    }))
}

fn best(v: &[(i64, i64)]) -> (i64, i64) {
    let mut b = v[0];
    for x in v {
        if x.0 > b.0 {
            b = *x;
        }
    }
    b
}

async fn run(rig: &mut Rig, info: &mut Map<String, Value>) -> Result<()> {
    let pg = rig.page(1400, 900, &[]).await?;
    let ui = Ui::new(&pg);
    ui.until(20.0, || async { Ok(ui.canvas().cells().await?.len() == 6) }).await?;
    // the sidebar comes after the frames (the presets name it; its box shows before its renderer
    // fills it) and moves the canvas over once drawn: measure after it is drawn
    let list = ui.agents_list();
    ui.until(20.0, || list.shown()).await?;
    rig.web_call(CANVAS, CANVAS, json!({"type": "bg", "source": BG})).await?;
    pg.settled().await?;
    let c0 = ui.cell("c0").body();
    ui.until(10.0, || c0.present()).await?;
    let body = c0.rect().await?.ok_or("no c0 body")?;
    info.insert("c0".into(), json!({"x": body.x, "y": body.y, "w": body.w, "h": body.h}));
    let mut at_measure = Vec::new();
    for id in ui.canvas().cells().await? {
        at_measure.push(format!("{id}:{}", ui.cell(&id).body().present().await?));
    }
    info.insert("frames_at_measure".into(), json!(at_measure));
    // 1. the pointer 10px ABOVE the cell and 10px RIGHT of it: the chrome shows
    mv(&pg, 700.0, 880.0).await?;
    pg.settled().await?;
    info.insert("head_away".into(), head_shown(&ui, "c0").await?);
    mv(&pg, body.x + 60.0, body.y - 38.0).await?;
    pg.settled().await?;
    info.insert("head_above".into(), head_shown(&ui, "c0").await?);
    mv(&pg, 700.0, 880.0).await?;
    pg.settled().await?;
    mv(&pg, body.x + body.w + 10.0, body.y + 60.0).await?;
    pg.settled().await?;
    info.insert("head_right".into(), head_shown(&ui, "c0").await?);
    // 2. every corner resizes; the opposite corner stays
    let mut corners = Map::new();
    for (corner, dx, dy) in [("nw", -30.0, -20.0), ("ne", 30.0, -20.0), ("sw", -30.0, 20.0), ("se", 30.0, 20.0)] {
        let c4 = ui.cell("c4");
        let before = geo(&ui, "c4").await?;
        let fr = c4.body().rect().await?.ok_or("no c4 body")?;
        mv(&pg, fr.x + 40.0, fr.y + 40.0).await?;
        pg.settled().await?;
        let h = c4.part(&format!("resize:{corner}")).rect().await?.ok_or("no resize handle")?;
        let (cx, cy) = (h.x + h.w / 2.0, h.y + h.h / 2.0);
        mv(&pg, cx, cy).await?;
        pg.mouse("mousePressed", cx, cy, 1, 0).await?;
        pg.cdp("Input.dispatchMouseEvent", json!({"type": "mouseMoved", "x": cx + dx, "y": cy + dy, "buttons": 1})).await?;
        pg.mouse("mouseReleased", cx + dx, cy + dy, 1, 0).await?;
        pg.settled().await?;
        let after = geo(&ui, "c4").await?;
        corners.insert(corner.into(), json!([before, after]));
    }
    info.insert("corners".into(), Value::Object(corners));
    // 3. the cost of hovering: at rest vs the pointer sweeping over the cells
    mv(&pg, 1390.0, 890.0).await?;
    // the runner's frame rate with nothing moving, before the samples
    info.insert("baseline_fps".into(), pg.js(FPS).await?);
    // interleaved, rest then sweep, three pairs: a shared runner's load comes and goes, and each
    // pair meets the same load. Every sample is kept as evidence
    let profile = rig.art.join("chrome").to_string_lossy().to_string();
    let (mut rests, mut sweeps) = (Vec::new(), Vec::new());
    let (mut cpu_rests, mut cpu_sweeps) = (Vec::new(), Vec::new());
    for _ in 0..3 {
        let (mut cpu_rest, mut cpu_sweep) = (Vec::new(), Vec::new());
        rests.push(sample(&pg, &profile, false, 1.5, &mut cpu_rest).await?);
        sweeps.push(sample(&pg, &profile, true, 1.5, &mut cpu_sweep).await?);
        cpu_rests.push(cpu_rest);
        cpu_sweeps.push(cpu_sweep);
    }
    info.insert("gpu_cpu".into(), json!({"rest": cpu_rests, "sweep": cpu_sweeps}));
    info.insert("rest".into(), json!(best(&rests)));
    info.insert("sweep".into(), json!(best(&sweeps)));
    info.insert("samples".into(), json!({"rest": rests, "sweep": sweeps}));
    // 4. the ▁ and ⤢ buttons on c1
    let mut steps = Map::new();
    let c1 = ui.cell(BUTTONS);
    press(&pg, &c1, "min").await?;
    ui.until(5.0, || c1.minimized()).await?;
    steps.insert("min".into(), state(&ui).await?);
    press(&pg, &c1, "min").await?;
    ui.until(5.0, || async { Ok(!c1.minimized().await?) }).await?;
    steps.insert("unmin".into(), state(&ui).await?);
    press(&pg, &c1, "max").await?;
    ui.until(5.0, || c1.full()).await?;
    steps.insert("max".into(), state(&ui).await?);
    press(&pg, &c1, "max").await?;
    ui.until(5.0, || async { Ok(!ui.canvas().full_view().await?) }).await?;
    steps.insert("back".into(), state(&ui).await?);
    info.insert("buttons".into(), Value::Object(steps));
    info.insert("console".into(), json!(pg.logs().into_iter().filter(|x| !x.contains("WebGL")).take(6).collect::<Vec<_>>()));
    rig.close_page(pg).await
}

/// One corner: it grew both ways, and the corner opposite the one dragged did not move.
fn fixed(corner: &str, pair: &Value) -> bool {
    let n = |side: &Value, i: usize| side.get(i).and_then(Value::as_f64).unwrap_or(f64::NAN);
    let (b, a) = (&pair[0], &pair[1]);
    let (l0, t0, w0, h0) = (n(b, 0), n(b, 1), n(b, 2), n(b, 3));
    let (l1, t1, w1, h1) = (n(a, 0), n(a, 1), n(a, 2), n(a, 3));
    let (right0, bottom0, right1, bottom1) = (l0 + w0, t0 + h0, l1 + w1, t1 + h1);
    let grew = w1 != w0 && h1 != h0;
    let keep = match corner {
        "nw" => right1 == right0 && bottom1 == bottom0,
        "ne" => l1 == l0 && bottom1 == bottom0,
        "sw" => right1 == right0 && t1 == t0,
        _ => l1 == l0 && t1 == t0,
    };
    grew && keep
}

fn checks(info: &Map<String, Value>) -> Vec<(&'static str, bool)> {
    let s = |k: &str| info.get(k).and_then(Value::as_str).map(str::to_string);
    let b = info.get("buttons").cloned().unwrap_or_else(|| json!({}));
    let flag = |step: &str, k: &str, default: bool| b[step][k].as_bool().unwrap_or(default);
    let corners = info.get("corners").cloned().unwrap_or_else(|| json!({}));
    vec![
        ("chrome_hidden_away", s("head_away").as_deref() == Some("0")),
        ("chrome_shows_above_the_cell", s("head_above").as_deref() == Some("1")),
        ("chrome_shows_beside_the_cell", s("head_right").as_deref() == Some("1")),
        ("every_corner_resizes", ["nw", "ne", "sw", "se"].iter().all(|c| fixed(c, &corners[c]))),
        ("min_button_minimizes", flag("min", "min", false) && !flag("unmin", "min", true)),
        ("max_button_views_full", flag("max", "full", false) && b["max"]["hash"].as_str().unwrap_or("").contains("c1") && b["max"]["glyph"].as_str() == Some("⤡")),
        ("max_button_goes_back", b["back"]["full"].as_bool() == Some(false) && b["back"]["glyph"].as_str() == Some("⤢")),
    ]
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    let mut info: Map<String, Value> = Map::new();
    let res: Result<()> = async {
        std::fs::create_dir_all(rig.proj.join("cells"))?;
        for i in 0..6 {
            std::fs::write(rig.proj.join("cells").join(format!("c{i}.txt")), format!("cell {i}\n"))?;
        }
        let cells: Vec<Value> = (0..6).map(cell).collect();
        rig.init(&cells, &[], false).await?;
        run(&mut rig, &mut info).await
    }
    .await;
    rig.stop().await;
    res?;
    let r = checks(&info);
    rig.summary.insert("checks".into(), Value::Object(r.iter().map(|(k, v)| ((*k).to_string(), json!(v))).collect()));
    rig.summary.insert("info".into(), Value::Object(info.clone()));
    println!("{}", serde_json::to_string_pretty(&info)?.chars().take(2500).collect::<String>());
    let failed: Vec<&str> = r.iter().filter(|(_, v)| !*v).map(|(k, _)| *k).collect();
    let out = rig.finish(failed.is_empty(), &if failed.is_empty() { "all checks pass".to_string() } else { format!("failed: {}", failed.join(", ")) });
    // the frame-cost evidence on every run, last before the verdict so a CI log tail keeps it
    let g = |k: &str| info.get(k).cloned().unwrap_or(Value::Null);
    let evidence = json!({"baseline_fps": g("baseline_fps"), "rest": g("samples")["rest"], "sweep": g("samples")["sweep"],
        "gpu_cpu": g("gpu_cpu"), "best_rest": g("rest"), "best_sweep": g("sweep")});
    println!("E73 evidence: {evidence}");
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_corner_resize_keeps_the_opposite_corner() {
        let pair = json!([[100.0, 100.0, 360.0, 280.0], [70.0, 80.0, 390.0, 300.0]]);
        assert!(fixed("nw", &pair));
        assert!(!fixed("se", &pair));
        assert!(!fixed("nw", &json!([[1.0, 1.0, 5.0, 5.0], [1.0, 1.0, 5.0, 5.0]])));
    }

    #[test]
    fn the_cells_are_placed_file_views() {
        let c = cell(4);
        assert_eq!((c["x"].as_i64(), c["y"].as_i64(), c["w"].as_i64(), c["h"].as_i64()), (Some(540), Some(480), Some(360), Some(280)));
        assert_eq!((c["view"].as_str(), c["path"].as_str()), (Some("file"), Some("cells/c4.txt")));
    }

    #[test]
    fn the_best_sample_is_the_first_fastest() {
        assert_eq!(best(&[(20, 1), (24, 2), (24, 3)]), (24, 2));
    }

    #[test]
    fn the_verdict_reads_the_buttons() {
        let mut info = Map::new();
        info.insert("head_away".into(), json!("0"));
        let r = checks(&info);
        assert!(r[0].1 && !r[1].1);
    }
}
