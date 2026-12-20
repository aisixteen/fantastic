//! E87 skins — the one skin per backdrop and the skin agent (phase 4, #49; the agent #845): see README.
//!
//! Why whole product: the skins are read as computed styles and WebGL pixels in a real browser, with a real terminal under the canvas.
//!
//! THE BACKDROP GROUP'S HOST (#925): the cases its `test.yaml` lists under `cases:` run on ONE
//! launch (a debug CLI for the page hook, init, no seeded cell), each its own pass or fail: E87 on
//! the free canvas, E87_fit in the page's own default view (fit, #905), E73 (the cell chrome,
//! `../E73_cell_chrome/case.rs`), E71 (the full view's return, `../E71_full_return/case.rs`). E87
//! runs first: its check 4 wants the skin agent's record to pick none, and no case sets it. Each
//! case makes its cells by the page's own `create`; between cases the reset deletes every cell the
//! last one left (the main canvas's children against the launch's) and puts the skin's and the
//! background's picks back as the launch had them; each case closes its pages with their origin's
//! localStorage cleared (`reset::clear_page`), so the next one opens a fresh page, no view
//! remembered. Every check keeps its old name after `<case>: `.

use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::page_hook;
use fantastic_e2e::browser::reset;
use fantastic_e2e::ui::Ui;
use fantastic_e2e::browser::rig::{split_place, with, Rig};
use fantastic_e2e::group::{self, Case, Fut};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::truthy;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

#[path = "../E73_cell_chrome/case.rs"]
mod e73;
#[path = "../E71_full_return/case.rs"]
mod e71;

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
    // closed with its origin's localStorage cleared: the next case opens a fresh page (#925)
    reset::clear_page(rig, pg).await?;
    res
}

/// The checks of case `case` from its facts, each named `<case>: <its name>`.
fn score(info: &Map<String, Value>, r: &mut Checks, fit: bool, case: &str) {
    let mut set = |name: &str, ok: bool| r.set(&format!("{case}: {name}"), ok);
    // the terminal's colours are read on the free canvas only (fit shows the panel)
    let term = |k: &str, want: &str| fit || g(info, k) == want;
    set("1 a plain tab is dark on the web backdrop", g(info, "1_skin") == "dark" && g(info, "1_backdrop") == "web");
    set(
        "2 dark's computed styles are the dark tokens'",
        g(info, "2_body") == "rgb(6, 6, 12)"
            && g(info, "2_bezel") == "rgba(15, 15, 25, 0.88)"
            && g(info, "2_accent") == "rgb(183 140 255)"
            && g(info, "2_drawn") == "drawn"
            && term("2_term_fg", "#e5e5e5"),
    );
    let refused = g(info, "3_refused").as_object().cloned().unwrap_or_default();
    let stock: Vec<&str> = g(info, "3_get")["stock"].as_array().map(|a| a.iter().filter_map(|s| s["name"].as_str()).collect()).unwrap_or_default();
    set(
        "3 the skin agent answers its stock skins; skin, list, use and add are unknown verbs of the canvas, delete is its system verb (bad_arg); nothing changes",
        stock == ["day", "dark", "glass", "ember"]
            && refused.len() == 5
            && refused.iter().all(|(k, v)| if k == "delete" { v == "bad_arg" } else { v == "unhandled" })
            && g(info, "3_unchanged") == &json!(true),
    );
    let rec = g(info, "4_record");
    set("4 the skin agent's record picks no skin", rec.get("skin").is_some_and(Value::is_null));
    set(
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

/// Make a cell live on the main canvas as the page makes one (the canvas's `create`, the page's
/// own line): the record's place keys become the cell's meta. A refusal is an error.
async fn create(rig: &Rig, rec: &Value) -> Result<()> {
    let (fields, meta) = split_place(rec);
    let id = fields.get("id").and_then(Value::as_str).unwrap_or("?").to_string();
    let mut p = json!({"type": "create", "record": fields});
    if let Some(m) = meta {
        p["meta"] = m;
    }
    let reply = rig.page_call(CANVAS, CANVAS, p).await?;
    if let Some(e) = reply.get("error") {
        return Err(format!("create {id}: {e}").into());
    }
    Ok(())
}

/// Case E87 (`fit` false: the free canvas) or E87_fit (`fit`: the page's own default view, fit,
/// #905): the panel, then the terminal, made by the page's `create`; its checks on `r` as
/// `<case>: <name>`, its facts in `info` under the case id.
async fn case(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>, id: &str, fit: bool) -> Result<()> {
    let mut facts: Map<String, Value> = Map::new();
    let res: Result<()> = async {
        // the panel first: fit draws the first agent alone
        let panel = rig.panel_record("a", "e87_a", PANEL, "", IDLE, &json!({}))?;
        create(rig, &with(panel, json!({"x": 120, "y": 120, "w": 320, "h": 200}))).await?;
        create(rig, &with(terminal(), json!({"x": 520, "y": 120, "w": 360, "h": 220}))).await?;
        let start = rig.cell_call(CELL, json!({"type": "start", "pty": {"cols": 80, "rows": 24}})).await?;
        facts.insert("start".into(), start);
        // the background is picked by name on the background agent: check 6 reads its record back
        facts.insert("bg_set".into(), rig.page_call(CANVAS, "kernel", json!({"type": "update_agent", "id": BACKGROUND, "background": BG})).await?);
        run(rig, &mut facts, fit).await
    }
    .await;
    if res.is_ok() {
        score(&facts, r, fit, id);
    }
    info.insert(id.into(), Value::Object(facts));
    res
}

/// The case of the page's own default view (fit, #905): its page opens with no view remembered.
const E87_FIT: &str = "E87_fit";
/// The group's one launch state: a debug CLI (the page hook), init, no seeded cell.
const LAUNCH: &str = "page hook, no seed";

/// The group's cases in their order, each with its own budget: E73's and E71's old limits; E87's
/// 180 s held its two passes, each with its own launch, so each pass has half.
fn cases() -> Vec<Case> {
    vec![
        Case::new("E87", LAUNCH, 90.0),
        Case::new(E87_FIT, LAUNCH, 90.0),
        Case::new("E73", LAUNCH, 150.0),
        Case::new("E71", LAUNCH, 120.0),
    ]
}

static DIR: OnceLock<PathBuf> = OnceLock::new();
/// The world once its cases are done ([`end`]): the verdict is written from its rig and checks.
static DONE: Mutex<Option<World>> = Mutex::new(None);

/// ONE LAUNCH FOR THE GROUP (#925): its host, started once; each case reset by calls.
struct World {
    rig: Rig,
    /// The main canvas's cells at launch: a reset deletes every other.
    base: BTreeSet<String>,
    /// The skin agent's pick at launch: a reset puts it back.
    skin: Value,
    /// The background agent's pick at launch: a reset puts it back.
    background: Value,
    /// Every case's checks, `<case>: <name>`.
    r: Checks,
    /// Every case's facts, under its id.
    info: Map<String, Value>,
}

/// What agent `agent` (the skin or the background agent) picks: its record field of its own name, from its reflect.
async fn picked(rig: &Rig, agent: &str) -> Result<Value> {
    let reply = rig.page_call(CANVAS, agent, json!({"type": "reflect"})).await?;
    if let Some(e) = reply.get("error") {
        return Err(format!("{agent} reflect: {e}").into());
    }
    Ok(reply.get(agent).cloned().unwrap_or(Value::Null))
}

/// Put agent `agent`'s pick back to `was`, as the page writes it (`update_agent`), when a case changed it.
async fn put_back(rig: &Rig, agent: &str, was: &Value) -> Result<()> {
    if picked(rig, agent).await? == *was {
        return Ok(());
    }
    let mut p = json!({"type": "update_agent", "id": agent});
    p[agent] = was.clone();
    let reply = rig.page_call(CANVAS, "kernel", p).await?;
    if let Some(e) = reply.get("error") {
        return Err(format!("{agent} back to {was}: {e}").into());
    }
    Ok(())
}

/// Unlock every cell of the main canvas not in `base` that holds its delete lock (a case that
/// stopped between its two 🔒 presses leaves one): its delete would be refused.
async fn unlock_new(rig: &Rig, base: &BTreeSet<String>) -> Result<()> {
    let st = rig.canvas_state(CANVAS).await?;
    for c in st["cells"].as_array().into_iter().flatten() {
        let Some(id) = c["id"].as_str() else { continue };
        if c["delete_lock"] == true && !base.contains(id) {
            let reply = rig.page_call(CANVAS, CANVAS, json!({"type": "lock", "id": id, "on": false})).await?;
            if let Some(e) = reply.get("error") {
                return Err(format!("unlock {id}: {e}").into());
            }
        }
    }
    Ok(())
}

fn launch(_: &str) -> Fut<'_, World> {
    Box::pin(async move {
        let dir = DIR.get().ok_or("the group's test dir is not set")?;
        let mut rig = Rig::new(dir, false)?;
        rig.page_hook = true;
        rig.build(&[], None).await?;
        rig.make_home()?;
        let first: Result<(BTreeSet<String>, Value, Value)> = async {
            rig.init(&[], &[], false).await?;
            Ok((reset::children(&rig, CANVAS).await?, picked(&rig, SKIN).await?, picked(&rig, BACKGROUND).await?))
        }
        .await;
        match first {
            Ok((base, skin, background)) => Ok(World { rig, base, skin, background, r: Checks::new(), info: Map::new() }),
            Err(e) => {
                rig.stop().await;
                Err(e)
            }
        }
    })
}

fn reset_world<'a>(w: &'a mut World, c: &'a Case) -> Fut<'a, ()> {
    Box::pin(async move {
        // every cell the last case left: its creates, and what its page made
        unlock_new(&w.rig, &w.base).await?;
        reset::delete_new(&w.rig, CANVAS, CANVAS, &w.base).await?;
        put_back(&w.rig, SKIN, &w.skin).await?;
        put_back(&w.rig, BACKGROUND, &w.background).await?;
        // E87_fit opens on the page's own default (fit, #905), every other case on the free canvas
        w.rig.view = (c.id != E87_FIT).then(|| "spatial".to_string());
        Ok(())
    })
}

fn play<'a>(w: &'a mut World, c: &'a Case) -> Fut<'a, ()> {
    Box::pin(async move {
        let World { rig, r, info, .. } = w;
        match c.id.as_str() {
            "E87" => case(rig, r, info, &c.id, false).await,
            E87_FIT => case(rig, r, info, &c.id, true).await,
            "E73" => e73::case(rig, r, info, &c.id).await,
            "E71" => e71::case(rig, r, info, &c.id).await,
            other => Err(format!("{other}: no case of this group").into()),
        }
    })
}

fn end(mut w: World) -> Fut<'static, ()> {
    Box::pin(async move {
        w.rig.stop().await;
        *DONE.lock().map_err(|_| "a poisoned lock")? = Some(w);
        Ok(())
    })
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let _ = DIR.set(ctx.dir.clone());
    let spec: Value = serde_yaml::from_str(&std::fs::read_to_string(ctx.dir.join("test.yaml"))?)?;
    let listed: Vec<String> = spec["cases"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
    let outcomes = group::run(&group::pick(&cases(), &listed)?, launch, reset_world, play, end).await;
    let done = DONE.lock().map_err(|_| "a poisoned lock")?.take();
    let Some(mut w) = done else {
        // the launch failed: every case failed with it, and no rig is left to write the summary
        let (ok, note) = group::verdict(&outcomes);
        return Ok(Outcome::of(ok, note));
    };
    // a case that did not end (an error, its budget) fails on its own line; the checks it made stay
    for o in outcomes.iter().filter(|o| !o.ok) {
        w.r.set(&o.note, false);
    }
    w.info.insert("cases".into(), Value::Object(outcomes.iter().map(|o| (o.id.clone(), json!(o.note))).collect()));
    Ok(w.r.finish(&mut w.rig, w.info, 3000))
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
        score(&dark_native(), &mut r, false, "E87");
        assert!(!r.failed().contains(&"E87: 6 native: glass, a transparent page, translucent bezels, no background drawn, its record kept, the terminal's glass fg"));
        let mut opaque = dark_native();
        opaque.insert("6_bezel".into(), json!("rgba(15, 15, 25, 0.9)"));
        let mut r = Checks::new();
        score(&opaque, &mut r, false, "E87_fit");
        assert!(r.failed().iter().any(|n| n.starts_with("E87_fit: 6 native")));
    }

    #[test]
    fn the_test_yaml_lists_the_cases_in_their_order() {
        let spec: Value = serde_yaml::from_str(include_str!("test.yaml")).unwrap();
        let listed: Vec<&str> = spec["cases"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        let ids: Vec<String> = cases().into_iter().map(|c| c.id).collect();
        assert_eq!(listed, ids);
        assert_eq!(ids[0], "E87", "E87 first: no case may set the skin agent's record before its check 4");
    }

    #[test]
    fn the_terminal_is_one_exec_agent() {
        let t = terminal();
        assert_eq!(t["id"], CELL);
        assert_eq!(t["handler_module"], "exec_bridge.tools");
        assert!(PANEL.starts_with("export function mount(ctx)"));
    }
}
