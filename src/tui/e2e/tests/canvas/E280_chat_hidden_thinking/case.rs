//! E280 chat_hidden_thinking (#973): an Anthropic chat whose model starts an EMPTY thinking
//! block (display off: `content_block_start` thinking "", no text) is THINKING to the view.
//!
//! Why whole product: the Anthropic stream stub, the canvas page and the chat renderer run in a real browser, and the thinking box is read from the drawn DOM.
//!
//! The stub answers the person with an empty thinking block held open `HOLD` s, then words.
//! a) while the block is open the chat view shows a live thinking box and a working state;
//! b) after it, the answer is drawn, and no thinking box with text remains.
//!
//! Runs as a case of E280's group (#925): [`chats`] is seeded at the group's launch, and [`case`]
//! plays on that host with its own stub; every check is named `E280: <its name>`.

use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::{chat_cells, Rig};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::ui::Ui;
use fantastic_e2e::mocks::{newest_message, Mock, Plan, DONE};
use fantastic_e2e::value::truthy;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

/// How long the stub holds its empty thinking block open.
const HOLD: f64 = 10.0;
/// The phases the view calls working.
const WORKING: [&str; 2] = ["thinking", "streaming"];
const ASK: &str = "think quietly";
const WORDS: &str = "Thought it over.";

fn responder(req: &Value) -> (String, Plan) {
    if newest_message(req).contains(ASK) {
        return (format!("<think></think>{WORDS} {DONE}"), Plan::stalled_mid(HOLD));
    }
    (format!("ok {DONE}"), Plan::default())
}

/// The view now: a live thinking box, the state pill's phase, the thinking boxes' texts, the agent bubbles.
async fn look(ui: &Ui<'_>) -> Result<Value> {
    let chat = ui.chat(0);
    let (phase, _) = chat.phase().await?;
    let t = chat.thinking().await?;
    let rows = chat.rows().await?;
    if rows.as_object().is_none_or(|o| o.is_empty()) {
        return Ok(Value::Null);
    }
    Ok(json!({"live": t["live"], "phase": phase, "thoughts": t["thoughts"], "agent": rows["agent"]}))
}

async fn until(pg: &Page, pred: impl Fn(&Value) -> bool, secs: f64) -> Result<Value> {
    let got = std::sync::Mutex::new(json!({}));
    let ui = Ui::new(pg);
    pg.until_fn(secs, || async {
        let now = look(&ui).await?;
        let hit = truthy(&now) && pred(&now);
        *got.lock().expect("lock") = now;
        Ok(hit)
    })
    .await?;
    Ok(got.into_inner().expect("lock"))
}

async fn drive(stub: &Mock, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let chat = Ui::new(pg).chat(0);
    if !chat.wait_drawn(30.0).await? {
        return Err("the chat view never drew".into());
    }
    chat.say(ASK).await?;
    // the live box AND a working phase in ONE snapshot (an event wait, 3 s short of the hold).
    // The phase is `streaming`, not `thinking`, while the empty block is open: the chat's first
    // streamed piece is the `<think>` marker itself, and its first piece emits `streaming`
    // (fantastic-ai agent_loop.rs `LiveView::send`); so either working phase is accepted.
    let live = until(pg, |v| v["live"].as_i64().unwrap_or(0) > 0 && WORKING.contains(&v["phase"].as_str().unwrap_or("")), HOLD - 3.0).await?;
    info.insert("E280: while_open".into(), live.clone());
    let working = WORKING.contains(&live["phase"].as_str().unwrap_or(""));
    r.set("E280: a) an empty thinking block shows a live thinking box and a working state", live["live"].as_i64().unwrap_or(0) > 0 && working);
    let after = until(pg, |v| v["agent"].as_array().is_some_and(|a| a.iter().any(|m| m.as_str().is_some_and(|t| t.contains(WORDS)))) && v["live"].as_i64() == Some(0), 30.0).await?;
    info.insert("E280: after".into(), after.clone());
    let answered = after["agent"].to_string().contains(WORDS);
    // NO THOUGHT TEXT: while the block was open its box was drawn and held no text; once the block
    // closed with none, the view removed the box (an empty thinking draft is dropped), so none is left.
    let empty_while_open = live["thoughts"].as_array().is_some_and(|a| !a.is_empty() && a.iter().all(|t| t.as_str() == Some("")));
    let no_text = empty_while_open && after["thoughts"].as_array().is_some_and(Vec::is_empty);
    r.set("E280: b) the answer is drawn after the block closes, no thought text kept", answered && no_text && after["live"].as_i64() == Some(0));
    r.set("E280: c) the stub answered the pass", stub.pass_count() >= 1);
    Ok(())
}

/// The chat and its provider, as records the group's launch seeds.
pub fn chats(stub: &Mock) -> (Vec<Value>, Vec<(String, Value)>) {
    let plug = json!({"handler_module": "anthropic_backend.tools", "endpoint": stub.url(), "model": "stub", "context_window": 32768});
    chat_cells(&plug, &[("chat_e280", [300, 200, 440, 520])])
}

/// The case on the group's host: its chat seeded at launch and the only cell shown; its page closed
/// with the origin's storage cleared.
pub async fn case(rig: &mut Rig, stub: &Mock, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    stub.set_script(responder);
    let rp = rig.page(1600, 1000, &[]).await?;
    let res = drive(stub, &rp, r, info).await;
    reset::clear_page(rig, rp).await?;
    res
}
