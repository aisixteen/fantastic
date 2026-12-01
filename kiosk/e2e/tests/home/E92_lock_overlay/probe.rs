//! E92 lock_overlay — the kiosk lock (#55): who may call it, and what the Home does while it holds.
//!
//! `system` runs `fantastic canvas` in a folder named `system` (the Home's `systemRow`), `alpha`
//! is a second canvas for the Home to have a page and a selection. The `lock` agent is made in
//! the system canvas the way the kiosk makes it (`kern/system.rs`): handler
//! `lock.tools`, under `user`, `callable_by {user: verbs}`. The Home page's origin is added to
//! the system canvas's `web` (`kern/home_origin` does it only under `canvas system` on Linux).
//!
//! 1. Who may call it (every OS): writing `lock` runs the grant pass, which narrows it
//!    (`kern/reach.rs` NARROWED): its `callable_by` names `user` and the canvas leg, no AI and
//!    not the `mcp` leg, while an ordinary agent (`files`) is open to `mcp`. `fantastic send`
//!    (the `mcp` leg, from the system folder) to `lock` is refused, to `files` it completes.
//!    A websocket to the system canvas with a foreign `Origin` gets 403 and `web` does not list it.
//!    `user.forward` to `lock` `state`: its fields, where the handler is registered (Linux).
//! 2. The overlay on the Home (every OS): the lock agent's `state` events are fed through the wire's
//!    `emit` (the real agent's own events where it is available, part 3). `locked: true` shows
//!    `.lock-overlay` (not hidden) and every other child of `#home` is `inert`; Esc, mod+0/1/2,
//!    a click on the nav pill and on a row change neither the overlay nor the home agent's selection;
//!    a PIN tried is refused (the overlay stays, `.lock-note` says why); `locked: false` takes the
//!    overlay and the `inert` away.
//! 3. The real lock (where `lock.state.available` is true; else it prints
//!    `SKIP lock_overlay/overlay: lock agent unavailable: <why>`): `set_pin 4321`, `lock`; the
//!    overlay shows; a wrong PIN `0000` leaves it and `.lock-note` shows the refusal; the right
//!    PIN hides it, removes `inert`, and the state event says `locked: false`.
//!
//! Run it with the kiosk's binary as `FANTASTIC_BIN` (`kiosk/target/debug/fantastic-kiosk`);
//! the base's rig is used, not changed.

use fantastic_e2e::browser::canvas::host_call;
use fantastic_e2e::browser::home_live::{canonical, click, key, page_errors, q, HomePage, HomeRig, MOD};
use fantastic_e2e::browser::kiosk::{emit_state, rust_facts, upgrade_status};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{cut, truthy};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::{oslayer, Result};
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "lock_overlay", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const FOREIGN: &str = "http://example.invalid";
const LEG: &str = "canvas_ws";
const PIN: &str = "4321";
const OVERLAY: &str = ".lock-overlay";
const CURRENT: &str = concat!(
    "(()=>{const b=document.querySelector('#home nav.nav-pill button[aria-current=page]');",
    " return b ? (b.classList.contains('nav-home') ? 'home' : b.dataset.id) : null;})()"
);
const BEHIND: &str = "[...document.querySelector('#home').children].filter(c=>!c.classList.contains('lock-overlay'))";

fn put(r: &mut Map<String, Value>, k: &str, v: bool) {
    r.insert(k.into(), json!(v));
}

fn js(s: &str) -> String {
    serde_json::to_string(s).expect("a string is JSON")
}

fn row_of(state: &Value, path: &str) -> Value {
    state["rows"].as_array().into_iter().flatten().find(|x| x["path"] == path).cloned().unwrap_or_else(|| json!({}))
}

/// `fantastic send` from `cwd` (the `mcp` leg): the row it prints, or what it said.
async fn mcp_send(binary: &Path, cwd: &Path, env: &[(String, String)], target: &str, payload: &Value) -> Value {
    let out = tokio::time::timeout(Duration::from_secs(60), tokio::process::Command::new(binary)
        .arg("send")
        .arg(json!({"target": target, "payload": payload}).to_string())
        .current_dir(cwd)
        .envs(env.iter().map(|(a, b)| (a, b)))
        .kill_on_drop(true)
        .output())
    .await;
    let Ok(Ok(p)) = out else { return json!({"status": "no row", "exit": -1}) };
    let stdout = String::from_utf8_lossy(&p.stdout).to_string();
    let stderr = String::from_utf8_lossy(&p.stderr).to_string();
    let tail = |s: &str| s.chars().rev().take(400).collect::<Vec<_>>().into_iter().rev().collect::<String>();
    let mut row = serde_json::from_str::<Value>(&stdout).ok().filter(Value::is_object).unwrap_or_else(|| json!({"status": "no row", "stdout": tail(&stdout)}));
    row["exit"] = json!(p.status.code().unwrap_or(-1));
    row["stderr"] = json!(tail(&stderr));
    row
}

/// A record file named `<agent>/agent.yaml` anywhere under the state folder, or `{}`.
fn record(system: &Path, agent: &str) -> Value {
    let want = Path::new(agent).join("agent.yaml");
    oslayer::walk(&system.join(".fantastic"))
        .into_iter()
        .find(|p| p.ends_with(&want))
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_yaml::from_str::<Value>(&t).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}))
}

/// A mouse click at the middle of `sel`, whatever covers it (the overlay does).
async fn raw_click(pg: &HomePage, sel: &str) -> Result<bool> {
    let rect = pg
        .js(&format!("(()=>{{const e={}; if(!e) return null; const r=e.getBoundingClientRect(); return [r.x+r.width/2, r.y+r.height/2];}})()", q(sel)))
        .await?;
    let (Some(x), Some(y)) = (rect[0].as_f64(), rect[1].as_f64()) else { return Ok(false) };
    pg.mouse("mousePressed", x, y, 1, 0).await?;
    pg.mouse("mouseReleased", x, y, 1, 0).await?;
    Ok(true)
}

async fn type_pin(pg: &HomePage, text: &str) -> Result<()> {
    pg.js(&format!("{}.focus()", q(&format!("{OVERLAY} input")))).await?;
    pg.cdp("Input.insertText", json!({"text": text})).await?;
    raw_click(pg, &format!("{OVERLAY} button")).await?;
    Ok(())
}

fn shown_js() -> String {
    format!("!{}.hidden && {BEHIND}.every(c=>c.inert)", q(OVERLAY))
}

/// Esc, mod+0/1/2, a click on the pill and on a row: the overlay stays, the selection stays.
async fn dismissal_attempts(pg: &HomePage, rig: &HomeRig, r: &mut Map<String, Value>, info: &mut Map<String, Value>, aid: &str, sid: &str, sel_before: &Value) -> Result<()> {
    let shown = shown_js();
    pg.js("window.focus()").await?;
    for t in ["keyDown", "keyUp"] {
        pg.cdp("Input.dispatchKeyEvent", json!({"type": t, "modifiers": 0, "key": "Escape", "code": "Escape", "windowsVirtualKeyCode": 27})).await?;
    }
    put(r, "2d1 Esc does not hide it", truthy(&pg.js(&shown).await?));
    for k in ["0", "1", "2"] {
        key(pg, k, MOD).await?;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    put(r, "2d2 mod+0/1/2 do not hide it", truthy(&pg.js(&shown).await?));
    raw_click(pg, "#home nav.nav-pill .nav-home").await?;
    raw_click(pg, &format!("#home .home-row[data-id=\"{sid}\"] .name")).await?;
    tokio::time::sleep(Duration::from_millis(500)).await;
    put(r, "2d3 a click on the nav pill and on a row do not hide it", truthy(&pg.js(&shown).await?));
    let sel_after = rig.home_call(json!({"type": "list"})).await?["selection"].clone();
    info.insert("selection".into(), json!([sel_before, sel_after]));
    let still = truthy(&pg.js(&format!("{CURRENT} === {}", js(aid))).await?);
    put(r, "2d4 the home agent's selection did not change", sel_after == *sel_before && still);
    Ok(())
}

/// Part 3: the real agent. `set_pin`, `lock`, a wrong PIN, the right one.
async fn real_lock(port: u16, pg: &HomePage, r: &mut Map<String, Value>) -> Result<Vec<Value>> {
    let out = host_call(port, "lock", json!({"type": "set_pin", "new": PIN})).await?;
    put(r, "3a set_pin", out.get("error").is_none());
    let out = host_call(port, "lock", json!({"type": "lock"})).await?;
    put(r, "3b lock", out.get("error").is_none() && out["locked"] == json!(true));
    put(r, "3c the overlay shows, the rest is inert", pg.until(&shown_js(), 20.0).await?);
    type_pin(pg, "0000").await?;
    put(
        r,
        "3d a wrong PIN: the overlay stays, the note shows the refusal",
        pg.until(&format!("(({}?.textContent)||'').length > 0 && !{}.hidden", q(&format!("{OVERLAY} .lock-note")), q(OVERLAY)), 15.0).await?,
    );
    type_pin(pg, PIN).await?;
    put(r, "3e the right PIN hides it and the inert goes", pg.until(&format!("{}.hidden && {BEHIND}.every(c=>!c.inert)", q(OVERLAY)), 20.0).await?);
    let after = host_call(port, "lock", json!({"type": "state"})).await?;
    put(r, "3f the state says locked: false", after["locked"] == json!(false));
    host_call(port, "lock", json!({"type": "clear_pin", "pin": PIN})).await?;
    Ok(vec![after])
}

async fn drive(rig: &mut HomeRig, src: &Path, r: &mut Map<String, Value>, info: &mut Map<String, Value>) -> Result<()> {
    let (module, verbs) = rust_facts(src, "lock")?;
    let view = std::fs::read_to_string(src.join("views/lock.html"))?;
    rig.start_home().await?;
    let system: PathBuf = rig.fantastic("system", true).await?;
    let alpha = rig.fantastic("alpha", true).await?;
    let (sp, ap) = (canonical(&system), canonical(&alpha));
    let (sp, ap) = (format!("{sp}/.fantastic"), format!("{ap}/.fantastic"));
    let state = rig
        .until_state("system and alpha running", |s| row_of(s, &sp)["status"] == "running" && row_of(s, &ap)["status"] == "running", 30.0)
        .await?;
    let aid = row_of(&state, &ap)["id"].as_str().ok_or("alpha has no id")?.to_string();
    let url = row_of(&state, &sp)["canvas"]["url"].as_str().ok_or("system has no canvas url")?.to_string();
    let port: u16 = url.rsplit(':').next().and_then(|t| t.trim_end_matches('/').split('/').next()).and_then(|t| t.parse().ok()).ok_or("no port in the canvas url")?;
    let home_origins = [format!("http://127.0.0.1:{}", rig.home_port), format!("http://localhost:{}", rig.home_port)];
    // the Home's origin may use the system canvas (kern/home_origin, which runs under `canvas system` on Linux)
    let widened = host_call(port, "kernel", json!({"type": "update_agent", "id": "web", "allowed_origins": home_origins})).await?;
    put(r, "0 the Home's origin is allowed on the system canvas", widened.get("error").is_none());
    info.insert("widened".into(), widened);
    let made = host_call(
        port,
        "kernel",
        json!({"type": "create_agent", "parent_id": "user", "id": "lock", "handler_module": module, "display_name": "lock",
               "callable_by": {"user": verbs}, "view": {"kind": "html", "bytes": view, "calls": verbs}}),
    )
    .await?;
    put(r, "0 lock is made", made.get("error").is_none());

    // 1. who may call it
    let (mut holders, mut files_holders) = (json!({}), json!({}));
    for _ in 0..50 {
        holders = record(&system, "lock")["callable_by"].clone();
        files_holders = record(&system, "files")["callable_by"].clone();
        if holders.get("user").is_some() && files_holders.get("mcp").is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let keys = |v: &Value| -> BTreeSet<String> { v.as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default() };
    info.insert("lock_callable_by".into(), json!(keys(&holders)));
    info.insert("files_callable_by".into(), json!(keys(&files_holders)));
    let allowed: BTreeSet<String> = ["user", LEG, "$self"].iter().map(|s| (*s).to_string()).collect();
    put(r, "1a the grant pass narrowed lock: user and the canvas leg only", keys(&holders).is_subset(&allowed) && holders.get("user").is_some());
    put(r, "1b an ordinary agent (files) is open to the mcp leg", files_holders.get("mcp").is_some());
    let refused = mcp_send(&rig.rig.binary, &system, &rig.env(), "lock", &json!({"type": "state"})).await;
    let res = refused["result"].clone();
    put(
        r,
        "1c the mcp leg is refused on lock: unauthorized, naming mcp, the verb and lock",
        refused["status"] == "failed" && refused["exit"] == 1 && res["reason"] == "unauthorized" && res["error"] == "mcp may not call 'state' on lock",
    );
    info.insert("mcp_lock".into(), refused);
    let control = mcp_send(&rig.rig.binary, &system, &rig.env(), "files", &json!({"type": "reflect"})).await;
    info.insert("mcp_files".into(), json!({"status": control["status"], "exit": control["exit"]}));
    put(r, "1d the same call to files completes", control["status"] == "completed" && control["exit"] == 0);
    put(r, "1e a foreign Origin gets 403", upgrade_status(port, FOREIGN).await == json!(403));
    let web = record(&system, "web");
    put(r, "1f web does not list the foreign Origin", !web["allowed_origins"].as_array().into_iter().flatten().any(|o| o == FOREIGN));
    let st = host_call(port, "lock", json!({"type": "state"})).await?;
    info.insert("lock_state".into(), st.clone());
    let registered = st.get("error").is_none();
    if registered {
        put(r, "1g user.forward to lock answers its state fields", ["locked", "has_pin", "auto_lock_min", "failures", "retry_at_ms"].iter().all(|k| st.get(*k).is_some()));
    } else {
        println!("SKIP lock_overlay/state: the lock handler is not registered on this OS ({})", cut(&st["error"].to_string(), 100));
    }
    let available = registered && st["available"] == json!(true);

    // 2. the overlay on the Home
    let pg = rig.page(1400, 900, None).await?;
    let res: Result<()> = async {
        let sid = row_of(&rig.home_call(json!({"type": "list"})).await?, &sp)["id"].as_str().unwrap_or("").to_string();
        click(&pg, &format!("#home .home-row[data-id=\"{aid}\"] .name"), 10.0).await?;
        pg.until(&format!("{CURRENT} === {}", js(&aid)), 10.0).await?;
        let sel_before = rig.home_call(json!({"type": "list"})).await?["selection"].clone();
        put(r, "2a alpha is the shown page", sel_before == json!(aid));
        let base = json!({"has_pin": true, "auto_lock_min": 0, "failures": 0, "retry_at_ms": null});
        let with = |locked: bool| {
            let mut s = base.clone();
            s["locked"] = json!(locked);
            s
        };
        emit_state(port, "lock", &with(false)).await?;
        put(
            r,
            "2b unlocked: no overlay shown, nothing inert",
            pg.until(&format!("!!{o} && {o}.hidden && {BEHIND}.every(c=>!c.inert)", o = q(OVERLAY)), 20.0).await?,
        );
        emit_state(port, "lock", &with(true)).await?;
        put(
            r,
            "2c locked: the overlay shows and the rest of #home is inert",
            pg.until(&format!("!{}.hidden && {BEHIND}.length > 0 && {BEHIND}.every(c=>c.inert)", q(OVERLAY)), 20.0).await?,
        );
        dismissal_attempts(&pg, rig, r, info, &aid, &sid, &sel_before).await?;
        // a wrong PIN: the overlay stays, the note says why
        type_pin(&pg, "0000").await?;
        let note = q(&format!("{OVERLAY} .lock-note"));
        put(
            r,
            "2e a wrong PIN: the overlay stays and .lock-note says why",
            pg.until(&format!("(({note}?.textContent)||'').length > 0 && !{}.hidden", q(OVERLAY)), 15.0).await?,
        );
        info.insert("note_after_pin".into(), pg.js(&format!("{note}?.textContent")).await?);
        // only the lock agent's own `locked: false` takes it away
        emit_state(port, "lock", &with(false)).await?;
        put(r, "2f locked: false takes the overlay and the inert away", pg.until(&format!("{}.hidden && {BEHIND}.every(c=>!c.inert)", q(OVERLAY)), 15.0).await?);

        // 3. the real lock, where the OS has one
        if available {
            let events = real_lock(port, &pg, r).await?;
            info.insert("real_lock_events".into(), json!(events));
        } else {
            let why = if registered { st["why"].to_string() } else { "the handler is not registered on this OS".to_string() };
            println!("SKIP lock_overlay/overlay: lock agent unavailable: {why}");
        }
        let errs: Vec<String> = page_errors(&pg).into_iter().take(5).collect();
        put(r, "9 no page errors", errs.is_empty());
        info.insert("page_errors".into(), json!(errs));
        Ok(())
    }
    .await;
    rig.close_page(pg).await?;
    res
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let src = ctx.repo.join("kiosk/src/fantastic-system-agents/src");
    let mut rig = HomeRig::new(&ctx.dir)?;
    rig.build(&[]).await?;
    let (mut r, mut info) = (Map::new(), Map::new());
    let res = drive(&mut rig, &src, &mut r, &mut info).await;
    let stopped = rig.stop_all().await;
    res?;
    stopped?;
    let ok = !r.is_empty() && r.values().all(truthy);
    rig.summary.insert("checks".into(), Value::Object(r.clone()));
    rig.summary.insert("info".into(), Value::Object(info.clone()));
    let note = if ok {
        "lock refuses the mcp leg and a foreign Origin; the overlay holds against keys, clicks and the Home's state".to_string()
    } else {
        let failed: Vec<&str> = r.iter().filter(|(_, v)| !truthy(v)).map(|(k, _)| k.as_str()).collect();
        format!("failed: {} · {}", failed.join(", "), cut(&Value::Object(info).to_string(), 4000))
    };
    Ok(rig.finish(ok, &note))
}
