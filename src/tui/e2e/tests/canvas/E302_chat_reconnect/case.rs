//! E302 chat_reconnect (#1244): the chat view re-reads after a reconnect or `events_dropped`.
//!
//! Why whole product: the page's socket, the hook it offers renderers, the view's re-read and the rows the packaged kernel stored meet only in a page.
//!
//! The stub answers each pass with one slow tool call and ends with a text answer.
//! a) the socket is cut right after the send and its reconnect is blocked for 8 s; once it is back the tool calls drawn equal the stored ones within 2 s, with no new event;
//! b) the same after the page's live events are swallowed for 6 s and a forced `events_dropped` arrives;
//! c) after each, the person's message is drawn once and the answer is drawn;
//! e) (#1251, #1249) the view switched away from and back: a draft is typed into the second chat's
//!    composer and not sent, its cell is closed (the canvas's `hide`: the frame and its view go) and
//!    shown again; the new view holds the draft, and draws the person's message, the calls and the
//!    answer once each.
//!
//! Runs as a case of E157's group (#925): the group's host (`../E157_chat_view_renders/probe.rs`)
//! seeds both chats at its one launch and calls [`case`]; each check is named `E302: <its name>`.

use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::{chat_cells, Rig};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::mocks::{Mock, Plan, DONE};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

const CANVAS: &str = "canvas_root";
/// Tool calls the scripted model makes before its answer.
const CALLS: usize = 4;
/// How long each pass stalls (seconds).
const STALL: f64 = 5.0;
const ANSWER: &str = "all done";

static PASS: AtomicUsize = AtomicUsize::new(0);
static CHAT: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// The chats of this case, one per variant: shown while it runs, every other chat of the group hidden.
pub const CHATS: &[&str] = &["chat_cut", "chat_dropped"];

/// A chat per variant, as records with its provider at the stub, side by side: both are on
/// the canvas from the start, so neither covers the other's composer. Seeded at the group's launch.
pub fn seeds(stub: &Mock) -> (Vec<Value>, Vec<(String, Value)>) {
    let plug = json!({"handler_module": "vllm_backend.tools", "endpoint": stub.url(), "model": "stub", "context_window": 32768, "max_tokens": 4096, "kv_slots": 4, "kv_overflow": "evict"});
    chat_cells(&plug, &[("chat_cut", [300, 200, 440, 520]), ("chat_dropped", [800, 200, 440, 520])])
}

/// This case's scripted model, set on the group's stub by the reset before the case.
pub fn script(stub: &Mock) {
    stub.set_script(responder);
}

fn responder(_req: &Value) -> (String, Plan) {
    let n = PASS.fetch_add(1, Ordering::SeqCst) + 1;
    let plan = Plan::stalled(STALL);
    if n <= CALLS {
        let chat = CHAT.lock().expect("lock").clone();
        return (format!(r#"{{"name":"send","arguments":{{"routing":{{"target_id":"{chat}"}},"type":"nope_{n}"}}}}"#), plan);
    }
    (format!("{ANSWER} {DONE}"), plan)
}

/// The tool calls stored in the chat's history: its assistant rows that carry a call.
async fn stored_calls(rig: &Rig, chat: &str) -> i64 {
    match rig.page_call(CANVAS, chat, json!({"type": "history"})).await {
        Ok(v) => v["rows"].as_array().map_or(0, |a| a.iter().filter(|r| r["role"] == "assistant" && r["head"].as_str().is_some_and(|h| h.contains("nope_"))).count() as i64),
        Err(_) => -1,
    }
}

/// The tool calls and the person's messages the view draws, and whether its answer is drawn.
async fn drawn(pg: &Page, id: &str) -> (i64, usize, bool) {
    let r = Ui::new(pg).chat_of(id).rows().await.unwrap_or(json!({}));
    let calls: i64 = r["tools"].as_array().map_or(0, |a| a.iter().map(|g| g["calls"].as_i64().unwrap_or(0)).sum());
    let users = r["user"].as_array().map_or(0, Vec::len);
    let answered = r["agent"].as_array().is_some_and(|a| a.iter().any(|m| m.as_str().is_some_and(|t| t.contains(ANSWER))));
    (calls, users, answered)
}

/// Cut the page's socket at once and block the page's next sockets for `block_ms`.
const CUT_JS: &str = "(() => { const O = window.__WS0 || (window.__WS0 = WebSocket); window.__blockUntil = Date.now() + BLOCK; window.WebSocket = function (u, p) { return Date.now() < window.__blockUntil ? new O('ws://127.0.0.1:1/x') : new O(u, p); }; window.WebSocket.prototype = O.prototype; window.WebSocket.OPEN = 1; window.__old = window.__ws; window.__ws && window.__ws.close(); })()";

/// Swallow the page's live events for `block_ms`, then deliver the notice the server sends when it dropped events.
const DROP_JS: &str = "(() => { const s = window.__ws; const keep = s.onmessage; s.onmessage = (e) => { try { if (JSON.parse(e.data).type === 'event' && JSON.parse(e.data).src) return; } catch (x) {} keep(e); }; setTimeout(() => { s.onmessage = keep; keep({ data: JSON.stringify({ type: 'event', payload: { type: 'events_dropped' } }) }); window.__noticed = true; }, BLOCK); })()";

async fn variant(rig: &Rig, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>, name: &str, cut: bool) -> Result<()> {
    PASS.store(0, Ordering::SeqCst);
    let id = format!("chat_{name}");
    *CHAT.lock().expect("lock") = id.clone();
    let ui = Ui::new(pg);
    let chat = ui.chat_of(&id);
    ui.expect("the chat drew", 30.0, || async { chat.drawn().await }).await?;
    pg.js("(() => { if (!window.__wsHook) { window.__wsHook = 1; const o = WebSocket.prototype.send; WebSocket.prototype.send = function (d) { window.__ws = this; return o.call(this, d); }; } })()").await?;
    let t0 = Instant::now();
    chat.say("go").await?;
    // the run has begun when its first tool call is stored: from there the cut lands mid-run
    ui.until(30.0, || async { Ok(stored_calls(rig, &id).await > 0) }).await?;
    let (block_ms, hold) = if cut { (8000, 8.0) } else { (6000, 6.0) };
    let js = if cut { CUT_JS } else { DROP_JS };
    pg.js(&js.replace("BLOCK", &block_ms.to_string())).await?;
    // the socket is back (a new one sent the watches again) or the notice came: from here the view must be in step with no new event
    if cut {
        let back = ui.until(60.0, || async { Ok(pg.js_true("window.__ws && window.__ws !== window.__old && window.__ws.readyState === 1").await?) }).await?;
        r.set("E302: a) cut: the page's socket came back", back);
    } else {
        // the notice is delivered by the page itself when the swallowing ends
        let noticed = ui.until(hold + 30.0, || async { Ok(pg.js_true("window.__noticed === true").await?) }).await?;
        r.set("E302: a) dropped: the page was told its events were dropped", noticed);
    }
    let back = Instant::now();
    let same = ui
        .until(2.0, || async {
            let (calls, _, _) = drawn(pg, &id).await;
            let stored = stored_calls(rig, &id).await;
            Ok(calls == stored && stored > 0)
        })
        .await?;
    let equal_at = same.then(|| back.elapsed().as_secs_f64());
    info.insert(format!("{name}_equal_after_s"), json!(equal_at));
    r.set(&format!("E302: a) {name}: the tool calls drawn equal the stored ones within 2 s of the return"), equal_at.is_some());
    // the run goes on to its answer, drawn once, with the person's message drawn once
    let left = (90.0 - t0.elapsed().as_secs_f64()).max(1.0);
    let done = ui.until(left, || async { Ok(drawn(pg, &id).await.2) }).await?;
    let (calls, users, _) = drawn(pg, &id).await;
    info.insert(format!("{name}_end"), json!({"calls": calls, "users": users, "answer": done}));
    r.set(&format!("E302: c) {name}: the answer is drawn"), done);
    r.set(&format!("E302: c) {name}: the person's message is drawn once and all {CALLS} calls are"), users == 1 && calls == CALLS as i64);
    Ok(())
}

/// What is typed and not sent in e).
const DRAFT: &str = "a draft that was not sent";

/// The canvas's `hide` or `show` of `id`, as the frame's controls send it.
async fn flag(rig: &Rig, verb: &str, id: &str) -> Result<()> {
    let got = rig.page_call(CANVAS, CANVAS, json!({"type": verb, "id": id})).await?;
    match got.get("error") {
        Some(e) => Err(format!("{CANVAS} {verb} {id}: {e}").into()),
        None => Ok(()),
    }
}

/// e): the chat `id`, its run over, switched away from and back with a draft in its composer.
async fn away(rig: &Rig, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>, id: &str) -> Result<()> {
    let ui = Ui::new(pg);
    let chat = ui.chat_of(id);
    chat.part("text")?.type_text(DRAFT).await?;
    flag(rig, "hide", id).await?;
    let went = ui.until(10.0, || async { Ok(!ui.cell(id).present().await?) }).await?;
    flag(rig, "show", id).await?;
    ui.expect("the chat drew again", 30.0, || async { chat.drawn().await }).await?;
    let kept = ui.until(10.0, || async { Ok(chat.part("text")?.value().await?.as_deref() == Some(DRAFT)) }).await?;
    let once = ui.until(10.0, || async { Ok(drawn(pg, id).await == (CALLS as i64, 1, true)) }).await?;
    info.insert("away".into(), json!({"frame_went": went, "draft": chat.part("text")?.value().await?, "drawn": format!("{:?}", drawn(pg, id).await)}));
    r.set("E302: e) switched away and back: the new view holds the draft that was not sent", went && kept);
    r.set(&format!("E302: e) switched away and back: the person's message, all {CALLS} calls and the answer are drawn once"), went && once);
    Ok(())
}

/// THE CASE: its page, the two variants on it, the switch away and back, then the page closed with its storage cleared.
///
/// # Errors
/// The page could not be opened or driven.
pub async fn case(w: &mut super::World) -> Result<()> {
    let super::World { rig, page, r, info, .. } = w;
    let rp = page.insert(rig.page(1600, 1000, &[]).await?);
    let mut res: Result<()> = Ok(());
    for (name, cut) in [("cut", true), ("dropped", false)] {
        if let Err(e) = variant(rig, rp, r, info, name, cut).await {
            res = Err(e);
            break;
        }
    }
    if res.is_ok() {
        res = away(rig, rp, r, info, "chat_dropped").await;
    }
    let errs = page_errors(&rp.logs());
    if let Some(rp) = page.take() {
        reset::clear_page(rig, rp).await?;
    }
    res?;
    r.set("E302: d) no page error", errs.is_empty());
    Ok(())
}
