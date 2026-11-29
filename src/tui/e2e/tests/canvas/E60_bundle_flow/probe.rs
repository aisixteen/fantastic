//! E60 bundle_flow — a python agent's whole life on the canvas (a → f): made from
//! the double-click, edited live, kept across a restart, bundled into a release that
//! lives on its own, and updated by an AI — which must tell the BUNDLE (code, every
//! instance) from the AGENT (an instance).
//!
//! The Rust twin of `probe.py` (#779 wave 5a). `test.yaml` still runs the Python probe
//! until the canvas phase validates this one; run it by hand with
//! `fantastic-e2e probe src/tui/e2e/tests/canvas/E60_bundle_flow`.

use fantastic_e2e::browser::dev_surface::frame_eval;
use fantastic_e2e::mcp::session::result_of;
use fantastic_e2e::browser::rig::{ask, saved_dir, say, wait_quiet, Rig};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "bundle_flow", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const RELEASE: &str = "release_agent";

/// Poll `pred` for `secs` (the shared `kernel_fx::until`).
async fn until<F, Fut>(secs: f64, mut pred: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    fantastic_e2e::kernel_fx::until(Duration::from_secs_f64(secs), || {
        let f = pred();
        async move { Ok(f.await) }
    })
    .await
    .unwrap_or(false)
}

/// One call into the running kernel through its MCP channel: the ack, then the
/// result from the session's settle notification (#795).
async fn send(rig: &Rig, target: &str, payload: Value) -> Value {
    result_of(&rig.proj.join(".fantastic"), target, payload, 60.0).await
}

struct Ctl {
    state: PathBuf,
    replies: std::sync::Mutex<Map<String, Value>>,
}

impl Ctl {
    async fn hello(&self, agent: &str) -> String {
        let r = result_of(&self.state, agent, json!({"type": "hello"}), 60.0).await;
        let g = match &r["greeting"] {
            Value::Null => String::new(),
            Value::String(s) => s.clone(),
            o => o.to_string(),
        };
        self.replies.lock().expect("replies").insert(agent.to_string(), r);
        g
    }
}

async fn panel_text(pg: &Page) -> Result<String> {
    let v = frame_eval(pg, "document.body ? document.body.innerText : ''", None).await?;
    Ok(v.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("\n"))
}

fn edit(path: &Path, old: &str, new: &str) -> Result<()> {
    let t = std::fs::read_to_string(path)?;
    std::fs::write(path, t.replace(old, new))?;
    Ok(())
}

/// The first `py_*` bundle holding an `agent.py`.
fn dev_bundle(bundles: &Path) -> Option<String> {
    let mut v: Vec<String> = std::fs::read_dir(bundles)
        .ok()?
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("py_") && e.path().join("agent.py").is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v.into_iter().next()
}

fn set(r: &mut Map<String, Value>, k: &str, v: bool) {
    r.insert(k.to_string(), json!(v));
}

fn got(r: &Map<String, Value>, k: &str) -> bool {
    r.get(k).and_then(Value::as_bool).unwrap_or(false)
}

async fn drive(rig: &mut Rig, r: &mut Map<String, Value>, info: &mut Map<String, Value>, replies: &mut Map<String, Value>) -> Result<()> {
    let bundles: PathBuf = rig.proj.join(".fantastic").join("bundles");
    let ask_s = rig.limits["ask_seconds"].as_f64().unwrap_or(0.0);
    let quiet = rig.limits["quiet_seconds"].as_f64().unwrap_or(0.0);
    {
        let rp = rig.page(1900, 1100, &[]).await?;
        let ctl = Ctl { state: rig.proj.join(".fantastic"), replies: std::sync::Mutex::new(Map::new()) };
        // a) the AI is set up: its saved set-up is the default (its cell opens on the first ask, f)
        set(r, "ai_ready", saved_dir(&rig.home).join(".preferred").exists());
        // b) double-click → python agent
        for c in [1, 2] {
            rp.mouse("mousePressed", 900.0, 500.0, c, 0).await?;
            rp.mouse("mouseReleased", 900.0, 500.0, c, 0).await?;
        }
        rp.until("!!document.querySelector('.action-popup input')", 10.0).await?;
        rp.js("(()=>{const t=[...document.querySelectorAll('.action-popup .tile')].find(e=>(e.querySelector('.lb')||{}).textContent==='python agent'); if(t) t.dispatchEvent(new MouseEvent('mousedown',{bubbles:true}))})()").await?;
        let made = until(20.0, || async { dev_bundle(&bundles).is_some() }).await;
        set(r, "bundle_made", made);
        let dev = if made { dev_bundle(&bundles).unwrap_or_default() } else { String::new() };
        let inst = format!("{dev}_1");
        info.insert("dev".into(), json!(dev));
        let v = made && until(15.0, || async { rig.host_record(&inst).is_some() }).await;
        set(r, "instance_made", v);
        let v = got(r, "instance_made")
            && rp
                .until(
                    "[...document.querySelectorAll('.agent-frame')].some(f=>f.dataset.side==='host' && (f.querySelector('iframe')||{}).srcdoc && f.querySelector('iframe').srcdoc.includes('python agent'))",
                    20.0,
                )
                .await?;
        set(r, "view_shown", v);
        let v = got(r, "instance_made") && until(20.0, || async { ctl.hello(&inst).await == "hello, world" }).await;
        set(r, "hello_works", v);
        // c) edit the logic, then the view — each takes effect at once
        if got(r, "hello_works") {
            edit(&bundles.join(&dev).join("agent.py"), "f\"hello, {", "f\"hi there, {")?;
            let v = until(20.0, || async { ctl.hello(&inst).await == "hi there, world" }).await;
            set(r, "logic_live", v);
            edit(&bundles.join(&dev).join("panel.html"), "<h3>python agent</h3>", "<h3>python agent</h3><p>view-two</p>")?;
            let v = rp.until("[...document.querySelectorAll('.agent-frame iframe')].some(i=>(i.srcdoc||'').includes('view-two'))", 15.0).await?;
            set(r, "view_live", v);
        }
        // e) bundle it: a release that lives its own life
        if got(r, "logic_live") {
            fantastic_e2e::oslayer::copy_tree(&bundles.join(&dev), &bundles.join(RELEASE))?;
            let rel1 = format!("{RELEASE}_1");
            let loaded = until(20.0, || async {
                !send(rig, "kernel", json!({"type": "create_agent", "parent_id": "canvas_root", "id": rel1, "handler_module": RELEASE})).await.as_object().is_some_and(|m| m.contains_key("error"))
                    || rig.host_record(&rel1).is_some()
            })
            .await;
            let v = loaded && until(20.0, || async { ctl.hello(&rel1).await == "hi there, world" }).await;
            set(r, "release_loaded", v);
            if got(r, "release_loaded") {
                edit(&bundles.join(&dev).join("agent.py"), "f\"hi there, {", "f\"dev-three, {")?;
                let changed = until(20.0, || async { ctl.hello(&inst).await == "dev-three, world" }).await;
                let v = changed && ctl.hello(&rel1).await == "hi there, world";
                set(r, "independent", v);
            }
        }
        *replies = ctl.replies.lock().expect("replies").clone();
        // (the page of a–e is left open across the restart in Python; here it is closed first)
        rig.close_page(rp).await?;
    }
    // d) restart the host: the instance comes back
    rig.stop().await;
    rig.start().await?;
    let dev = info.get("dev").and_then(Value::as_str).unwrap_or("None").to_string();
    let ctl = Ctl { state: rig.proj.join(".fantastic"), replies: std::sync::Mutex::new(replies.clone()) };
    let v = until(30.0, || async {
        let h = ctl.hello(&format!("{dev}_1")).await;
        h == "dev-three, world" || h == "hi there, world"
    })
    .await;
    set(r, "hydrated", v);
    // f) the AI — the bundle (code) vs the agent (an instance)
    if got(r, "independent") && got(r, "hydrated") {
        let rp = rig.page(1900, 1100, &[]).await?;
        let rel1 = format!("{RELEASE}_1");
        let (done1, said1) = ask(
            rig,
            &rp,
            250,
            300,
            &format!("In the bundle `{RELEASE}` (.fantastic/bundles/{RELEASE}/agent.py) make hello greet with 'from-release' instead of 'hi there'. Do not touch the bundle `{dev}`."),
            rig.budget(ask_s, ask_s + 30.0),
            quiet,
        )
        .await?;
        let v = until(20.0, || async { ctl.hello(&rel1).await == "from-release, world" }).await && ctl.hello(&format!("{dev}_1")).await == "dev-three, world";
        set(r, "ai_updates_release", v);
        say(&rp, &format!("Now overwrite the bundle `{RELEASE}` with the code of the bundle `{dev}` (its agent.py)."), 0).await?;
        let done2 = wait_quiet(&rp, rig.budget(ask_s, 20.0), quiet, 0).await?;
        let v = until(20.0, || async { ctl.hello(&rel1).await == "dev-three, world" }).await;
        set(r, "ai_overwrites_release", v);
        info.insert("said1".into(), json!(said1));
        info.insert("pass1_quiet".into(), json!(done1));
        info.insert("pass2_quiet".into(), json!(done2));
        *replies = ctl.replies.lock().expect("replies").clone();
        let _ = panel_text(&rp).await;
        rig.close_page(rp).await?;
    } else {
        *replies = ctl.replies.lock().expect("replies").clone();
    }
    Ok(())
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, true)?;
    if let Some(why) = rig.plug_or_refusal()? {
        return Ok(rig.finish(false, &why));
    }
    rig.build(&[], None).await?;
    let record = rig.plug_record();
    rig.make_home(Some(&record), "plug")?;
    rig.init(&[], &[], false).await?;
    let (mut r, mut info, mut replies) = (Map::new(), Map::new(), Map::new());
    let res = drive(&mut rig, &mut r, &mut info, &mut replies).await;
    rig.stop().await;
    res?;
    let order = [
        "ai_ready", "bundle_made", "instance_made", "view_shown", "hello_works", "logic_live", "view_live", "release_loaded", "independent", "hydrated", "ai_updates_release", "ai_overwrites_release",
    ];
    let checks: Vec<(&str, bool)> = order.iter().map(|k| (*k, got(&r, k))).collect();
    let cj: Map<String, Value> = checks.iter().map(|(k, v)| ((*k).to_string(), json!(v))).collect();
    rig.summary.insert("checks".into(), Value::Object(cj));
    for (k, v) in info {
        rig.summary.insert(k, v);
    }
    rig.summary.insert("hello_replies".into(), Value::Object(replies));
    let ok = checks.iter().all(|(_, v)| *v);
    let note = checks.iter().map(|(k, v)| format!("{k}={}", if *v { "✓" } else { "✗" })).collect::<Vec<_>>().join(" ");
    Ok(rig.finish(ok, &note))
}
