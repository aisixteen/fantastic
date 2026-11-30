//! E87 skins — the one skin per backdrop and the read-only skin agent (phase 4, #49): see README.
//!
//! The Rust twin of `probe.py` (#779 wave 5b). `test.yaml` still runs the Python probe
//! until the canvas phase validates this one; run it by hand with
//! `fantastic-e2e probe src/tui/e2e/tests/canvas/E87_skins`.

use fantastic_e2e::browser::canvas::{host_call, yaml_or_empty};
use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::rig::{html_cell, spot, Rig, FOLDER};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::truthy;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::path::Path;
use std::time::{Duration, Instant};

pub const PROBE: Probe = Probe { id: "skins", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const TERM_VERBS: [&str; 8] = ["watch", "status", "start", "write", "ack", "resize", "output", "paste_image"];
const CELL: &str = "cell_skin0000";
const BACKEND: &str = "exec_bridge_skin0000";

const FRAME: &str = "document.querySelector('.agent-frame[data-id=\"a\"]')";
const BODY: &str = "getComputedStyle(document.body).backgroundColor";
const ACCENT: &str = "getComputedStyle(document.documentElement).getPropertyValue('--fc-color-accent-base').trim()";
const SKIN: &str = "document.documentElement.dataset.skin";
const BACKDROP: &str = "document.documentElement.dataset.backdrop";
const DRAWN: &str = "document.getElementById('bg')?.dataset.background";
const SHELL: &str = r#"window.__FANTASTIC_SHELL__ = Object.freeze({name: "probe", os: "macos", webview: "wkwebview", backdrop: "native"});"#;

fn bezel() -> String {
    format!("getComputedStyle({FRAME}, '::before').backgroundColor")
}

fn term_fg() -> String {
    format!("document.querySelector('.agent-frame[data-id=\"{CELL}\"] .frame-body')?.xterm?.options?.theme?.foreground")
}

/// One terminal cell and its exec agent, as E65 `seeds(1)` makes them.
fn terminal_pair() -> (Value, (String, Value)) {
    let cell = json!({"id": CELL, "handler_module": "terminal_view.ts", "backend_id": BACKEND, "owns_backend": false,
        "can_call": {"$self": "*", BACKEND: TERM_VERBS}, "callable_by": {"$self": "*"},
        "x": 520, "y": 120, "width": 360, "height": 220});
    let host = json!({"id": BACKEND, "handler_module": "exec_bridge.tools", "cwd": ".", "inherit_env": ["*"], "shell": "login", "can_call": {"$self": "*"},
        "callable_by": {"$self": "*", "mcp": ["*"], "user": ["*"], "canvas_root": ["*"], "canvas_ws": ["watch"]}});
    (cell, (FOLDER.to_string(), host))
}

/// The record once `ok(record)` holds — the loader's write landed — or the last one read
/// when it never does.
async fn disk_until(p: &Path, ok: impl Fn(&Value) -> bool, timeout: f64) -> Value {
    let deadline = Instant::now() + Duration::from_secs_f64(timeout);
    let mut d = yaml_or_empty(p);
    while !ok(&d) && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(100)).await;
        d = yaml_or_empty(p);
    }
    d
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

async fn run(rig: &mut Rig, info: &mut Map<String, Value>) -> Result<()> {
    let web = rig.proj.join(".fantastic/web/agents/canvas/agents");
    let skin_yaml = web.join("skin/agent.yaml");
    let bg_yaml = web.join("view_root/agents/background/agent.yaml");
    let pg = rig.page(1400, 900, &[]).await?;
    let res: Result<()> = async {
        // the page's guid is read once the page is open, as the Python lambda reads it per call
        let (guid, port) = (rig.page_guid(), rig.port);
        let call = |payload: Value| {
            let target = format!("{guid}|skin");
            async move { host_call(port, &target, payload).await }
        };
        pg.until("document.querySelectorAll('.agent-frame').length === 2", 20.0).await?;
        pg.until(&format!("!!{}", term_fg()), 20.0).await?;
        // 1-2: dark, the web default
        info.insert("1_skin".into(), pg.js(SKIN).await?);
        info.insert("1_backdrop".into(), pg.js(BACKDROP).await?);
        info.insert("2_body".into(), pg.js(BODY).await?);
        info.insert("2_bezel".into(), pg.js(&bezel()).await?);
        info.insert("2_accent".into(), pg.js(ACCENT).await?);
        pg.until(&format!("{DRAWN} === 'drawn'"), 10.0).await?;
        info.insert("2_drawn".into(), pg.js(DRAWN).await?);
        info.insert("2_term_fg".into(), pg.js(&term_fg()).await?);
        // 3: the skin agent is read only: get and schema answer; list, use, add, delete are unknown verbs
        info.insert("3_get".into(), call(json!({"type": "get", "name": "day"})).await?);
        info.insert("3_schema".into(), call(json!({"type": "schema"})).await?);
        let mut refused = Map::new();
        for v in ["list", "use", "add", "delete"] {
            let reply = call(json!({"type": v, "name": "glass"})).await?;
            refused.insert(v.to_string(), reply.get("reason").cloned().unwrap_or(Value::Null));
        }
        info.insert("3_refused".into(), Value::Object(refused));
        tokio::time::sleep(Duration::from_millis(500)).await;
        info.insert("3_unchanged".into(), pg.js(&format!("{SKIN} === 'dark' && {} === 'rgba(15, 15, 25, 0.88)'", bezel())).await?);
        // 4: the record holds no skin choice
        info.insert("4_record".into(), disk_until(&skin_yaml, |d| d["handler_module"] == "skin.ts", 10.0).await);
        // 5: the backgrounds panel has no Skins or Themes section
        spot(&pg, 900.0, 600.0, "backgrounds").await?;
        pg.until("[...document.querySelectorAll('.bgs h2')].length >= 1", 15.0).await?;
        info.insert("5_headings".into(), pg.js("[...document.querySelectorAll('.bgs h2')].map(h=>h.firstChild.textContent)").await?);
        info.insert("5_skin_rows".into(), pg.js("document.querySelectorAll('.bgs [data-skin]').length").await?);
        info.insert("console_plain".into(), json!(pg.logs().into_iter().filter(|x| !x.contains("WebGL")).take(6).collect::<Vec<_>>()));

        // ── 6: the same canvas, hosted by an (emulated) native shell ──
        pg.cdp("Page.addScriptToEvaluateOnNewDocument", json!({"source": SHELL})).await?;
        pg.open(&rig.url).await?;
        pg.until("!!document.getElementById('canvas')", 30.0).await?;
        pg.until("document.querySelectorAll('.agent-frame').length >= 2", 20.0).await?;
        pg.until(&format!("!!{}", term_fg()), 20.0).await?;
        pg.until(&format!("{DRAWN} === 'none'"), 10.0).await?;
        info.insert("6_skin".into(), pg.js(SKIN).await?);
        info.insert("6_backdrop".into(), pg.js(BACKDROP).await?);
        info.insert("6_body".into(), pg.js(BODY).await?);
        info.insert("6_bezel".into(), pg.js(&bezel()).await?);
        info.insert("6_drawn".into(), pg.js(DRAWN).await?);
        let src = yaml_or_empty(&bg_yaml)["bg_source"].clone();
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

fn score(info: &Map<String, Value>, r: &mut Checks) {
    r.set("1 a plain tab is dark on the web backdrop", g(info, "1_skin") == "dark" && g(info, "1_backdrop") == "web");
    r.set(
        "2 dark's computed styles are the dark tokens'",
        g(info, "2_body") == "rgb(6, 6, 12)"
            && g(info, "2_bezel") == "rgba(15, 15, 25, 0.88)"
            && g(info, "2_accent") == "rgb(183 140 255)"
            && g(info, "2_drawn") == "drawn"
            && g(info, "2_term_fg") == "#e5e5e5",
    );
    let refused = g(info, "3_refused").as_object().cloned().unwrap_or_default();
    r.set(
        "3 get and schema answer; list, use, add and delete are unknown verbs; nothing changes",
        g(info, "3_get")["backdrop"] == "web"
            && truthy(&g(info, "3_schema")["tokens"])
            && refused.len() == 4
            && refused.values().all(|v| v == "unhandled")
            && g(info, "3_unchanged") == &json!(true),
    );
    let rec = g(info, "4_record");
    r.set("4 the skin record holds no skin choice", rec.get("skins").is_none() && rec.get("user_skins").is_none());
    r.set("5 the backgrounds panel has no Skins or Themes section", g(info, "5_headings") == &json!(["Backgrounds"]) && g(info, "5_skin_rows") == &json!(0));
    r.set(
        "6 native: glass, a transparent page, translucent bezels, no background drawn, its record kept, the terminal's glass fg",
        g(info, "6_skin") == "glass"
            && g(info, "6_backdrop") == "native"
            && g(info, "6_body") == "rgba(0, 0, 0, 0)"
            && alpha(g(info, "6_bezel")) < 0.6
            && g(info, "6_drawn") == "none"
            && g(info, "6_bg_record").as_i64().unwrap_or(0) > 0
            && g(info, "6_term_fg") == "#ececec",
    );
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    let mut info: Map<String, Value> = Map::new();
    let res: Result<()> = async {
        let (cell, host) = terminal_pair();
        rig.init(&[html_cell("a", "A", 120, 120, "<p>A</p>", 320, 200), cell], &[host], false).await?;
        run(&mut rig, &mut info).await
    }
    .await;
    rig.stop().await;
    res?;
    let mut r = Checks::new();
    score(&info, &mut r);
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
        score(&dark_native(), &mut r);
        assert!(!r.failed().contains(&"6 native: glass, a transparent page, translucent bezels, no background drawn, its record kept, the terminal's glass fg"));
        let mut opaque = dark_native();
        opaque.insert("6_bezel".into(), json!("rgba(15, 15, 25, 0.9)"));
        let mut r = Checks::new();
        score(&opaque, &mut r);
        assert!(r.failed().iter().any(|n| n.starts_with("6 native")));
    }

    #[test]
    fn the_terminal_pair_is_wired_to_its_backend() {
        let (cell, (parent, host)) = terminal_pair();
        assert_eq!(cell["backend_id"], host["id"]);
        assert_eq!(parent, FOLDER);
        assert_eq!(cell["can_call"][BACKEND].as_array().unwrap().len(), 8);
    }
}
