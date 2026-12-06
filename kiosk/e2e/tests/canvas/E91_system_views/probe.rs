//! E91 system_views — the six system agents' cells (#55), on any OS.
//!
//! The agents are made by hand with their real handler modules, each a child of the
//! canvas (`canvas_root`) created with `meta` (the canvas places it; the canvas reaches its
//! children by position: no grant fields); each frame draws the bundle's renderer
//! (`fantastic-system-agents/src/renderers/<id>.js`) in the frame body's shadow root, its
//! controls the agent's own `web_call` (`ctx.agent.call`). The OS ports are Linux's, so a
//! fixture state is pushed as the agent's own `state` event (the operator's emit, what the
//! agent does itself after a change): the cell draws it without any OS.
//!
//! For each of power, audio, network, notifications, displays and lock:
//!  a) the fixture is drawn (battery 71%, two sinks, the SSIDs, two notifications, an
//!     output with a mode and a backlight, the lock's auto-lock minutes);
//!  b) `{available: false, why}` shows the why and no enabled control;
//!  c) each control driven (audio range and mute, network deactivate and scan,
//!     notifications dismiss, displays brightness, lock Lock and set auto-lock) makes a
//!     call on THAT agent, with a verb in that view's `calls`, and on no other agent;
//!     a control is driven only while the real agent does not report `available: true`
//!     (off Linux the handler is not even registered: the call is refused; on Linux
//!     without the service it is `unavailable`): with a real OS behind it nothing is
//!     clicked, so no test run suspends a machine or mutes its speakers;
//!  d) the renderer's source names no target (it has `ctx.agent` only: no `fantastic.send/
//!     watch/emit`), and the host's log holds no call from the cell to `kernel`, `exec` or `files`;
//!  e) no page error.
//!
//! Run it with the kiosk's binary as `FANTASTIC_BIN` (`kiosk/target/debug/fantastic-kiosk`);
//! the base's rig is used, not changed.

use fantastic_e2e::browser::kiosk::{emit_state, rust_facts};
use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::oslayer::read_lossy;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::truthy;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::Path;

pub const PROBE: Probe = Probe { id: "system_views", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const IDS: [&str; 6] = ["power", "network", "audio", "displays", "notifications", "lock"];
const CANVAS: &str = "canvas_root";

fn fixture(agent: &str) -> Value {
    match agent {
        "power" => json!({"available": true, "on_battery": true, "lid_closed": false, "sleeping": false,
            "battery": {"percent": 71, "state": "discharging", "time_to_empty_s": 7260, "time_to_full_s": 0, "warning": "none"},
            "can": {"power_off": "yes", "reboot": "yes", "suspend": "yes", "hibernate": "no"}}),
        "audio" => json!({"available": true,
            "sinks": [{"id": 71, "name": "alsa_output.a", "description": "E91 Speakers", "volume": 0.7, "muted": false, "default": true},
                      {"id": 72, "name": "alsa_output.b", "description": "E91 Headphones", "volume": 0.25, "muted": false, "default": false}],
            "sources": []}),
        "network" => json!({"available": true, "state": "connected_site", "connectivity": "full", "wireless": {"enabled": true, "hardware_enabled": true},
            "devices": [{"iface": "e91-eth0", "kind": "ethernet", "state": "activated", "connection": "E91 wired", "ip4": ["10.0.2.15/24"]}],
            "access_points": [{"ssid": "e91-home", "strength": 80, "security": "wpa-psk", "frequency_mhz": 2412, "active": false, "known": true},
                              {"ssid": "e91-cafe", "strength": 40, "security": "open", "frequency_mhz": 5180, "active": false, "known": false}],
            "known": [{"uuid": "e91-uuid-1", "id": "E91 wired", "kind": "ethernet", "autoconnect": true}], "busy": false}),
        "notifications" => json!({"available": true, "server": "owned", "do_not_disturb": false,
            "items": [{"id": 901, "app": "e91-app", "summary": "e91 first", "body": "first body", "urgency": "normal", "actions": [], "at_ms": 1, "expires_ms": null},
                      {"id": 902, "app": "e91-app", "summary": "e91 second", "body": "", "urgency": "low", "actions": [], "at_ms": 2, "expires_ms": null}]}),
        "displays" => json!({"available": true,
            "outputs": [{"name": "E91-1", "make": "Acme", "model": "Panel", "enabled": true, "transform": "normal", "scale": 1,
                         "modes": [{"width": 1920, "height": 1080, "refresh_mhz": 60000, "current": true}]}],
            "backlight": {"name": "e91-bl", "value": 0.5}}),
        _ => json!({"available": true, "locked": false, "has_pin": true, "auto_lock_min": 17, "failures": 0, "retry_at_ms": 0}),
    }
}

/// The rest of an unavailable state, where the agent's own carries more than `why` (power's `can`).
fn unavailable(agent: &str) -> Value {
    if agent == "power" {
        json!({"on_battery": false, "battery": null, "lid_closed": null, "sleeping": false,
               "can": {"power_off": "unavailable", "reboot": "unavailable", "suspend": "unavailable", "hibernate": "unavailable"}})
    } else {
        json!({})
    }
}

/// What the fixture must show, as (css selector, text it holds) in the cell.
fn shows(agent: &str) -> &'static [(&'static str, &'static str)] {
    match agent {
        "power" => &[("#battery", "71%"), ("#line", "on battery")],
        "audio" => &[("#sinks", "E91 Speakers"), ("#sinks", "70%"), ("#sinks", "25%")],
        "network" => &[("#aps", "e91-home"), ("#aps", "e91-cafe"), ("#devices", "e91-eth0"), ("#known", "E91 wired")],
        "notifications" => &[("#items", "e91 first"), ("#items", "e91 second"), ("#line", "owned")],
        "displays" => &[("#outputs", "E91-1"), ("#outputs", "1920x1080")],
        _ => &[("#line", "unlocked"), ("#auto", "min")],
    }
}

/// (css selector clicked or changed, value to set (a range or number), the verb it must call).
fn controls(agent: &str) -> &'static [(&'static str, Option<&'static str>, &'static str)] {
    match agent {
        "power" => &[("#buttons button[data-v=suspend]", None, "suspend")],
        "audio" => &[("#sinks .row input[type=range]", Some("0.4"), "set_volume"), ("#sinks .row [data-a=mute]", None, "set_mute")],
        "network" => &[("#devices [data-off]", None, "deactivate"), ("#scan", None, "scan")],
        "notifications" => &[("#items [data-d]", None, "dismiss")],
        "displays" => &[("#light input[type=range]", Some("30"), "set_brightness")],
        _ => &[("#lock", None, "lock"), ("#set", None, "set_auto_lock")],
    }
}

fn renderer_js(src: &Path, agent: &str) -> Result<String> {
    Ok(std::fs::read_to_string(src.join("renderers").join(format!("{agent}.js")))?)
}

/// Every target the renderer's source names beside its own agent: each first argument of a
/// `fantastic.send/watch/emit` (the old page global: a renderer reaches its agent through
/// `ctx.agent` alone).
fn scan_targets(js: &str, agent: &str) -> Vec<String> {
    assert!(js.contains(&format!("const ID = \"{agent}\";")), "{agent}: the renderer has no `const ID = \"{agent}\"`");
    assert!(js.contains("export function mount(ctx)"), "{agent}: the renderer has no `export function mount(ctx)`");
    Regex::new(r"fantastic\.(?:send|watch|emit)\(\s*([^,)]+)").expect("regex").captures_iter(js).map(|m| m[1].trim().to_string()).collect()
}

/// `expr` evaluated in the cell of agent `agent` (its frame's id): `document` is the frame
/// body's shadow root (its `body` the renderer's `.view`); null while it has not drawn.
fn in_cell(agent: &str, expr: &str) -> String {
    format!(
        "(()=>{{const b=document.querySelector('.agent-frame[data-id='+JSON.stringify({})+'] .frame-body'); const r=b&&b.shadowRoot; if(!r) return null;\
         const doc=new Proxy(r,{{get(t,k){{if(k==='body') return t.querySelector('.view')||t.host; const v=Reflect.get(t,k,t); return typeof v==='function'?v.bind(t):v;}}}});\
         try{{return ((document)=>({expr}))(doc)}}catch(e){{return 'ERR '+e}}}})()",
        serde_json::to_string(agent).expect("string")
    )
}

async fn cell_js(pg: &Page, agent: &str, expr: &str) -> Result<Value> {
    pg.js(&in_cell(agent, expr)).await
}

async fn cell_until(pg: &Page, agent: &str, expr: &str, secs: f64) -> Result<bool> {
    // the cell's own value is read through the page's event wait; an `ERR …` read is no hit
    pg.until(&format!("(() => {{ const v = {}; return !!v && !(typeof v === 'string' && v.startsWith('ERR')); }})()", in_cell(agent, expr)), secs).await
}

/// (sender, verb) for every logged call on `agent`.
fn host_calls(log: &str, agent: &str) -> Vec<(String, String)> {
    let re = Regex::new(&format!(r"(?m)^\[\d+\] (?:(\S+) → )?(\S*\|)?{} call (\w+)", regex::escape(agent))).expect("regex");
    re.captures_iter(log).map(|m| (m.get(1).map_or(String::new(), |x| x.as_str().to_string()), m[3].to_string())).collect()
}

fn log_text(rig: &Rig) -> String {
    read_lossy(&rig.log)
}

fn js(s: &str) -> String {
    serde_json::to_string(s).expect("string")
}

async fn body(rig: &Rig, src: &Path, facts: &BTreeMap<String, (String, Vec<String>)>, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let mut refused: BTreeMap<String, Value> = BTreeMap::new();
    for (i, a) in IDS.iter().enumerate() {
        let (module, _) = &facts[*a];
        let (x, y) = (40 + 520 * (i % 3), 40 + 420 * (i / 3));
        let made = rig
            .op("kernel", json!({"type": "create_agent", "parent_id": CANVAS, "id": a, "handler_module": module, "display_name": a, "meta": {"x": x, "y": y, "w": 500, "h": 400}}))
            .await;
        // an agent the kernel refused to make has no cell: what waits on its cell fails at once
        // (nothing waits on an effect whose cause never happened)
        if made.get("error").is_some() {
            refused.insert(a.to_string(), made.clone());
        }
        r.set(&format!("0 {a} is made"), made.get("error").is_none());
    }
    info.insert("refused".into(), json!(refused));
    let places = rig.rects(CANVAS).await?;
    for a in IDS {
        r.set(&format!("0 {a} is placed"), places.get(a).is_some_and(|p| p.get("w").is_some()));
    }
    // whether the real agent is a refusal here: only then is a control driven
    let mut real = BTreeMap::new();
    for a in IDS {
        real.insert(a, rig.op(a, json!({"type": "state"})).await);
    }
    info.insert("real_available".into(), json!(IDS.iter().map(|a| (a.to_string(), real[a]["available"].clone())).collect::<Map<_, _>>()));

    for a in IDS {
        let up = !refused.contains_key(a) && cell_until(pg, a, "document.body.children.length > 0", 30.0).await?;
        r.set(&format!("1 {a}: the cell's view is mounted"), up);
    }
    for a in IDS.iter().filter(|a| !refused.contains_key(**a)) {
        emit_state(rig.port, a, &fixture(a)).await?;
    }
    for a in IDS {
        let mut shown = !refused.contains_key(a);
        for (sel, text) in shows(a) {
            shown = shown && cell_until(pg, a, &format!("(document.querySelector({})?.textContent||'').includes({})", js(sel), js(text)), 15.0).await?;
        }
        r.set(&format!("2 {a}: the cell draws the fixture"), shown);
    }
    r.set("2b audio: two sinks are two rows", cell_js(pg, "audio", "document.querySelectorAll('#sinks .row').length").await? == json!(2));
    r.set("2c lock: the auto-lock minutes are in the box", cell_js(pg, "lock", "document.getElementById('min')?.value").await? == json!("17"));
    r.set(
        "2d network: both APs and the saved connection are rows",
        cell_js(pg, "network", "document.querySelectorAll('#aps .row').length").await?.as_u64().unwrap_or(0) >= 3,
    );
    // b) unavailable: the why, no enabled control
    for a in IDS {
        if refused.contains_key(a) {
            r.set(&format!("3 {a}: unavailable shows its why and no control"), false);
            continue;
        }
        let why = format!("E91 {a} has no OS here");
        let mut st = unavailable(a);
        st["available"] = json!(false);
        st["why"] = json!(why);
        emit_state(rig.port, a, &st).await?;
        let ok = cell_until(pg, a, &format!("document.body.textContent.includes({})", js(&why)), 15.0).await?;
        let live = cell_js(pg, a, "[...document.querySelectorAll('button:not([disabled]), input, select')].length").await?;
        r.set(&format!("3 {a}: unavailable shows its why and no control"), ok && live == json!(0));
        info.insert(format!("3_{a}_controls"), live);
    }
    // c) the controls call their own agent, with their own verbs
    let mark = log_text(rig).chars().count();
    let log0 = log_text(rig);
    let others: BTreeMap<&str, usize> = IDS.iter().map(|a| (*a, host_calls(&log0, a).len())).collect();
    let driven: Vec<&str> = IDS.iter().copied().filter(|a| !refused.contains_key(*a) && real[a]["available"] != json!(true)).collect();
    info.insert("driven".into(), json!(driven));
    for a in &driven {
        let a = *a;
        emit_state(rig.port, a, &fixture(a)).await?;
        let (s0, t0) = shows(a)[0];
        cell_until(pg, a, &format!("(document.querySelector({})?.textContent||'').includes({})", js(s0), js(t0)), 15.0).await?;
        for (sel, val, verb) in controls(a) {
            let before = host_calls(&log_text(rig), a).len();
            // a redraw (an event) may replace the control: find it again, then act
            let act = match val {
                None => format!("(()=>{{const e=document.querySelector({}); if(!e) return false; e.click(); return true}})()", js(sel)),
                Some(v) => format!(
                    "(()=>{{const e=document.querySelector({}); if(!e) return false; e.value={}; e.dispatchEvent(new Event('input',{{bubbles:true}})); e.dispatchEvent(new Event('change',{{bubbles:true}})); return true}})()",
                    js(sel),
                    js(v)
                ),
            };
            let clicked = truthy(&cell_js(pg, a, &act).await?);
            // the renderer's `web_call` is the transport; the agent's own call of the verb follows it:
            // the host log's own file events end the wait (the guard bounds a miss)
            let log = rig.log.clone();
            let from_log = |log: &Path| -> Vec<(String, String)> { host_calls(&read_lossy(log), a).into_iter().skip(before).collect() };
            fantastic_e2e::fswatch::until(&rig.log, || from_log(&log).iter().any(|(_, v)| v == verb), 10.0).await;
            let got: Vec<(String, String)> = from_log(&log);
            info.insert(format!("4_{a}_{verb}"), json!({"clicked": clicked, "calls": got}));
            let own = &facts[a].1;
            r.set(
                &format!("4 {a}: {verb} is called on {a}, a verb of its view"),
                clicked && got.iter().any(|(_, v)| v == verb) && got.iter().filter(|(_, v)| v != "web_call").all(|(_, v)| own.contains(v)),
            );
            let err = cell_until(pg, a, "(document.getElementById('err')?.textContent||'').length > 0", 10.0).await?;
            r.set(&format!("4b {a}: {verb} refused, the cell shows the err line"), err);
            emit_state(rig.port, a, &fixture(a)).await?;
            cell_until(pg, a, &format!("(document.querySelector({})?.textContent||'').includes({})", js(s0), js(t0)), 15.0).await?;
        }
    }
    // d) no other target
    let text = log_text(rig);
    let window: String = text.chars().skip(mark).collect();
    let gained: BTreeMap<&str, usize> = IDS.iter().map(|a| (*a, host_calls(&text, a).len() - others[a])).collect();
    info.insert("5_calls_gained".into(), json!(gained));
    r.set("4c a driven cell calls only its own agent", IDS.iter().all(|a| if driven.contains(a) { gained[a] > 0 } else { gained[a] == 0 }));
    let reached: Vec<String> =
        Regex::new(r"(?m)^\[\d+\] (?:kernel|exec) call \w+").expect("regex").find_iter(&window).map(|m| m.as_str().to_string()).collect();
    info.insert("5_kernel_exec_calls".into(), json!(reached));
    for a in IDS {
        let extra = scan_targets(&renderer_js(src, a)?, a);
        r.set(&format!("5 {a}: the view's source names only its own ID"), extra.is_empty());
        info.insert(format!("5_{a}_other_targets"), json!(extra));
        r.set(&format!("5b {a}: the controls made no call on kernel or exec"), reached.is_empty());
    }
    let errs = page_errors(&pg.logs());
    r.set("6 no page errors", errs.is_empty());
    info.insert("page_errors".into(), json!(errs));
    Ok(())
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let src = ctx.repo.join("kiosk/src/fantastic-system-agents/src");
    let mut facts = BTreeMap::new();
    for a in IDS {
        facts.insert(a.to_string(), rust_facts(&src, a)?);
    }
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    rig.init(&[], &[], false).await?;
    let (mut r, mut info) = (Checks::default(), Map::new());
    let res = async {
        let rp = rig.page(1700, 900, &[]).await?;
        let res = body(&rig, &src, &facts, &rp, &mut r, &mut info).await;
        rig.close_page(rp).await?;
        res
    }
    .await;
    rig.stop().await;
    res?;
    Ok(r.finish(&mut rig, info, 3000))
}
