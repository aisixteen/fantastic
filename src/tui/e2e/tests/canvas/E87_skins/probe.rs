//! E87 skins — the one skin per backdrop and the skin agent (phase 4, #49; the agent #845): see README.
//!
//! Why whole product: the skins are read as computed styles and WebGL pixels in a real browser, with a real terminal under the canvas.

use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::page_hook;
use fantastic_e2e::ui::Ui;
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
/// The skin agent and the background agent (#845): the blueprint seeds them with these ids.
const SKIN: &str = "skin";
const BACKGROUND: &str = "background";
/// The background the probe picks on the background agent: a full-screen shader of the page's
/// list, by name.
const BG: &str = "plasma-waves";
const PANEL: &str = "export function mount(ctx) {\n  ctx.body.innerHTML = '<p>A</p>';\n  return () => {};\n}\n";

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
const SHELL: &str = r#"window.__FANTASTIC_SHELL__ = Object.freeze({name: "probe", os: "macos", webview: "wkwebview", backdrop: "native"});"#;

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
        let ui = Ui::new(&pg);
        // the canvas's own verbs, as the page sends them
        let call = |payload: Value| rig.page_call(CANVAS, CANVAS, payload);
        // fit draws the first agent alone (the panel): the terminal's own colours are read on the free canvas only
        framed(&pg, if fit { 1 } else { 2 }, false).await?;
        if !fit {
            ui.until(20.0, || async { Ok(truthy(&ui.terminal_foreground(CELL).await?)) }).await?;
        }
        // 1-2: dark, the web default
        info.insert("1_skin".into(), skin(&pg).await?);
        info.insert("1_backdrop".into(), pg.js("document.documentElement.dataset.backdrop ?? null").await?);
        info.insert("2_body".into(), ui.body_color().await?);
        info.insert("2_bezel".into(), ui.bezel("a").await?);
        info.insert("2_accent".into(), ui.accent().await?);
        ui.until(10.0, || async { Ok(ui.bg_drawn().await? == "drawn") }).await?;
        info.insert("2_drawn".into(), ui.bg_drawn().await?);
        info.insert("2_term_fg".into(), ui.terminal_foreground(CELL).await?);
        // 3: the skin agent answers its stock skins; skin, list, use, add, delete are not verbs of the canvas
        info.insert("3_get".into(), rig.page_call(CANVAS, SKIN, json!({"type": "reflect"})).await?);
        let mut refused = Map::new();
        for v in ["skin", "list", "use", "add", "delete"] {
            let reply = call(json!({"type": v, "name": "glass"})).await?;
            refused.insert(v.to_string(), reply.get("reason").cloned().unwrap_or(Value::Null));
        }
        info.insert("3_refused".into(), Value::Object(refused));
        pg.settled().await?; // an absence check: the refused calls had their frames and transitions to change the skin
        let bezel_kept = json!(ui.bezel("a").await? == "rgba(15, 15, 25, 0.88)");
        info.insert("3_unchanged".into(), json!(skin(&pg).await? == "dark" && bezel_kept == json!(true)));
        // 4: the skin agent's record picks none (a plain tab writes none)
        info.insert("4_record".into(), rig.page_call(CANVAS, SKIN, json!({"type": "reflect"})).await?);
        info.insert("console_plain".into(), json!(pg.logs().into_iter().filter(|x| !x.contains("WebGL")).take(6).collect::<Vec<_>>()));

        // ── 6: the same canvas, hosted by an (emulated) native shell ──
        pg.cdp("Page.addScriptToEvaluateOnNewDocument", json!({"source": SHELL})).await?;
        pg.open(&rig.url).await?;
        ui.until(30.0, || async { ui.canvas().present().await }).await?;
        framed(&pg, if fit { 1 } else { 2 }, true).await?;
        if !fit {
            ui.until(20.0, || async { Ok(truthy(&ui.terminal_foreground(CELL).await?)) }).await?;
        }
        ui.until(10.0, || async { Ok(ui.bg_drawn().await? == "none") }).await?;
        info.insert("6_skin".into(), skin(&pg).await?);
        info.insert("6_backdrop".into(), pg.js("document.documentElement.dataset.backdrop ?? null").await?);
        info.insert("6_body".into(), ui.body_color().await?);
        info.insert("6_bezel".into(), ui.bezel("a").await?);
        info.insert("6_drawn".into(), ui.bg_drawn().await?);
        let picked = rig.page_call(CANVAS, BACKGROUND, json!({"type": "reflect"})).await?[BACKGROUND].clone();
        info.insert("6_bg_record".into(), picked);
        info.insert("6_term_fg".into(), ui.terminal_foreground(CELL).await?);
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
    let stock: Vec<&str> = g(info, "3_get")["stock"].as_array().map(|a| a.iter().filter_map(|s| s["name"].as_str()).collect()).unwrap_or_default();
    r.set(
        "3 the skin agent answers its stock skins; skin, list, use and add are unknown verbs of the canvas, delete is its system verb (bad_arg); nothing changes",
        stock == ["day", "dark", "glass"]
            && refused.len() == 5
            && refused.iter().all(|(k, v)| if k == "delete" { v == "bad_arg" } else { v == "unhandled" })
            && g(info, "3_unchanged") == &json!(true),
    );
    let rec = g(info, "4_record");
    r.set("4 the skin agent's record picks no skin", rec.get("skin").is_some_and(Value::is_null));
    r.set(
        "6 native: glass, a transparent page, translucent bezels, no background drawn, its record kept, the terminal's glass fg",
        g(info, "6_skin") == "glass"
            && g(info, "6_backdrop") == "native"
            && g(info, "6_body") == "rgba(0, 0, 0, 0)"
            && alpha(g(info, "6_bezel")) < 0.6
            && g(info, "6_drawn") == "none"
            && g(info, "6_bg_record") == BG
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
        // the background is picked by name on the background agent: check 6 reads its record back
        info.insert("bg_set".into(), rig.page_call(CANVAS, "kernel", json!({"type": "update_agent", "id": BACKGROUND, "background": BG})).await?);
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
            ("6_bg_record", json!(BG)),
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
