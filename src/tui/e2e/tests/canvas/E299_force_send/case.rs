//! E299 force_send (#1103): the chat's "Send now" cuts the reply in flight.
//!
//! Why whole product: the control, the `send` with `force`, the cut of a real streaming request and the request the next pass sends meet only in a page over the packaged kernel.
//!
//! The stub streams the first answer's first line, then holds the rest for a long time (a reply mid-generation).
//! a) while it is held the person types a second message and clicks "Send now";
//! b) the stub saw a second request whose messages begin with the first request's messages, byte for byte;
//! c) the second message comes right after them, and the cut reply is stored after it, marked as cut off by a new message;
//! d) the view draws the cut reply's row;
//! e) a new reply finishes.
//!
//! The composer's keys and the Stop control (#923, one wiring check each), read back from the chat's stored history:
//! g) Shift+Enter in the composer makes a new line and sends nothing; Enter then sends it, stored once;
//! h) Stop, pressed while a reply streams, stops it: the history gains a `stopped` row;
//! i) Esc in the composer while a reply streams stops it the same way.
//!
//! Runs as a case of E157's group (#925): the group's host (`../E157_chat_view_renders/probe.rs`)
//! seeds the chat at its one launch and calls [`case`]; each check is named `E299: <its name>`.
//! The group's stub served the cases before: "the first request" is the first one of this case.

use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::{chat_cells, Rig};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::mocks::{newest_message, Mock, Plan, DONE};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

const CHAT: &str = "chat_e299";

/// The chats of this case: shown while it runs, every other chat of the group hidden.
pub const CHATS: &[&str] = &[CHAT];

/// The chat and its provider (the stub) as records. Seeded at the group's launch.
pub fn seeds(stub: &Mock) -> (Vec<Value>, Vec<(String, Value)>) {
    let plug = json!({"handler_module": "vllm_backend.tools", "endpoint": stub.url(), "model": "stub", "context_window": 32768, "max_tokens": 4096, "kv_slots": 4, "kv_overflow": "evict"});
    chat_cells(&plug, &[(CHAT, [40, 40, 480, 600])])
}

/// This case's scripted model, set on the group's stub by the reset before the case.
pub fn script(stub: &Mock) {
    stub.set_script(responder);
}
/// How long the stub holds the first reply open after its first line.
const HOLD: f64 = 60.0;
const FIRST: &str = "first question";
const SECOND: &str = "second question";
const PARTIAL: &str = "writing the first part";
const CUT: &str = "cut off by a new message";
/// The message sent with Enter after a Shift+Enter (g).
const KEYED: &str = "a keyed line";
/// The messages whose replies are held mid-generation, then stopped: by the Stop control (h), by Esc (i).
const STOP_Q: &str = "please stop this one";
const ESC_Q: &str = "please escape this one";
const STOP_PARTIAL: &str = "writing what Stop cuts";
const ESC_PARTIAL: &str = "writing what Esc cuts";

fn responder(req: &Value) -> (String, Plan) {
    let texts = req["messages"].as_array().map(|m| m.iter().map(|x| x["content"].to_string()).collect::<Vec<_>>().join("\n")).unwrap_or_default();
    if newest_message(req).contains(FIRST) && !texts.contains(SECOND) {
        return (format!("{PARTIAL}\nthe rest {DONE}"), Plan::stalled_mid(HOLD));
    }
    if newest_message(req).contains(STOP_Q) {
        return (format!("{STOP_PARTIAL}\nthe rest {DONE}"), Plan::stalled_mid(HOLD));
    }
    if newest_message(req).contains(ESC_Q) {
        return (format!("{ESC_PARTIAL}\nthe rest {DONE}"), Plan::stalled_mid(HOLD));
    }
    (format!("second answer {DONE}"), Plan::default())
}

/// The text of one request message.
fn text_of(m: &Value) -> String {
    match &m["content"] {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

async fn drive(stub: &Mock, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let ui = Ui::new(pg);
    let chat = ui.chat_of(CHAT);
    ui.expect("the chat drew", 30.0, || async { chat.drawn().await }).await?;
    // the passes the group's stub served before this case: the first request is the one after them
    let base = stub.passes().len();
    chat.say(FIRST).await?;
    // the first reply is mid-generation: its first line is drawn and the rest is held
    let started = chat.rows_until(30.0, |g| g["agent"].as_array().is_some_and(|a| a.iter().any(|m| m.as_str().is_some_and(|t| t.contains(PARTIAL))))).await?;
    info.insert("mid".into(), started["agent"].clone());
    chat.say_now(SECOND).await?;
    let got = stub.until(|s| s.passes().len() >= base + 2, std::time::Duration::from_secs(30)).await;
    r.set("E299: a) a second request reached the stub after Send now", got);
    let passes = stub.passes();
    let msgs = |i: usize| -> Vec<Value> { passes.get(i).and_then(|p| p.body.as_ref()).and_then(|b| b["messages"].as_array().cloned()).unwrap_or_default() };
    let (m1, m2) = (msgs(base), msgs(base + 1));
    let n = m1.len();
    info.insert("lens".into(), json!([m1.len(), m2.len()]));
    let same = n > 0 && m2.len() > n && m1.iter().zip(m2.iter()).all(|(a, b)| serde_json::to_vec(a).ok() == serde_json::to_vec(b).ok());
    r.set("E299: b) the second request's messages begin with the first request's, byte for byte", same);
    let user2 = m2.iter().position(|m| text_of(m).contains(SECOND));
    let cut = m2.iter().rposition(|m| text_of(m).contains(CUT));
    info.insert("order".into(), json!({"user2": user2, "cut": cut, "n": n}));
    r.set("E299: c) the second message follows the first request's messages, the cut reply after it", user2 == Some(n) && cut.is_some_and(|c| user2.is_some_and(|u| c > u)));
    let seen = chat.rows_until(30.0, |g| g["agent"].as_array().is_some_and(|a| a.iter().any(|m| m.as_str().is_some_and(|t| t.contains(CUT))))).await?;
    info.insert("rows".into(), seen["agent"].clone());
    r.set("E299: d) the view draws the cut reply's row", seen["agent"].as_array().is_some_and(|a| a.iter().any(|m| m.as_str().is_some_and(|t| t.contains(CUT)))));
    let done = chat.rows_until(30.0, |g| g["agent"].as_array().is_some_and(|a| a.iter().any(|m| m.as_str().is_some_and(|t| t.contains("second answer"))))).await?;
    r.set("E299: e) a new reply finishes", done["agent"].as_array().is_some_and(|a| a.iter().any(|m| m.as_str().is_some_and(|t| t.contains("second answer")))));
    Ok(())
}

/// What the chat's history stores: the person's texts, and how many `stopped` rows it holds.
async fn stored(rig: &Rig) -> Result<(Vec<String>, usize)> {
    let h = rig.cell_call(CHAT, json!({"type": "history"})).await?;
    let rows = h["rows"].as_array().cloned().unwrap_or_default();
    let users = rows.iter().filter(|x| x["role"] == "user").filter_map(|x| x["head"].as_str().map(str::to_string)).collect();
    Ok((users, rows.iter().filter(|x| x["kind"] == "stopped").count()))
}

/// A reply held mid-generation for `question`, stopped by Esc (`esc`) or by the Stop control;
/// whether the history then holds one `stopped` row more.
async fn stopped_by(rig: &Rig, stub: &Mock, pg: &Page, question: &str, esc: bool) -> Result<bool> {
    let ui = Ui::new(pg);
    let chat = ui.chat_of(CHAT);
    let before = stored(rig).await?.1;
    let asked = stub.passes().len();
    chat.say(question).await?;
    // the reply streams: the stub holds its request mid-generation, this view's call is live
    // (its phase) and its Stop control shows
    let held = stub.until(|s| s.passes().len() > asked, std::time::Duration::from_secs(30)).await;
    let stop = chat.part("stop")?;
    let live = held && ui.until(30.0, || async { Ok(["thinking", "streaming"].contains(&chat.phase().await?.0.as_str()) && stop.shown().await?) }).await?;
    if !live {
        return Ok(false);
    }
    if esc {
        chat.key("Escape", false).await?;
    } else {
        stop.click().await?;
    }
    ui.until(30.0, || async { Ok(stored(rig).await?.1 > before) }).await
}

/// g) to i): the composer's keys and the Stop control, each read back from the stored history.
async fn controls(rig: &Rig, stub: &Mock, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let ui = Ui::new(pg);
    let chat = ui.chat_of(CHAT);
    let input = chat.part("text")?;
    input.type_text(KEYED).await?;
    chat.key("Enter", true).await?;
    // a send empties the composer at once: a composer holding the line and a new line sent nothing
    let want = format!("{KEYED}\n");
    let newline = ui.until(10.0, || async { Ok(input.value().await?.as_deref() == Some(want.as_str())) }).await?;
    let held = input.value().await?;
    chat.key("Enter", false).await?;
    let sent = ui.until(30.0, || async { Ok(stored(rig).await?.0.iter().any(|t| t.contains(KEYED))) }).await?;
    let once = stored(rig).await?.0.iter().filter(|t| t.contains(KEYED)).count() == 1;
    let emptied = input.value().await?.is_some_and(|v| v.is_empty());
    info.insert("keyed".into(), json!({"held": held, "sent": sent, "once": once, "emptied": emptied}));
    r.set("E299: g) Shift+Enter makes a new line and sends nothing; Enter sends it, stored once", newline && sent && once && emptied);
    // its answer has come before the next send: nothing of this pass is in flight
    chat.rows_until(30.0, |g| g["agent"].as_array().is_some_and(|a| a.iter().filter(|m| m.as_str().is_some_and(|t| t.contains("second answer"))).count() >= 2)).await?;
    let by_stop = stopped_by(rig, stub, pg, STOP_Q, false).await?;
    r.set("E299: h) Stop pressed while a reply streams stops it: the history stores a stopped row", by_stop);
    let by_esc = stopped_by(rig, stub, pg, ESC_Q, true).await?;
    r.set("E299: i) Esc in the composer while a reply streams stops it: the history stores a stopped row", by_esc);
    info.insert("stopped_rows".into(), json!(stored(rig).await?.1));
    Ok(())
}

/// THE CASE: its page, a) to i) on it, then the page closed with its storage cleared.
///
/// # Errors
/// The page could not be opened or driven.
pub async fn case(w: &mut super::World) -> Result<()> {
    let super::World { rig, stub, page, r, info, .. } = w;
    let rp = page.insert(rig.page(1400, 900, &[]).await?);
    let res = match drive(stub, rp, r, info).await {
        Ok(()) => controls(rig, stub, rp, r, info).await,
        e => e,
    };
    let errs = page_errors(&rp.logs());
    if let Some(rp) = page.take() {
        reset::clear_page(rig, rp).await?;
    }
    res?;
    r.set("E299: f) no page error", errs.is_empty());
    Ok(())
}
