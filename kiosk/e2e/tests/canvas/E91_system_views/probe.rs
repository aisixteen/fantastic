//! E91 system_views — the six system agents' views and the lock screen (#55, #844), on any OS.
//!
//! The kiosk's own first run makes the agents, children of the sidebar: the test seeds none. The page
//! mounts each one's view in the left column, below what is seen of it; the search box of the agents list
//! finds its row, and a click on that opens it in the main pane, where the test reads and presses it. The OS ports are Linux's, so a fixture state is pushed
//! as the agent's own `state` event (what the agent does itself after a change).
//!
//! The lock screen needs a locked agent, and this machine has no logind for it: its state comes the same
//! way, and what a page reads as it opens, and what `unlock` answers, is told to the page in the agent's
//! place ([`answers_js`]).
//!
//! What is checked is in README.md. Run it with the kiosk's binary as the CLI under test (README.md): the
//! base's rig is used, not changed.

use fantastic_e2e::browser::kiosk::{answers_js, emit_state, rust_facts};
use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::page_hook;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::capture::png;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::oslayer::read_lossy;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::{js, Ui};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::Path;

pub const PROBE: Probe = Probe { id: "system_views", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// The agents, in the order they are played: the lock last, whose view hears the person's input.
const IDS: [&str; 6] = ["power", "network", "audio", "displays", "notifications", "lock"];
const LOCK: &str = "lock";
const SIDEBAR: &str = "sidebar";
const SIZE: (u32, u32) = (1500, 950);
/// A phone's page: its left column is closed.
const PHONE: (i64, i64) = (390, 844);
/// How often the lock's agent takes `activity` (`fantastic_system::lock::ACTIVITY_EVERY_MS`).
const ACTIVITY_EVERY_MS: u64 = 10_000;
/// Digits typed into the lock screen: they must be in no log.
const PIN: &str = "918273645";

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
        _ => lock_state(&json!({})),
    }
}

/// The lock's state, unlocked with a PIN and an idle lock of 17 minutes, `over` on top.
fn lock_state(over: &Value) -> Value {
    let mut st = json!({"available": true, "locked": false, "has_pin": true, "auto_lock_min": 17, "failures": 0, "retry_at_ms": null});
    for (k, v) in over.as_object().into_iter().flatten() {
        st[k] = v.clone();
    }
    st
}

/// The rest of an unavailable state, where the agent's own carries more than `why` (power's `can`).
fn unavailable(agent: &str) -> Value {
    if agent == "power" {
        json!({"on_battery": false, "battery": null, "lid_closed": null, "sleeping": false,
               "can": {"power_off": "unavailable", "reboot": "unavailable", "suspend": "unavailable", "hibernate": "unavailable"}})
    } else if agent == LOCK {
        lock_state(&json!({}))
    } else {
        json!({})
    }
}

/// What the fixture must show, as (css selector, text it holds) in the view.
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

/// (css selector pressed, or changed to the value of a range, the verb it must call).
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

/// What the renderer's source names beside its own agent: a page global's `send`, `watch` or `emit`, and every
/// service of `ctx.page` but `onReconnect`, which only says that the socket came back.
fn scan_targets(js: &str) -> Vec<String> {
    Regex::new(r"fantastic\.(?:send|watch|emit)\b|ctx\.page\.(\w+)|ctx\.bus\b")
        .expect("regex")
        .captures_iter(js)
        .filter(|m| m.get(1).map(|s| s.as_str()) != Some("onReconnect"))
        .map(|m| m[0].to_string())
        .collect()
}

/// `f` (JS over `r`, the shadow root of agent `agent`'s frame in the main pane) in that view; null while it is not drawn.
async fn in_view(ui: &Ui<'_>, agent: &str, f: &str) -> Result<Value> {
    ui.cell(agent).body().eval(&format!("(b) => {{ const r = b.shadowRoot; return r && r.querySelector('.view') ? ({f}) : null; }}")).await
}

async fn view_until(ui: &Ui<'_>, agent: &str, f: &str, secs: f64) -> Result<bool> {
    ui.until(secs, || async { Ok(in_view(ui, agent, f).await? == json!(true)) }).await
}

/// The view shows the whole fixture of its agent.
async fn drawn(ui: &Ui<'_>, agent: &str) -> Result<bool> {
    for (sel, text) in shows(agent) {
        if !view_until(ui, agent, &format!("(r.querySelector({})?.textContent ?? '').includes({})", js::lit(sel), js::lit(text)), 15.0).await? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Press what `sel` names in the view, as a person does, or set a range to `val`: whether it was there.
async fn drive(pg: &Page, ui: &Ui<'_>, agent: &str, sel: &str, val: Option<&str>) -> Result<bool> {
    let sel = js::lit(sel);
    if let Some(v) = val {
        let set = format!("(() => {{ const e = r.querySelector({sel}); if (!e) return false; e.value = {}; for (const t of ['input', 'change']) e.dispatchEvent(new Event(t, {{bubbles: true}})); return true; }})()", js::lit(v));
        return Ok(in_view(ui, agent, &set).await? == json!(true));
    }
    let at = in_view(ui, agent, &format!("(() => {{ const e = r.querySelector({sel}); if (!e) return null; e.scrollIntoView({{block: 'nearest'}}); return hit(e); }})()")).await?;
    let (Some(x), Some(y)) = (at["x"].as_f64(), at["y"].as_f64()) else { return Ok(false) };
    pg.click_at(x, y).await?;
    Ok(true)
}

/// The verb of every logged call on `agent`.
fn host_calls(log: &str, agent: &str) -> Vec<String> {
    let re = Regex::new(&format!(r"(?m)^\[\d+\] (?:\S+ → )?(?:\S*\|)?{} call (\w+)", regex::escape(agent))).expect("regex");
    re.captures_iter(log).map(|m| m[1].to_string()).collect()
}

/// How many times the host's log says `verb` was called on `agent`.
fn count(log: &Path, agent: &str, verb: &str) -> usize {
    host_calls(&read_lossy(log), agent).iter().filter(|v| *v == verb).count()
}

/// Wait until `verb` was called on `agent` `n` times: the log's own file events end the wait.
async fn called(log: &Path, agent: &str, verb: &str, n: usize) -> bool {
    fantastic_e2e::fswatch::until(log, || count(log, agent, verb) >= n, 10.0).await
}

/// The picture of the page, for the person who reads the run.
async fn picture(pg: &Page, rig: &Rig, name: &str) -> Result<()> {
    let shot = pg.cdp("Page.captureScreenshot", json!({"format": "png"})).await?;
    Ok(std::fs::write(rig.art.join(format!("{name}.png")), png::base64(shot["data"].as_str().unwrap_or_default())?)?)
}

/// A key pressed and let go. `text` is what it types.
async fn key(pg: &Page, name: &str, code: u32, text: &str, modifiers: u32) -> Result<()> {
    let mut down = json!({"type": "keyDown", "key": name, "windowsVirtualKeyCode": code, "modifiers": modifiers});
    if !text.is_empty() {
        down["text"] = json!(text);
    }
    pg.cdp("Input.dispatchKeyEvent", down).await?;
    pg.cdp("Input.dispatchKeyEvent", json!({"type": "keyUp", "key": name, "windowsVirtualKeyCode": code, "modifiers": modifiers})).await?;
    Ok(())
}

async fn digits(pg: &Page, pin: &str) -> Result<()> {
    for d in pin.chars() {
        key(pg, &d.to_string(), d as u32, &d.to_string(), 0).await?;
    }
    Ok(())
}

/// The pointer moved to (x, y), no button held.
async fn pointer(pg: &Page, x: f64, y: f64) -> Result<()> {
    pg.cdp("Input.dispatchMouseEvent", json!({"type": "mouseMoved", "x": x, "y": y})).await?;
    Ok(())
}

// ── the lock screen ─────────────────────────────────────────────────────────

/// JS: the lock screen as the page draws it. `covers`: over a grid of points of the whole page nothing but it can be
/// pressed; `focus`: the element that has the keyboard, `behind` when that is something of the page under it.
const COVER: &str = r#"(() => {
  const hosts = [...document.querySelectorAll('[data-part="lock-cover"]')];
  const c = hosts[0], part = (n) => c.shadowRoot.querySelector(`[data-part="${n}"]`);
  const at = (n, of) => Math.min(of - 1, Math.round(of * n / 12));
  let covers = c !== undefined;
  for (let i = 0; i <= 12; i++) for (let j = 0; j <= 12; j++) covers &&= document.elementFromPoint(at(i, innerWidth), at(j, innerHeight)) === c;
  const f = focused();
  return {n: hosts.length, covers, focus: f === null || f === document.body ? 'none' : c && within(c, f) ? f.dataset.part ?? 'cover' : 'behind',
    says: c ? part('lock-says').textContent : '', typed: c ? part('lock-pin').value : '', open: c ? !part('lock-open').disabled : false};
})()"#;

/// JS: the colours the lock screen is drawn in: its ground and its text.
const COVER_COLOURS: &str = r#"(() => {
  const s = document.querySelector('[data-part="lock-cover"]').shadowRoot, of = (q) => getComputedStyle(s.querySelector(q));
  return [of('dialog').backgroundImage, of('h1').color];
})()"#;

/// JS: from now on `window.__behind` counts the input the page's own listeners hear.
const COUNT_BEHIND: &str = "(() => { window.__behind = 0; for (const t of ['keydown', 'keyup', 'pointerdown', 'mousedown', 'click', 'wheel', 'contextmenu']) window.addEventListener(t, () => { window.__behind++; }); return true; })()";

async fn page_js(pg: &Page, step: &str, body: &str) -> Result<Value> {
    js::answer(step, pg.js(&js::wrap(body)).await?)
}

async fn cover(pg: &Page) -> Result<Value> {
    page_js(pg, "the lock screen", COVER).await
}

/// Whether one lock screen covers the whole page and nothing behind it has the keyboard, within `secs`.
async fn covered(pg: &Page, secs: f64) -> Result<bool> {
    pg.until_fn(secs, || async {
        let c = cover(pg).await?;
        Ok(c["n"] == json!(1) && c["covers"] == json!(true) && c["focus"] != json!("behind"))
    })
    .await
}

async fn uncovered(pg: &Page) -> Result<bool> {
    pg.until_fn(15.0, || async { Ok(cover(pg).await?["n"] == json!(0)) }).await
}

/// Whether the lock screen says `text`, its button then `open` or not.
async fn says(pg: &Page, text: &str, open: bool) -> Result<bool> {
    pg.until_fn(15.0, || async {
        let c = cover(pg).await?;
        Ok(c["says"].as_str().is_some_and(|s| s.contains(text)) && c["open"] == json!(open))
    })
    .await
}

/// The page told what `verb` of the lock answers from now on.
async fn answer(pg: &Page, verb: &str, data: &Value) -> Result<()> {
    pg.js(&format!("(window.__answers.{LOCK}[{}] = {data}, true)", js::lit(verb))).await?;
    Ok(())
}

/// THE LOCK SCREEN over a page that shows the lock's view twice (its column and the main pane).
async fn lock_screen(rig: &Rig, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let ui = Ui::new(pg);
    let locked = |over: Value| {
        let mut st = lock_state(&over);
        st["locked"] = json!(true);
        st
    };
    r.set("7 unlocked: no lock screen on the page", uncovered(pg).await?);
    // the keyboard is in a box of the page, and the pointer's targets are known, before it locks
    let list = ui.agents_list();
    list.set_filter("lo").await?;
    let mode = ui.canvas().view_mode().await?;
    let mut targets = Vec::new();
    for part in [list.row(LOCK), ui.canvas().switch("spatial"), ui.sidebar().toggle()] {
        if let Some(b) = part.rect().await? {
            targets.push(b.center());
        }
    }
    pg.js(COUNT_BEHIND).await?;
    emit_state(rig.port, LOCK, &locked(json!({}))).await?;
    r.set("7a locked: one lock screen covers the whole page", covered(pg, 15.0).await?);
    r.set("7b its PIN box has the keyboard", cover(pg).await?["focus"] == json!("lock-pin"));
    picture(pg, rig, "lock-screen").await?;

    for _ in 0..3 {
        key(pg, "Escape", 27, "", 0).await?;
    }
    r.set("7c it stays through Esc", covered(pg, 5.0).await?);
    for (x, y) in &targets {
        pointer(pg, *x, *y).await?;
        pg.click_at(*x, *y).await?;
        pg.cdp("Input.dispatchMouseEvent", json!({"type": "mouseWheel", "x": x, "y": y, "deltaX": 0, "deltaY": 120})).await?;
    }
    key(pg, "k", 75, "", 2).await?; // Ctrl+K opens the page's popup
    r.set("7d it stays through clicks and the page's own key", targets.len() == 3 && covered(pg, 5.0).await?);
    let mut kept = true;
    for _ in 0..6 {
        key(pg, "Tab", 9, "", 0).await?;
        kept = kept && cover(pg).await?["focus"] != json!("behind");
    }
    r.set("7e Tab reaches nothing behind it", kept);
    // the keyboard is lost by a press beside the box: what is typed still comes to the box
    pg.click_at(5.0, 5.0).await?;
    digits(pg, PIN).await?;
    r.set("7f what is typed goes to the PIN box", cover(pg).await?["typed"] == json!(PIN));
    let behind = pg.js("window.__behind").await?;
    info.insert("7_behind".into(), behind.clone());
    r.set("7g the page behind heard no key, press or wheel and is as it was", behind == json!(0) && ui.canvas().view_mode().await? == mode && !ui.popup().open().await?);

    // the agent itself has no OS here: it refuses, and the page stays covered
    let tries = count(&rig.log, LOCK, "unlock");
    pg.enter().await?;
    let sent = called(&rig.log, LOCK, "unlock", tries + 1).await;
    r.set("8 Enter sends the PIN to the agent, its refusal is shown, the box is empty", sent && says(pg, "unlock", true).await? && cover(pg).await?["typed"] == json!(""));
    emit_state(rig.port, LOCK, &locked(json!({"failures": 1}))).await?;
    r.set("8a a wrong PIN is shown", says(pg, "Wrong PIN", true).await?);
    picture(pg, rig, "lock-screen-wrong").await?;
    let until = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_millis() + 60_000;
    emit_state(rig.port, LOCK, &locked(json!({"failures": 5, "retry_at_ms": u64::try_from(until)?}))).await?;
    r.set("8b the wait after many wrong PINs is shown, and no PIN is taken", says(pg, "5 in a row. Try again in", false).await?);
    picture(pg, rig, "lock-screen-wait").await?;
    digits(pg, PIN).await?;
    pg.enter().await?;
    emit_state(rig.port, LOCK, &locked(json!({"failures": 5}))).await?;
    r.set("8c once the wait is over a PIN is taken again", says(pg, "5 in a row", true).await? && count(&rig.log, LOCK, "unlock") == tries + 1);
    emit_state(rig.port, LOCK, &json!({"available": false, "why": "E91 no logind", "locked": true, "has_pin": true, "auto_lock_min": 17, "failures": 0, "retry_at_ms": null})).await?;
    r.set("8d locked and not available: covered, and it says why", says(pg, "E91 no logind", true).await? && covered(pg, 5.0).await?);
    r.set("8e it is still covered", covered(pg, 5.0).await?);

    // a phone's page, its lists closed
    pg.cdp("Emulation.setDeviceMetricsOverride", json!({"width": PHONE.0, "height": PHONE.1, "deviceScaleFactor": 0, "mobile": false})).await?;
    emit_state(rig.port, LOCK, &locked(json!({}))).await?;
    r.set("8f a narrow page is covered", covered(pg, 15.0).await?);
    picture(pg, rig, "lock-screen-phone").await?;
    pg.cdp("Emulation.clearDeviceMetricsOverride", json!({})).await?;
    pg.viewport(i64::from(SIZE.0), i64::from(SIZE.1)).await?;

    // the page's skin is the cover's: the light one changes its colours
    let glass = page_js(pg, "the colours", COVER_COLOURS).await?;
    page_hook::set(pg, &json!({"skin": "day"})).await?;
    let day = page_js(pg, "the colours", COVER_COLOURS).await?;
    r.set("8g it is drawn in the page's skin", glass != day && covered(pg, 5.0).await?);
    info.insert("8g_colours".into(), json!([glass, day]));
    picture(pg, rig, "lock-screen-day").await?;

    emit_state(rig.port, LOCK, &lock_state(&json!({}))).await?;
    r.set("9 a state that says unlocked takes it away", uncovered(pg).await?);
    r.set("9a the keyboard is back where it was", page_js(pg, "the focus", "focused()?.dataset.part ?? null").await? == json!("filter"));
    list.set_filter("").await?;
    picture(pg, rig, "lock-day").await?;
    ui.canvas().set_view_mode("spatial").await?;
    ui.canvas().set_view_mode("fit").await?;
    r.set("9b the page can be used again", true);

    // THE PAGE IS LOADED AGAIN while the agent says locked: no event comes, the view reads its state
    let answers = json!({LOCK: {"state": locked(json!({}))}});
    pg.cdp("Page.addScriptToEvaluateOnNewDocument", json!({"source": answers_js(&answers)})).await?;
    ui.sidebar().set_shown(false).await?;
    emit_state(rig.port, LOCK, &locked(json!({}))).await?;
    r.set("10 with the lists hidden the page is covered", covered(pg, 15.0).await?);
    pg.js("window.__left = true").await?;
    pg.cdp("Page.reload", json!({})).await?;
    pg.until("!window.__left && document.readyState === 'complete'", 30.0).await?;
    r.set("10a a page loaded again while locked is covered", covered(pg, 30.0).await?);
    pg.js(COUNT_BEHIND).await?;
    // a page just loaded rests from no earlier signal: any that input here made would be sent
    let heard = count(&rig.log, LOCK, "activity");
    for (reason, text) in [("busy", "is being checked"), ("wrong_pin", "Wrong PIN")] {
        answer(pg, "unlock", &json!({"error": format!("unlock: {reason}"), "reason": reason})).await?;
        digits(pg, PIN).await?;
        pg.enter().await?;
        r.set(&format!("10b `{reason}` is shown, the page stays covered"), says(pg, text, true).await? && covered(pg, 5.0).await?);
    }
    r.set("10c nothing of it reached the page", pg.js("window.__behind").await? == json!(0));
    r.set("10c input on the lock screen is no activity", count(&rig.log, LOCK, "activity") == heard);
    answer(pg, "unlock", &lock_state(&json!({}))).await?;
    digits(pg, PIN).await?;
    pg.enter().await?;
    r.set("10d the right PIN takes it away", uncovered(pg).await?);
    r.set("10e no PIN is in the host's log", !read_lossy(&rig.log).contains(PIN));

    // THE PERSON'S INPUT, for the idle lock: a new page heard none yet
    let (x, y) = (f64::from(SIZE.0) / 2.0, f64::from(SIZE.1) / 2.0);
    let before = count(&rig.log, LOCK, "activity");
    emit_state(rig.port, LOCK, &lock_state(&json!({"auto_lock_min": 0}))).await?;
    let (off, on) = ("'0'", "'17'");
    // the view drawn anew says the page took the state
    let minutes = |m: &'static str| async move { ui.until(15.0, || async { Ok(page_js(pg, "the minutes", &format!("one(['[data-agent=\"{LOCK}\"][data-part=\"slot\"]']).shadowRoot.getElementById('min')?.value === {m}")).await? == json!(true)) }).await };
    let took_off = minutes(off).await?;
    pointer(pg, x, y).await?;
    pg.frames(3).await?;
    emit_state(rig.port, LOCK, &lock_state(&json!({}))).await?;
    let took_on = minutes(on).await?;
    let idle = count(&rig.log, LOCK, "activity");
    r.set("11 with the idle lock off no input is told", took_off && took_on && idle == before);
    let at = std::time::Instant::now();
    for i in 0..4 {
        pointer(pg, x + 10.0 * f64::from(i), y).await?;
        key(pg, "Shift", 16, "", 8).await?;
    }
    let first = called(&rig.log, LOCK, "activity", idle + 1).await;
    pointer(pg, x, y + 40.0).await?;
    pg.frames(3).await?;
    // a slow machine can spend the 10 s on the presses above: then a second one is right
    let once = count(&rig.log, LOCK, "activity") == idle + 1 || at.elapsed().as_millis() > u128::from(ACTIVITY_EVERY_MS);
    r.set("11a a person's input is told to the agent, once", first && once);
    // the wait is the 10 s themselves: nothing says that they are over
    pg.js(&format!("new Promise((r) => setTimeout(() => r(true), {ACTIVITY_EVERY_MS}))")).await?;
    let now = count(&rig.log, LOCK, "activity");
    pointer(pg, x + 5.0, y).await?;
    r.set("11b and again after 10 s", called(&rig.log, LOCK, "activity", now + 1).await);
    info.insert("activity".into(), json!({"before": before, "after": count(&rig.log, LOCK, "activity")}));
    ui.sidebar().set_shown(true).await
}

// ── the six views ───────────────────────────────────────────────────────────

/// Agent `a`'s view in the main pane: opened from the list, the fixture, the unavailable state, its controls.
async fn view(rig: &Rig, pg: &Page, a: &str, verbs: &[String], r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let ui = Ui::new(pg);
    // the list finds agents of the whole tree: the short list has no row for these
    ui.agents_list().set_filter(a).await?;
    // the list draws what it found a moment after the last key
    ui.until(15.0, || async { ui.agents_list().row(a).present().await }).await?;
    ui.agents_list().click(a).await?;
    let up = view_until(&ui, a, "r.querySelector('.view').children.length > 0", 30.0).await?;
    r.set(&format!("1 {a}: found by its name, a click on its row opens its view"), up);
    emit_state(rig.port, a, &fixture(a)).await?;
    r.set(&format!("2 {a}: the view draws the fixture"), drawn(&ui, a).await?);
    match a {
        "audio" => r.set("2b audio: two sinks are two rows", in_view(&ui, a, "r.querySelectorAll('#sinks .row').length").await? == json!(2)),
        "lock" => r.set("2c lock: the auto-lock minutes are in the box", in_view(&ui, a, "r.getElementById('min')?.value").await? == json!("17")),
        "network" => r.set("2d network: both APs and the saved connection are rows", in_view(&ui, a, "r.querySelectorAll('#aps .row, #known .row').length").await? == json!(4)),
        _ => {}
    }
    picture(pg, rig, a).await?;

    // unavailable: the why, no enabled control
    let why = format!("E91 {a} has no OS here");
    let mut st = unavailable(a);
    st["available"] = json!(false);
    st["why"] = json!(why);
    emit_state(rig.port, a, &st).await?;
    let told = view_until(&ui, a, &format!("r.querySelector('.view').textContent.includes({})", js::lit(&why)), 15.0).await?;
    let live = in_view(&ui, a, "r.querySelectorAll('button:not([disabled]), input, select').length").await?;
    r.set(&format!("3 {a}: unavailable shows its why and no control"), told && live == json!(0));

    // the controls, only while the real agent has no OS behind it: no run suspends a machine
    let real = rig.cell_call(a, json!({"type": "state"})).await?;
    info.insert(format!("real_{a}"), json!({"available": real["available"], "why": real["why"]}));
    if real["available"] == json!(true) {
        return Ok(());
    }
    for (sel, val, verb) in controls(a) {
        emit_state(rig.port, a, &fixture(a)).await?;
        let ready = drawn(&ui, a).await?;
        let (n, from) = (count(&rig.log, a, verb), host_calls(&read_lossy(&rig.log), a).len());
        let pressed = ready && drive(pg, &ui, a, sel, *val).await?;
        let sent = pressed && called(&rig.log, a, verb, n + 1).await;
        let got: Vec<String> = host_calls(&read_lossy(&rig.log), a).split_off(from);
        info.insert(format!("4_{a}_{verb}"), json!({"pressed": pressed, "calls": got}));
        r.set(&format!("4 {a}: {verb} is called on {a}, a verb of its view"), sent && got.iter().all(|v| verbs.contains(v)));
        r.set(&format!("4b {a}: {verb} refused, the view shows the err line"), view_until(&ui, a, "(r.getElementById('err')?.textContent ?? '').length > 0", 10.0).await?);
    }
    Ok(())
}

async fn body(rig: &Rig, src: &Path, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let ui = Ui::new(pg);
    let mut verbs = BTreeMap::new();
    for a in IDS {
        let (module, own) = rust_facts(src, a)?;
        let rec = rig.host_record(a).unwrap_or(Value::Null);
        let home = rig.state().join(format!("agents/{SIDEBAR}/agents/{a}/agent.yaml"));
        r.set(&format!("0 {a}: the first run made it under the sidebar"), home.is_file() && rec["handler_module"] == json!(module));
        let slot = ui.sidebar().slot(a);
        let up = ui.until(30.0, || async { Ok(slot.eval("(e) => (e.shadowRoot?.querySelector('.view')?.childElementCount ?? 0) > 0").await? == json!(true)) }).await?;
        r.set(&format!("0b {a}: the page mounts its view in the left column"), up);
        verbs.insert(a, own);
    }
    let mark = read_lossy(&rig.log).len();
    for a in IDS {
        // what the view of `a` does, no other of the six is called for
        let others = |log: &str| -> Vec<(&str, usize)> { IDS.iter().filter(|b| **b != a).map(|b| (*b, host_calls(log, b).len())).collect() };
        let was = others(&read_lossy(&rig.log));
        view(rig, pg, a, &verbs[a], r, info).await?;
        r.set(&format!("4c {a}: its view calls no other of the six"), others(&read_lossy(&rig.log)) == was);
        let named = scan_targets(&std::fs::read_to_string(src.join("renderers").join(format!("{a}.js")))?);
        r.set(&format!("5 {a}: the view's source names no other target"), named.is_empty());
        info.insert(format!("5_{a}_other_targets"), json!(named));
    }
    emit_state(rig.port, LOCK, &fixture(LOCK)).await?;
    r.set("6 lock: the view draws the fixture again", drawn(&ui, LOCK).await?);
    lock_screen(rig, pg, r, info).await?;
    let window = read_lossy(&rig.log).split_off(mark);
    let reached: Vec<String> = Regex::new(r"(?m)^\[\d+\] .*\b(?:kernel|exec) call (?:run|start|create|delete|update)\b.*$").expect("regex").find_iter(&window).map(|m| m.as_str().to_string()).collect();
    info.insert("5_kernel_exec_calls".into(), json!(reached));
    r.set("5b nothing the views did called kernel or exec", reached.is_empty());
    let errs = page_errors(&pg.logs());
    r.set("12 no page errors", errs.is_empty());
    info.insert("page_errors".into(), json!(errs));
    Ok(())
}

/// Whether `program` has a bundle of the six: its file holds their names, and the base's holds none. A kernel tells its
/// bundles to those who may create them, and the page may not.
fn of_the_kiosk(program: &Path, src: &Path) -> Result<bool> {
    let file = std::fs::read(program)?;
    for a in IDS {
        let name = regex::escape(&rust_facts(src, a)?.0);
        if regex::bytes::Regex::new(&name)?.is_match(&file) {
            return Ok(true);
        }
    }
    Ok(false)
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let src = ctx.repo.join("kiosk/src/fantastic-system-agents/src");
    // the page as the kiosk opens it: its lists beside one agent
    let mut rig = Rig::new_fit(&ctx.dir, false)?;
    rig.lists = true;
    rig.build(&[], None).await?;
    if !of_the_kiosk(&rig.binary, &src)? {
        return Ok(Outcome::Skip("the program under test has none of the six bundles: it is not the kiosk's".into()));
    }
    rig.make_home()?;
    rig.init(&[], &[], false).await?;
    let (mut r, mut info) = (Checks::default(), Map::new());
    let res = async {
        let rp = rig.page(SIZE.0, SIZE.1, &[]).await?;
        let res = body(&rig, &src, &rp, &mut r, &mut info).await;
        if res.is_err() {
            picture(&rp, &rig, "at-the-error").await?;
        }
        rig.close_page(rp).await?;
        res
    }
    .await;
    rig.stop().await;
    if let Err(e) = res {
        r.set(&format!("the run ended early: {e}"), false);
    }
    Ok(r.finish(&mut rig, info, 6000))
}
