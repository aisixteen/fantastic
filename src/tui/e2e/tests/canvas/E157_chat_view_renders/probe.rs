//! E157 chat_view_renders — the chat's renderer (the `fantastic-ai-core` chat bundle's
//! `renderer`) drawn in its frame body's shadow root, from a scripted model:
//!
//! Why whole product: the chat's renderer draws bubbles, code chips and tool rows in a shadow root of a real browser from a scripted model.
//!
//! a) the person says hello: a person bubble; the model answers in words with a `code`
//!    span and a run of two calls: an agent bubble with a code chip, and ONE row
//!    `2 tool calls` that opens to its calls;
//! b) the person asks a question: the model asks the person with its own inquiry (sent to
//!    itself, kind single): a card with the options, the header's state `asks you`;
//! c) a click on an option answers it in the chat (a message with the question's `re`):
//!    `answered`, the state pill gone;
//! d) a page reload: the cell draws the same history again;
//! e) a message to the chat from outside the page (its own `send`, another client) while
//!    the stub holds the answer: the view shows it before any answer, then once, above it (#963);
//! f) a second chat whose provider writes calls in the `xml` form: the person's message is
//!    answered in words and a raw call in our XML twin's form; once the pass settles the bubble shows
//!    the words alone, with no reload (#951).
//!
//! The model is the parity chat stub: each request's newest message picks the pass.

use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::mocks::{newest_message, Mock, Plan, DONE};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::value::truthy;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "chat_view_renders", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const LIST: &str = r#"{"name":"send","arguments":{"routing":{"target_id":"chat_e157"},"payload":{"type":"inquiries"}}}"#;
/// The question to the person: the chat's own `inquiry`, sent to itself (#1260).
const ASK: &str = r#"{"name":"send","arguments":{"routing":{"target_id":"chat_e157"},"payload":{"type":"inquiry","text":"Which colour?","kind":"single","options":["red","blue"]}}}"#;
/// The message sent to the chat from outside the page, and how long the stub holds its answer.
const OUTSIDE: &str = "a note from outside the page";
const HOLD: f64 = 6.0;
/// The xml chat's answer: words, then a raw `done` call in the `xml` form.
fn xml_words(words: &str) -> String {
    use fantastic_e2e::ai::grammar::{xml_close, xml_open};
    format!("{words}\n{}\n{}", xml_open("done"), xml_close())
}
fn xml_answer() -> String {
    xml_words("All set.")
}
fn xml_first() -> String {
    xml_words("Warmed up.")
}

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
    if last.contains(OUTSIDE) {
        return (format!("Outside answered. {DONE}"), Plan::stalled(HOLD));
    }
    if last.contains("first settle xml") {
        return (xml_first(), Plan::default());
    }
    if last.contains("settle xml") {
        return (xml_answer(), Plan::default());
    }
    (format!("ok {DONE}"), Plan::default())
}

fn strings(v: &Value) -> Vec<&str> {
    v.as_array().into_iter().flatten().filter_map(Value::as_str).collect()
}

fn len_of(v: &Value) -> usize {
    v.as_array().map_or(0, Vec::len)
}

/// The chat's rows once `pred` holds of them (they must have drawn), read at each change of the page for `secs`.
async fn until(pg: &Page, pred: impl Fn(&Value) -> bool, secs: f64) -> Result<Value> {
    let got = std::sync::Mutex::new(json!({}));
    pg.until_fn(secs, || async {
        let now = Ui::new(pg).chat(0).rows().await?;
        let hit = truthy(&now) && pred(&now);
        *got.lock().expect("lock") = now;
        Ok(hit)
    })
    .await?;
    let got = got.into_inner().expect("lock");
    Ok(got)
}

/// The chat is made as the canvas makes every AI (the canvas's `create`, called as the page calls it
/// as the page sends it: a provider and its chat), placed by the create's `meta`; its frame draws
/// the chat bundle's renderer.
async fn open_chat(rig: &Rig, stub: &Mock, pg: &Page, info: &mut Map<String, Value>) -> Result<()> {
    let made = make_chat(rig, json!({"id": "chat_e157", "handler_module": "vllm_backend.tools", "endpoint": stub.url(), "model": "stub",
        "context_window": 32768, "max_tokens": 4096, "kv_slots": 4, "kv_overflow": "evict"}), 300).await?;
    info.insert("made".into(), made.clone());
    if !Ui::new(pg).chat(0).wait_drawn(30.0).await? {
        return Err(format!("the chat view never drew: {made}").into());
    }
    Ok(())
}

/// The canvas's `create` of an AI from `record`, its cell placed at `x`.
async fn make_chat(rig: &Rig, record: Value, x: i64) -> Result<Value> {
    rig.page_call("canvas_root", "canvas_root", json!({"type": "create", "record": record, "meta": {"x": x, "y": 200, "w": 440, "h": 520}})).await
}

/// e) a message from outside the page: drawn when stored, before the held answer; then
/// once, above the answer.
async fn outside(rig: &Rig, stub: &Mock, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let before = stub.posts();
    let sent = rig.cell_call("chat_e157", json!({"type": "send", "text": OUTSIDE, "client_id": "outside"})).await?;
    info.insert("outside_sent".into(), sent);
    until(pg, |g| strings(&g["user"]).iter().any(|m| m.contains(OUTSIDE)), HOLD - 2.0).await?;
    // the stub holds the pass's answer from its arrival: the view is read once it has arrived
    let held = stub.until(|m| m.posts() > before, std::time::Duration::from_secs(3)).await;
    let got = Ui::new(pg).chat(0).rows().await?;
    info.insert("outside_early".into(), json!({"held": held, "user": got["user"], "agent": got["agent"]}));
    r.set(
        "8 a message from outside shows before its answer",
        held && strings(&got["user"]).iter().any(|m| m.contains(OUTSIDE)) && !strings(&got["agent"]).iter().any(|m| m.contains("Outside answered")),
    );
    until(pg, |g| strings(&g["agent"]).iter().any(|m| m.contains("Outside answered")), 20.0).await?;
    // the bubbles in the order the dialog draws them: the person's note once, above the answer
    let seq = Ui::new(pg).chat(0).sequence().await?;
    let mine: Vec<usize> = seq.iter().enumerate().filter(|(_, (role, text))| role == "user" && text.contains(OUTSIDE)).map(|(i, _)| i).collect();
    let answer_at = seq.iter().position(|(role, text)| role == "assistant" && text.contains("Outside answered"));
    let order = json!({"n": mine.len(), "at": mine.first().map_or(-1, |i| *i as i64), "answer": answer_at.map_or(-1, |i| i as i64)});
    info.insert("outside_after".into(), order.clone());
    r.set(
        "9 after its answer it shows once, above the answer",
        order["n"] == 1 && order["at"].as_i64().unwrap_or(-1) >= 0 && order["at"].as_i64() < order["answer"].as_i64(),
    );
    Ok(())
}

/// Until chat cell `id` has streamed `raw` live (the recorder below saw a bubble opening with
/// its words and holding a raw call) and then ended
/// its pass (its call's end read: idle, reason ok), at most `secs`.
async fn streamed_and_ended(pg: &Page, id: &str, raw: &str, secs: f64) -> Result<bool> {
    let chat = Ui::new(pg).chat_of(id);
    let head = raw.split('\n').next().unwrap_or(raw).to_string();
    pg.until_fn(secs, || async {
        let seen = chat.recorded().await?.iter().any(|t| t.trim().starts_with(&head));
        let (phase, reason) = chat.phase().await?;
        Ok(seen && phase == "idle" && reason == "ok")
    })
    .await
}

/// f) a chat writing calls in the `xml` form: once a pass settles, its bubble is the
/// answer's words, the raw call gone, with no reload. Two passes: the first of a fresh
/// view is drawn again anyway (its view still owes a redraw from its boot); the second
/// is the case.
async fn settled_xml(rig: &Rig, stub: &Mock, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let made = make_chat(rig, json!({"id": "chat_e157x", "handler_module": "vllm_backend.tools", "endpoint": stub.url(), "model": "stub",
        "call_form": "xml", "context_window": 32768, "max_tokens": 4096, "kv_slots": 4, "kv_overflow": "evict"}), 800).await?;
    info.insert("made_xml".into(), made.clone());
    let xml = Ui::new(pg).chat_of("chat_e157x");
    let drawn = xml.wait_drawn(30.0).await?;
    if !drawn {
        return Err(format!("the xml chat view never drew: {made}").into());
    }
    // what the bubbles show live, kept as they change: the raw call is seen streaming
    xml.record_agent_text(fantastic_e2e::ai::grammar::xml_close()).await?;
    xml.say("first settle xml").await?;
    let first = streamed_and_ended(pg, "chat_e157x", &xml_first(), 25.0).await?;
    xml.say("please settle xml").await?;
    let ended = streamed_and_ended(pg, "chat_e157x", &xml_answer(), 25.0).await?;
    let words = |g: &Value| {
        let agent = strings(&g["agent"]);
        agent.iter().any(|m| m.trim() == "Warmed up.") && agent.iter().any(|m| m.trim() == "All set.") && !agent.iter().any(|m| m.contains(fantastic_e2e::ai::grammar::xml_close()))
    };
    let got = std::sync::Mutex::new(json!({}));
    pg.until_fn(10.0, || async {
        let now = xml.rows().await?;
        let hit = words(&now);
        *got.lock().expect("lock") = now;
        Ok(hit)
    })
    .await?;
    let got = got.into_inner().expect("lock");
    let live = json!(xml.recorded().await?);
    let hist = rig.cell_call("chat_e157x", json!({"type": "history"})).await?;
    let rows: Vec<Value> = hist["rows"].as_array().cloned().unwrap_or_default().iter().map(|x| json!([x["id"], x["role"], x["kind"], x["head"]])).collect();
    info.insert("history_xml".into(), json!(rows));
    info.insert("xml_settled".into(), json!({"first": first, "ended": ended, "view": got, "live_raw": live}));
    r.set(
        "10 a settled xml answer shows its words, no raw call, with no reload",
        first && ended && strings(&got["user"]).iter().any(|m| m.contains("please settle xml")) && words(&got),
    );
    Ok(())
}

async fn drive(rig: &Rig, stub: &Mock, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    open_chat(rig, stub, pg, info).await?;
    let got = until(pg, |g| truthy(&g["name"]), 25.0).await?;
    info.insert("head".into(), json!({"name": got["name"]}));
    r.set("1 the view draws, header names the chat", truthy(&got["name"]));
    let chat = Ui::new(pg).chat(0);
    chat.say("hello there").await?;
    let got = until(pg, |g| strings(&g["agent"]).iter().any(|m| m.contains("Both calls are back")) && truthy(&g["tools"]), 25.0).await?;
    info.insert("pass1".into(), got.clone());
    r.set("2 a person bubble", strings(&got["user"]).iter().any(|m| m.contains("hello there")));
    r.set("3 an agent bubble with a code chip", strings(&got["agent"]).iter().any(|m| m.contains("Listing with")) && strings(&got["code"]).contains(&"ls"));
    let tools = got["tools"].as_array().cloned().unwrap_or_default();
    r.set("4 ONE row, 2 tool calls, two entries", tools.len() == 1 && tools[0]["n"] == "2 tool calls" && tools[0]["calls"] == 2);
    chat.say("please ask me").await?;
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
    chat.choose("red").await?;
    let got = until(pg, |g| truthy(&g["inquiries"]) && truthy(&g["inquiries"][0]["answered"]) && truthy(&g["state"]["pill_hidden"]), 25.0).await?;
    info.insert("pass3".into(), got.clone());
    let inq = got["inquiries"].get(0).cloned().unwrap_or_else(|| json!({}));
    r.set(
        "6 a click answers it: answered, asks you gone",
        truthy(&inq["answered"]) && inq["status"].as_str().unwrap_or("").contains("red") && truthy(&got["state"]["pill_hidden"]),
    );
    let before_user = len_of(&got["user"]);
    pg.open(&rig.url).await?;
    let ok = chat.wait_drawn(30.0).await?;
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
    let hist = rig.cell_call("chat_e157", json!({"type": "history"})).await?;
    let rows: Vec<Value> = hist["rows"].as_array().cloned().unwrap_or_default().iter().map(|x| json!([x["role"], x["kind"], x["head"]])).collect();
    info.insert("history".into(), json!(rows));
    outside(rig, stub, pg, r, info).await?;
    settled_xml(rig, stub, pg, r, info).await?;
    let errs = page_errors(&pg.logs());
    r.set("11 no page error", errs.is_empty());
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
        assert_eq!(pick("hello").matches(r#""name":"send""#).count(), 2);
        assert_eq!(pick("please ask me"), ASK);
        assert_eq!(pick("[reply to 3]\nx"), format!("Both calls are back. {DONE}"));
        assert_eq!(pick("[reply to 4 · user inquiry]\nred"), format!("Thanks, noted. {DONE}"));
        assert_eq!(pick("something"), format!("ok {DONE}"));
        assert_eq!(pick(&format!("[from x]\n{OUTSIDE}")), format!("Outside answered. {DONE}"));
        assert_eq!(pick("please settle xml"), xml_answer());
        assert_eq!(pick("first settle xml"), xml_first());
    }

    #[test]
    fn a_message_is_picked_as_sent() {
        assert!(pick("hello").starts_with("Listing"));
    }
}
