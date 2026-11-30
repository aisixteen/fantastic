//! E157 chat_view_renders — the html chat view (`fantastic-ai-core/src/chat_view.html`,
//! the `view` the chat's own `reflect` returns) drawn by a canvas cell, from a scripted model:
//!
//! a) the person says hello: a person bubble; the model answers in words with a `code`
//!    span and a run of two calls: an agent bubble with a code chip, and ONE row
//!    `2 tool calls` that opens to its calls;
//! b) the person asks a question: the model sends the person an inquiry (`user inquiry`,
//!    kind single): a card with the options, the header's state `asks you`;
//! c) a click on an option answers it: `answered`, the state pill gone;
//! d) a page reload: the cell draws the same history again.
//!
//! The model is the parity chat stub: each request's newest message picks the pass.
//!
//! The Rust twin of `probe.py` (#779 wave 5b). `test.yaml` still runs the Python probe
//! until the canvas phase validates this one; run it by hand with
//! `fantastic-e2e probe src/tui/e2e/tests/canvas/E157_chat_view_renders`.

use fantastic_e2e::browser::canvas::host_call;
use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::rig::{chat_drawn, chat_eval, chat_rows, say, Rig};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::mocks::{newest_message, Mock, Plan, DONE};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::truthy;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "chat_view_renders", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const LIST: &str = "<call name=\"send\"><routing><target_id>user</target_id></routing><payload><type>inquiries</type><asker>nobody</asker></payload></call>";
const ASK: &str = "<call name=\"send\"><routing><target_id>user</target_id></routing><payload><type>inquiry</type>\
<text>Which colour?</text><kind>single</kind><options><item>red</item><item>blue</item></options></payload></call>";

/// The scripted model: the newest message picks the pass.
fn responder(req: &Value) -> (String, Plan) {
    let last = newest_message(req);
    let first_line = last.split('\n').next().unwrap_or("");
    if last.starts_with("[reply to") && first_line.contains("inquiry") {
        return (format!("Thanks, noted. {DONE}"), Plan::default());
    }
    if last.starts_with("[reply to") {
        return (format!("Both calls are back. {DONE}"), Plan::default());
    }
    if last.contains("hello") {
        return (format!("Listing with `ls` now.\n{LIST}\n{LIST}"), Plan::default());
    }
    if last.contains("ask me") {
        return (ASK.to_string(), Plan::default());
    }
    (format!("ok {DONE}"), Plan::default())
}

fn strings(v: &Value) -> Vec<&str> {
    v.as_array().into_iter().flatten().filter_map(Value::as_str).collect()
}

fn len_of(v: &Value) -> usize {
    v.as_array().map_or(0, Vec::len)
}

/// The chat's rows once `pred` holds of them (they must have drawn), polled twice a second for `secs`.
async fn until(pg: &Page, pred: impl Fn(&Value) -> bool, secs: f64) -> Result<Value> {
    let mut got = json!({});
    for _ in 0..((secs * 2.0) as u64) {
        got = chat_rows(pg, 0).await?;
        if truthy(&got) && pred(&got) {
            return Ok(got);
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    Ok(got)
}

/// The chat is made as the canvas makes every AI (`canvas_root create`: a provider and its
/// chat, the chat holding `user` `inquiry`) and shown by a cell the root view places; the cell
/// draws the view the chat's `reflect` returns.
async fn open_chat(port: u16, guid: &str, stub: &Mock, pg: &Page, info: &mut Map<String, Value>) -> Result<()> {
    let made = host_call(
        port,
        "canvas_root",
        json!({"type": "create", "record": {"id": "chat_e157", "handler_module": "vllm_backend.tools", "endpoint": stub.url(), "model": "stub",
            "context_window": 32768, "max_tokens": 4096, "kv_slots": 4, "kv_overflow": "evict", "can_call": {"user": ["inquiry", "inquiries"]}}}),
    )
    .await?;
    info.insert("made".into(), made.clone());
    let id = made["id"].as_str().unwrap_or("chat_e157").to_string();
    let placed = host_call(port, &format!("{guid}|view_root"), json!({"type": "place", "backend_id": id, "x": 300, "y": 200, "width": 440, "height": 520})).await?;
    info.insert("placed".into(), placed.clone());
    if !chat_drawn(pg, 30.0, 0).await? {
        return Err(format!("the chat view never drew: {made} {placed}").into());
    }
    Ok(())
}

async fn drive(rig: &Rig, stub: &Mock, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let (port, guid) = (rig.port, rig.page_guid());
    tokio::time::sleep(Duration::from_millis(1500)).await;
    open_chat(port, &guid, stub, pg, info).await?;
    let got = until(pg, |g| truthy(&g["name"]), 25.0).await?;
    info.insert("head".into(), json!({"name": got["name"]}));
    r.set("1 the view draws, header names the chat", truthy(&got["name"]));
    say(pg, "hello there", 0).await?;
    let got = until(pg, |g| strings(&g["agent"]).iter().any(|m| m.contains("Both calls are back")) && truthy(&g["tools"]), 25.0).await?;
    info.insert("pass1".into(), got.clone());
    r.set("2 a person bubble", strings(&got["user"]).iter().any(|m| m.contains("hello there")));
    r.set("3 an agent bubble with a code chip", strings(&got["agent"]).iter().any(|m| m.contains("Listing with")) && strings(&got["code"]).contains(&"ls"));
    let tools = got["tools"].as_array().cloned().unwrap_or_default();
    r.set("4 ONE row, 2 tool calls, two entries", tools.len() == 1 && tools[0]["n"] == "2 tool calls" && tools[0]["calls"] == 2);
    say(pg, "please ask me", 0).await?;
    let got = until(pg, |g| truthy(&g["inquiries"]), 25.0).await?;
    info.insert("pass2".into(), got.clone());
    let inq = got["inquiries"].get(0).cloned().unwrap_or_else(|| json!({}));
    r.set(
        "5 an inquiry card with its options, state asks you",
        inq["q"] == "Which colour?"
            && inq["options"] == json!(["red", "blue"])
            && got["state"]["pill"].as_str().unwrap_or("").starts_with("asks you")
            && !truthy(&got["state"]["pill_hidden"]),
    );
    chat_eval(pg, "(()=>{[...d.querySelectorAll('#dialog .inq .row > button')].find(b=>b.textContent==='red').click(); return true;})()", 0).await?;
    let got = until(pg, |g| truthy(&g["inquiries"]) && truthy(&g["inquiries"][0]["answered"]) && truthy(&g["state"]["pill_hidden"]), 25.0).await?;
    info.insert("pass3".into(), got.clone());
    let inq = got["inquiries"].get(0).cloned().unwrap_or_else(|| json!({}));
    r.set(
        "6 a click answers it: answered, asks you gone",
        truthy(&inq["answered"]) && inq["status"].as_str().unwrap_or("").contains("red") && truthy(&got["state"]["pill_hidden"]),
    );
    let before_user = len_of(&got["user"]);
    pg.open(&rig.url).await?;
    let mut ok = false;
    for _ in 0..60 {
        if chat_drawn(pg, 1.0, 0).await? {
            ok = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let got = if ok { until(pg, |g| len_of(&g["user"]) >= before_user && len_of(&g["tools"]) >= 2, 25.0).await? } else { json!({}) };
    info.insert("reloaded".into(), got.clone());
    r.set(
        "7 a reload replays the history",
        truthy(&got)
            && strings(&got["user"]).iter().any(|m| m.contains("hello there"))
            && len_of(&got["tools"]) >= 2
            && got["tools"][0]["n"] == "2 tool calls"
            && !strings(&got["user"]).iter().any(|m| m.contains("[reply to"))
            && strings(&got["agent"]).iter().any(|m| m.contains("Both calls are back")),
    );
    let hist = host_call(port, "chat_e157", json!({"type": "history"})).await?;
    let rows: Vec<Value> = hist["rows"].as_array().cloned().unwrap_or_default().iter().map(|x| json!([x["role"], x["kind"], x["head"]])).collect();
    info.insert("history".into(), json!(rows));
    let errs = page_errors(&pg.logs());
    r.set("8 no page error", errs.is_empty());
    info.insert("page_errors".into(), json!(errs));
    Ok(())
}

async fn run(rig: &mut Rig, stub: &Mock, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    rig.init(&[], &[], false).await?;
    let rp = rig.page(1600, 1000, &[]).await?;
    let res = drive(rig, stub, &rp, r, info).await;
    rig.close_page(rp).await?;
    res
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&["vllm"], None).await?;
    let stub = Mock::vllm("stub").await?;
    stub.set_script(responder);
    rig.make_home(
        Some(&json!({"handler_module": "vllm_backend.tools", "endpoint": stub.url(), "model": "stub", "context_window": 32768, "max_tokens": 4096, "kv_slots": 4, "kv_overflow": "evict"})),
        "plug",
    )?;
    let (mut r, mut info) = (Checks::default(), Map::new());
    let res = run(&mut rig, &stub, &mut r, &mut info).await;
    rig.stop().await;
    stub.write_requests(&rig.art.join("stub").join("stub"))?;
    stub.stop();
    res?;
    Ok(r.finish(&mut rig, info, 4000))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pick(text: &str) -> String {
        responder(&json!({"messages": [{"content": text}]})).0
    }

    #[test]
    fn the_newest_message_picks_the_pass() {
        assert!(pick("hello there").starts_with("Listing with `ls` now.\n"));
        assert_eq!(pick("hello").matches("<call name=\"send\">").count(), 2);
        assert_eq!(pick("please ask me"), ASK);
        assert_eq!(pick("[reply to 3]\nx"), format!("Both calls are back. {DONE}"));
        assert_eq!(pick("[reply to 4 · user inquiry]\nred"), format!("Thanks, noted. {DONE}"));
        assert_eq!(pick("something"), format!("ok {DONE}"));
    }

    #[test]
    fn the_time_head_is_read_past() {
        assert!(pick("[2026-11-11 10:20 +02:00]\nhello").starts_with("Listing"));
    }
}
