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

use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::mocks::{newest_message, Mock, Plan, DONE};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "force_send", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const CANVAS: &str = "canvas_root";
const CHAT: &str = "chat_e299";
/// How long the stub holds the first reply open after its first line.
const HOLD: f64 = 60.0;
const FIRST: &str = "first question";
const SECOND: &str = "second question";
const PARTIAL: &str = "writing the first part";
const CUT: &str = "cut off by a new message";

fn responder(req: &Value) -> (String, Plan) {
    let texts = req["messages"].as_array().map(|m| m.iter().map(|x| x["content"].to_string()).collect::<Vec<_>>().join("\n")).unwrap_or_default();
    if newest_message(req).contains(FIRST) && !texts.contains(SECOND) {
        return (format!("{PARTIAL}\nthe rest {DONE}"), Plan::stalled_mid(HOLD));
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
    chat.say(FIRST).await?;
    // the first reply is mid-generation: its first line is drawn and the rest is held
    let started = chat.rows_until(30.0, |g| g["agent"].as_array().is_some_and(|a| a.iter().any(|m| m.as_str().is_some_and(|t| t.contains(PARTIAL))))).await?;
    info.insert("mid".into(), started["agent"].clone());
    chat.say_now(SECOND).await?;
    let got = stub.until(|s| s.passes().len() >= 2, std::time::Duration::from_secs(30)).await;
    r.set("a) a second request reached the stub after Send now", got);
    let passes = stub.passes();
    let msgs = |i: usize| -> Vec<Value> { passes.get(i).and_then(|p| p.body.as_ref()).and_then(|b| b["messages"].as_array().cloned()).unwrap_or_default() };
    let (m1, m2) = (msgs(0), msgs(1));
    let n = m1.len();
    info.insert("lens".into(), json!([m1.len(), m2.len()]));
    let same = n > 0 && m2.len() > n && m1.iter().zip(m2.iter()).all(|(a, b)| serde_json::to_vec(a).ok() == serde_json::to_vec(b).ok());
    r.set("b) the second request's messages begin with the first request's, byte for byte", same);
    let user2 = m2.iter().position(|m| text_of(m).contains(SECOND));
    let cut = m2.iter().rposition(|m| text_of(m).contains(CUT));
    info.insert("order".into(), json!({"user2": user2, "cut": cut, "n": n}));
    r.set("c) the second message follows the first request's messages, the cut reply after it", user2 == Some(n) && cut.is_some_and(|c| user2.is_some_and(|u| c > u)));
    let seen = chat.rows_until(30.0, |g| g["agent"].as_array().is_some_and(|a| a.iter().any(|m| m.as_str().is_some_and(|t| t.contains(CUT))))).await?;
    info.insert("rows".into(), seen["agent"].clone());
    r.set("d) the view draws the cut reply's row", seen["agent"].as_array().is_some_and(|a| a.iter().any(|m| m.as_str().is_some_and(|t| t.contains(CUT)))));
    let done = chat.rows_until(30.0, |g| g["agent"].as_array().is_some_and(|a| a.iter().any(|m| m.as_str().is_some_and(|t| t.contains("second answer"))))).await?;
    r.set("e) a new reply finishes", done["agent"].as_array().is_some_and(|a| a.iter().any(|m| m.as_str().is_some_and(|t| t.contains("second answer")))));
    Ok(())
}

async fn run(rig: &mut Rig, stub: &Mock, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    rig.init(&[], &[], false).await?;
    let rp = rig.page(1400, 900, &[]).await?;
    // made while the page is open, as E297 and E298 do
    rig.page_call(CANVAS, CANVAS, json!({"type": "create", "record": {"id": CHAT, "handler_module": "vllm_backend.tools", "endpoint": stub.url(), "model": "stub", "context_window": 32768, "max_tokens": 4096, "kv_slots": 4, "kv_overflow": "evict"}, "meta": {"x": 40, "y": 40, "w": 480, "h": 600}})).await?;
    let res = drive(stub, &rp, r, info).await;
    let errs = page_errors(&rp.logs());
    rig.close_page(rp).await?;
    res?;
    r.set("f) no page error", errs.is_empty());
    Ok(())
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&["vllm"], None).await?;
    let stub = Mock::vllm("stub").await?;
    stub.set_script(responder);
    rig.make_home(Some(&json!({"handler_module": "vllm_backend.tools", "endpoint": stub.url(), "model": "stub", "context_window": 32768, "max_tokens": 4096, "kv_slots": 4, "kv_overflow": "evict"})), "plug")?;
    let (mut r, mut info) = (Checks::default(), Map::new());
    let res = run(&mut rig, &stub, &mut r, &mut info).await;
    rig.stop().await;
    stub.write_requests(&rig.art.join("stub").join("stub"))?;
    stub.stop();
    res?;
    Ok(r.finish(&mut rig, info, 3000))
}
