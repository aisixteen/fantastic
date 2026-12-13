//! E87 skins — the one skin per backdrop and the read-only skin agent (phase 4, #49): see README.
//!
//! Why whole product: the skins are read as computed styles and WebGL pixels in a real browser, with a real terminal under the canvas.

use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::page_hook;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::truthy;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "skins", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// A panel program with no verbs of its own: the renderer is the point.
const IDLE: &str = "import fantastic_agent as fa\n\nfa.serve({})\n";

const CELL: &str = "exec_bridge_skin0000";
const CANVAS: &str = "canvas_root";
// the canvas's background scene (`web_call bg`): a full-screen fragment shader
const BG: &str = "
const m = new THREE.ShaderMaterial({uniforms:{u:{value:0}}, depthTest:false, depthWrite:false,
  vertexShader:'void main(){gl_Position=vec4(position.xy,0.,1.);}',
  fragmentShader:'uniform float u; void main(){vec2 p=gl_FragCoord.xy/900.; gl_FragColor=vec4(0.5+0.5*sin(u+p.x*9.),0.3,0.5+0.5*cos(u+p.y*7.),1.);}'});
const q = new THREE.Mesh(new THREE.PlaneGeometry(2,2), m); q.frustumCulled=false; q.renderOrder=-1; scene.add(q);
onFrame(t => { m.uniforms.u.value = t; });
cleanup.push(() => { q.geometry.dispose(); m.dispose(); });
";
const PANEL: &str = "export function mount(ctx) {\n  ctx.body.innerHTML = '<p>A</p>';\n  return () => {};\n}\n";

const FRAME: &str = "document.querySelector('.agent-frame[data-id=\"a\"]')";
const BODY: &str = "getComputedStyle(document.body).backgroundColor";
const ACCENT: &str = "getComputedStyle(document.documentElement).getPropertyValue('--fc-color-accent-base').trim()";
/// The skin the page installed, from its semantic state (#922: the debug page hook, so the rig
/// builds a debug CLI); the computed styles below check that it reached the screen.
async fn skin(pg: &Page) -> Result<Value> {
    Ok(json!(page_hook::page_state(pg).await?.skin))
}

/// Wait for the page's hook, then for it to draw `n` frames (at least `n` with `at_least`).
async fn framed(pg: &Page, n: usize, at_least: bool) -> Result<bool> {
    page_hook::hooked(pg, 30.0).await?;
    pg.until_fn(20.0, || async {
        let k = page_hook::page_state(pg).await?.frames.len();
        Ok(if at_least { k >= n } else { k == n })
    })
    .await
}
const BACKDROP: &str = "document.documentElement.dataset.backdrop";
const DRAWN: &str = "document.getElementById('bg')?.dataset.background";
const SHELL: &str = r#"window.__FANTASTIC_SHELL__ = Object.freeze({name: "probe", os: "macos", webview: "wkwebview", backdrop: "native"});"#;

fn bezel() -> String {
    format!("getComputedStyle({FRAME}, '::before').backgroundColor")
}

fn term_fg() -> String {
    format!("document.querySelector('.agent-frame[data-id=\"{CELL}\"] .frame-body')?.xterm?.options?.theme?.foreground")
}

/// The one terminal, as E65 `seeds(1)` makes it: an exec agent placed under the canvas
/// with `meta`, its login shell started on a terminal by the operator.
fn terminal() -> Value {
    json!({"id": CELL, "handler_module": "exec_bridge.tools", "cwd": ".", "inherit_env": ["*"], "shell": "login"})
}

fn alpha(c: &Value) -> f64 {
    let s = c.as_str().map_or_else(|| c.to_string(), str::to_string);
    if s.starts_with("rgba(") {
        s.rsplit(',').next().and_then(|t| t.trim_matches(|ch| ch == ' ' || ch == ')').parse().ok()).unwrap_or(f64::NAN)
    } else {
        1.0
    }
}

fn g<'a>(info: &'a Map<String, Value>, k: &str) -> &'a Value {
    info.get(k).unwrap_or(&Value::Null)
}

async fn run(rig: &mut Rig, info: &mut Map<String, Value>, fit: bool) -> Result<()> {
    let pg = rig.page(1400, 900, &[]).await?;
    let res: Result<()> = async {
        // the skin is the canvas's state now: its own web_call, as the page sends it
        let call = |payload: Value| rig.web_call(CANVAS, CANVAS, payload);
        // fit draws the first agent alone (the panel): the terminal's own colours are read on the free canvas only
        framed(&pg, if fit { 1 } else { 2 }, false).await?;
        if !fit {
            pg.until(&format!("!!{}", term_fg()), 20.0).await?;
        }
        // 1-2: dark, the web default
        info.insert("1_skin".into(), skin(&pg).await?);
        info.insert("1_backdrop".into(), pg.js(BACKDROP).await?);
        info.insert("2_body".into(), pg.js(BODY).await?);
        info.insert("2_bezel".into(), pg.js(&bezel()).await?);
        info.insert("2_accent".into(), pg.js(ACCENT).await?);
        pg.until(&format!("{DRAWN} === 'drawn'"), 10.0).await?;
        info.insert("2_drawn".into(), pg.js(DRAWN).await?);
        info.insert("2_term_fg".into(), pg.js(&term_fg()).await?);
        // 3: the canvas state answers its skin; list, use, add, delete are not web_call types of the canvas
        info.insert("3_get".into(), rig.canvas_state(CANVAS).await?);
        let mut refused = Map::new();
        for v in ["list", "use", "add", "delete"] {
            let reply = call(json!({"type": v, "name": "glass"})).await?;
            refused.insert(v.to_string(), reply.get("reason").cloned().unwrap_or(Value::Null));
        }
        info.insert("3_refused".into(), Value::Object(refused));
        pg.settled().await?; // an absence check: the refused calls had their frames and transitions to change the skin
        let bezel_kept = pg.js(&format!("{} === 'rgba(15, 15, 25, 0.88)'", bezel())).await?;
        info.insert("3_unchanged".into(), json!(skin(&pg).await? == "dark" && bezel_kept == json!(true)));
        // 4: the canvas state holds no skin choice (a plain tab writes none)
        info.insert("4_record".into(), rig.canvas_state(CANVAS).await?);
        info.insert("console_plain".into(), json!(pg.logs().into_iter().filter(|x| !x.contains("WebGL")).take(6).collect::<Vec<_>>()));

        // ── 6: the same canvas, hosted by an (emulated) native shell ──
        pg.cdp("Page.addScriptToEvaluateOnNewDocument", json!({"source": SHELL})).await?;
        pg.open(&rig.url).await?;
        pg.until("!!document.getElementById('canvas')", 30.0).await?;
        framed(&pg, if fit { 1 } else { 2 }, true).await?;
        if !fit {
            pg.until(&format!("!!{}", term_fg()), 20.0).await?;
        }
        pg.until(&format!("{DRAWN} === 'none'"), 10.0).await?;
        info.insert("6_skin".into(), skin(&pg).await?);
        info.insert("6_backdrop".into(), pg.js(BACKDROP).await?);
        info.insert("6_body".into(), pg.js(BODY).await?);
        info.insert("6_bezel".into(), pg.js(&bezel()).await?);
        info.insert("6_drawn".into(), pg.js(DRAWN).await?);
        let src = rig.canvas_state(CANVAS).await?["bg"]["source"].clone();
        let src_len = match &src {
            Value::String(s) => s.chars().count(),
            v if truthy(v) => v.to_string().chars().count(),
            _ => 0,
        };
        info.insert("6_bg_record".into(), json!(src_len));
        info.insert("6_term_fg".into(), pg.js(&term_fg()).await?);
        info.insert("console_native".into(), json!(pg.logs().into_iter().filter(|x| !x.contains("WebGL")).take(6).collect::<Vec<_>>()));
        Ok(())
    }
    .await;
    rig.close_page(pg).await?;
    res
}

fn score(info: &Map<String, Value>, r: &mut Checks, fit: bool) {
    // the terminal's colours are read on the free canvas only (fit shows the panel)
    let term = |k: &str, want: &str| fit || g(info, k) == want;
    r.set("1 a plain tab is dark on the web backdrop", g(info, "1_skin") == "dark" && g(info, "1_backdrop") == "web");
    r.set(
        "2 dark's computed styles are the dark tokens'",
        g(info, "2_body") == "rgb(6, 6, 12)"
            && g(info, "2_bezel") == "rgba(15, 15, 25, 0.88)"
            && g(info, "2_accent") == "rgb(183 140 255)"
            && g(info, "2_drawn") == "drawn"
            && term("2_term_fg", "#e5e5e5"),
    );
    let refused = g(info, "3_refused").as_object().cloned().unwrap_or_default();
    r.set(
        "3 the canvas state answers its skin; list, use and add are unknown verbs, delete is the canvas's system verb (bad_arg); nothing changes",
        g(info, "3_get").get("skin").is_some()
            && refused.len() == 4
            && refused.iter().all(|(k, v)| if k == "delete" { v == "bad_arg" } else { v == "unhandled" })
            && g(info, "3_unchanged") == &json!(true),
    );
    let rec = g(info, "4_record");
    r.set("4 the skin record holds no skin choice", rec.get("skin").is_some_and(Value::is_null));
    r.set(
        "6 native: glass, a transparent page, translucent bezels, no background drawn, its record kept, the terminal's glass fg",
        g(info, "6_skin") == "glass"
            && g(info, "6_backdrop") == "native"
            && g(info, "6_body") == "rgba(0, 0, 0, 0)"
            && alpha(g(info, "6_bezel")) < 0.6
            && g(info, "6_drawn") == "none"
            && g(info, "6_bg_record").as_i64().unwrap_or(0) > 0
            && term("6_term_fg", "#ececec"),
    );
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    // the free canvas, then the page's own default view (fit, #905)
    let spatial = pass(&ctx, false).await?;
    let fit = pass(&ctx, true).await?;
    Ok(spatial.with_fit(fit))
}

async fn pass(ctx: &Ctx, fit: bool) -> Result<Outcome> {
    let mut rig = if fit { Rig::new_fit(&ctx.dir, false)? } else { Rig::new(&ctx.dir, false)? };
    rig.page_hook = true;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    let mut info: Map<String, Value> = Map::new();
    let res: Result<()> = async {
        rig.init(&[], &[], false).await?;
        // the panel first: fit draws the first agent alone
        rig.panel("a", "e87_a", [120, 120, 320, 200], PANEL, "", IDLE, &json!({})).await?;
        rig.place(CANVAS, &terminal(), 520, 120, 360, 220).await?;
        let start = rig.cell_call(CELL, json!({"type": "start", "pty": {"cols": 80, "rows": 24}})).await?;
        info.insert("start".into(), start);
        // the background's source is the canvas's state: check 6 reads it back
        info.insert("bg_set".into(), rig.web_call(CANVAS, CANVAS, json!({"type": "bg", "source": BG})).await?);
        run(&mut rig, &mut info, fit).await
    }
    .await;
    rig.stop().await;
    res?;
    let mut r = Checks::new();
    score(&info, &mut r, fit);
    Ok(r.finish(&mut rig, info, 3000))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dark_native() -> Map<String, Value> {
        let mut m = Map::new();
        for (k, v) in [
            ("6_skin", json!("glass")),
            ("6_backdrop", json!("native")),
            ("6_body", json!("rgba(0, 0, 0, 0)")),
            ("6_bezel", json!("rgba(15, 15, 25, 0.4)")),
            ("6_drawn", json!("none")),
            ("6_bg_record", json!(10)),
            ("6_term_fg", json!("#ececec")),
        ] {
            m.insert(k.into(), v);
        }
        m
    }

    #[test]
    fn alpha_reads_the_last_channel() {
        assert!((alpha(&json!("rgba(15, 15, 25, 0.88)")) - 0.88).abs() < 1e-9);
        assert!((alpha(&json!("rgb(1, 2, 3)")) - 1.0).abs() < 1e-9);
        assert!((alpha(&Value::Null) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn a_translucent_native_page_passes_check_six() {
        let mut r = Checks::new();
        score(&dark_native(), &mut r, false);
        assert!(!r.failed().contains(&"6 native: glass, a transparent page, translucent bezels, no background drawn, its record kept, the terminal's glass fg"));
        let mut opaque = dark_native();
        opaque.insert("6_bezel".into(), json!("rgba(15, 15, 25, 0.9)"));
        let mut r = Checks::new();
        score(&opaque, &mut r, false);
        assert!(r.failed().iter().any(|n| n.starts_with("6 native")));
    }

    #[test]
    fn the_terminal_is_one_exec_agent() {
        let t = terminal();
        assert_eq!(t["id"], CELL);
        assert_eq!(t["handler_module"], "exec_bridge.tools");
        assert!(PANEL.starts_with("export function mount(ctx)"));
    }
}
