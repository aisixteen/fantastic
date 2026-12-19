//! E302 chat_reconnect (#1244): the chat view re-reads after a reconnect or `events_dropped`.
//!
//! Why whole product: the page's socket, the hook it offers renderers, the view's re-read and the rows the packaged kernel stored meet only in a page.
//!
//! The stub answers each pass with one slow tool call and ends with a text answer.
//! a) the socket is cut right after the send and its reconnect is blocked for 8 s; once it is back the tool calls drawn equal the stored ones within 2 s, with no new event;
//! b) the same after the page's live events are swallowed for 6 s and a forced `events_dropped` arrives;
//! c) after each, the person's message is drawn once and the answer is drawn.

use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::rig::{chat_cells, Rig};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::mocks::{Mock, Plan, DONE};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

pub const PROBE: Probe = Probe { id: "chat_reconnect", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const CANVAS: &str = "canvas_root";
/// Tool calls the scripted model makes before its answer.
const CALLS: usize = 4;
/// How long each pass stalls (seconds).
const STALL: f64 = 5.0;
const ANSWER: &str = "all done";

static PASS: AtomicUsize = AtomicUsize::new(0);
static CHAT: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
static ENDPOINT: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

fn responder(_req: &Value) -> (String, Plan) {
    let n = PASS.fetch_add(1, Ordering::SeqCst) + 1;
    let plan = Plan::stalled(STALL);
    if n <= CALLS {
        let chat = CHAT.lock().expect("lock").clone();
        return (format!(r#"{{"name":"send","arguments":{{"routing":{{"target_id":"{chat}"}},"payload":{{"type":"nope_{n}"}}}}}}"#), plan);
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
        r.set("a) cut: the page's socket came back", back);
    } else {
        // the notice is delivered by the page itself when the swallowing ends
        let noticed = ui.until(hold + 30.0, || async { Ok(pg.js_true("window.__noticed === true").await?) }).await?;
        r.set("a) dropped: the page was told its events were dropped", noticed);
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
    r.set(&format!("a) {name}: the tool calls drawn equal the stored ones within 2 s of the return"), equal_at.is_some());
    // the run goes on to its answer, drawn once, with the person's message drawn once
    let left = (90.0 - t0.elapsed().as_secs_f64()).max(1.0);
    let done = ui.until(left, || async { Ok(drawn(pg, &id).await.2) }).await?;
    let (calls, users, _) = drawn(pg, &id).await;
    info.insert(format!("{name}_end"), json!({"calls": calls, "users": users, "answer": done}));
    r.set(&format!("c) {name}: the answer is drawn"), done);
    r.set(&format!("c) {name}: the person's message is drawn once and all {CALLS} calls are"), users == 1 && calls == CALLS as i64);
    Ok(())
}

async fn run(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    // a chat per variant, seeded as records with its provider at the stub, side by side: both
    // are on the canvas from the start, so neither covers the other's composer
    let endpoint = ENDPOINT.lock().expect("lock").clone();
    let plug = json!({"handler_module": "vllm_backend.tools", "endpoint": endpoint, "model": "stub", "context_window": 32768, "max_tokens": 4096, "kv_slots": 4, "kv_overflow": "evict"});
    let (cells, agents) = chat_cells(&plug, &[("chat_cut", [300, 200, 440, 520]), ("chat_dropped", [800, 200, 440, 520])]);
    rig.init(&cells, &agents, false).await?;
    let rp = rig.page(1600, 1000, &[]).await?;
    let mut res: Result<()> = Ok(());
    for (name, cut) in [("cut", true), ("dropped", false)] {
        if let Err(e) = variant(rig, &rp, r, info, name, cut).await {
            res = Err(e);
            break;
        }
    }
    let errs = page_errors(&rp.logs());
    rig.close_page(rp).await?;
    res?;
    r.set("d) no page error", errs.is_empty());
    Ok(())
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&["vllm"], None).await?;
    let stub = Mock::vllm("stub").await?;
    stub.set_script(responder);
    rig.make_home()?;
    *ENDPOINT.lock().expect("lock") = stub.url();
    let (mut r, mut info) = (Checks::default(), Map::new());
    let res = run(&mut rig, &mut r, &mut info).await;
    rig.stop().await;
    stub.write_requests(&rig.art.join("stub").join("stub"))?;
    stub.stop();
    res?;
    Ok(r.finish(&mut rig, info, 3000))
}
