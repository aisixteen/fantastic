//! E349 chat_rewind (#1355): "back to here" on a message takes the conversation back to it, in place.
//!
//! Why whole product: the control, the page's `stop` and `context_fold`, the fold the kernel writes and the request the next pass sends meet only in a page over the packaged kernel.
//!
//! Two exchanges are stored (two requests), then the person presses "back to here" on the first message:
//! a) the page asks first, and "Cancel" sends nothing;
//! b) confirmed, the rows after the message leave the transcript and one line stands for them, with their count;
//! c) nothing was deleted: the chat's history holds every row, and a fold made by `context_fold` that ends the view;
//! d) the next message's request begins with the first request's messages, byte for byte, then one more message, then the new one; nothing of the rows set aside is in it;
//! e) a press on the line shows the rows set aside, a second press hides them;
//! f) a second rewind to the same message takes the first one's fold whole: one line, more rows behind it, and the next request holds nothing of the exchange between them;
//! g) pressed while a reply streams, the reply is stopped first: the history gains a `stopped` row and a third fold, and the next request holds nothing of the stopped exchange;
//! i) the chat asks the person a question (its card in the chat, the `?` on its row in the agents list), then the person goes back to the first message: the question is closed (#1260): the card and the row's mark go, the chat lists no open question, and a reload shows the same.
//!
//! Runs as a case of E157's group (#925): the group's host (`../E157_chat_view_renders/probe.rs`)
//! seeds the chat at its one launch and calls [`case`]; each check is named `E349: <its name>`.
//! The group's stub served the cases before: "the first request" is the first one of this case.

use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::{chat_cells, Rig};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::mocks::{newest_message, Mock, Plan};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::time::Duration;

const CHAT: &str = "chat_e349";

/// The chats of this case: shown while it runs, every other chat of the group hidden.
pub const CHATS: &[&str] = &[CHAT];

/// The chat and its provider (the stub) as records. Seeded at the group's launch.
pub fn seeds(stub: &Mock) -> (Vec<Value>, Vec<(String, Value)>) {
    let plug = json!({"handler_module": "vllm_backend.tools", "endpoint": stub.url(), "model": "stub", "context_window": 32768, "max_tokens": 4096, "kv_slots": 4, "kv_overflow": "evict"});
    chat_cells(&plug, &[(CHAT, [40, 40, 480, 700])])
}

/// This case's scripted model, set on the group's stub by the reset before the case.
pub fn script(stub: &Mock) {
    stub.set_script(responder);
}

/// The person's messages, in the order they are sent; the reply to the last is held mid-generation.
const ASKED: [&str; 6] = ["alpha question", "bravo question", "charlie question", "delta question", "echo question", "foxtrot question"];
const HELD: &str = "echo question";
const HELD_PARTIAL: &str = "writing the echo reply";
/// How long the stub holds the held reply open after its first line.
const HOLD: f64 = 60.0;

/// The reply to `question`: its first word, then `reply`.
fn reply_to(question: &str) -> String {
    format!("{} reply", question.split(' ').next().unwrap_or_default())
}

/// The message that makes the chat ask the person, and the question it asks with its own `inquiry`.
const ASKS: &str = "golf question";
const QUESTION: &str = "Which colour?";

fn responder(req: &Value) -> (String, Plan) {
    let newest = newest_message(req);
    if newest.contains(ASKS) {
        return (format!(r#"{{"name":"send","arguments":{{"routing":{{"target_id":"{CHAT}"}},"type":"inquiry","text":"{QUESTION}","kind":"single","options":["red","blue"]}}}}"#), Plan::default());
    }
    if newest.contains(HELD) {
        return (format!("{HELD_PARTIAL}\nthe rest"), Plan::stalled_mid(HOLD));
    }
    let q = ASKED.iter().find(|q| newest.contains(*q)).copied().unwrap_or("no");
    (format!("{}", reply_to(q)), Plan::default())
}

/// The text of one request message.
fn text_of(m: &Value) -> String {
    match &m["content"] {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// The messages of the stub's pass `i`.
fn messages(stub: &Mock, i: usize) -> Vec<Value> {
    stub.passes().get(i).and_then(|p| p.body.as_ref()).and_then(|b| b["messages"].as_array().cloned()).unwrap_or_default()
}

/// The chat's stored history rows.
async fn history(rig: &Rig) -> Result<Vec<Value>> {
    Ok(rig.cell_call(CHAT, json!({"type": "history"})).await?["rows"].as_array().cloned().unwrap_or_default())
}

/// The folds a `context_fold` made that end the model's view, from the chat's whole rows: each
/// fold row whose view row (the next `view` row) says so. Their ids, oldest first.
async fn rewinds(rig: &Rig) -> Result<Vec<i64>> {
    let rows = rig.cell_call(CHAT, json!({"type": "rows"})).await?["rows"].as_array().cloned().unwrap_or_default();
    let mut out = Vec::new();
    for (i, f) in rows.iter().enumerate().filter(|(_, r)| r["kind"] == "fold") {
        let view = rows[i..].iter().find(|r| r["kind"] == "view");
        let ends = view.is_some_and(|v| v["why"] == "context_fold" && v["ids"].as_array().and_then(|a| a.last()).is_some_and(|l| l["id"] == f["id"]));
        if let (true, Some(id)) = (ends, f["id"].as_i64()) {
            out.push(id);
        }
    }
    Ok(out)
}

/// "back to here" on the first message, confirmed.
async fn back_to_first(ui: &Ui<'_>) -> Result<()> {
    let chat = ui.chat_of(CHAT);
    ui.expect("the way back at the message", 10.0, || async { chat.part("rewind")?.present().await }).await?;
    chat.part("rewind")?.click().await?;
    ui.expect("the page asks before it goes back", 10.0, || async { chat.part("rewind-ask")?.shown().await }).await?;
    chat.part("rewind-yes")?.click().await
}

/// The transcript is the first message alone, and one line stands for `n` rows.
async fn shorter(ui: &Ui<'_>, n: usize) -> Result<bool> {
    let chat = ui.chat_of(CHAT);
    let want = format!("{n} rows set aside · show");
    ui.until(30.0, || async { Ok(chat.sequence().await? == [("user".to_string(), ASKED[0].to_string())] && chat.part("aside-line")?.text().await?.as_deref() == Some(want.as_str())) }).await
}

/// `question` sent and answered: the stub's passes then.
async fn ask(ui: &Ui<'_>, stub: &Mock, question: &str) -> Result<usize> {
    let chat = ui.chat_of(CHAT);
    let before = stub.passes().len();
    chat.say(question).await?;
    let want = reply_to(question);
    chat.rows_until(30.0, |g| g["agent"].as_array().is_some_and(|a| a.iter().any(|m| m.as_str().is_some_and(|t| t.contains(&want))))).await?;
    stub.until(|s| s.passes().len() > before, Duration::from_secs(30)).await;
    Ok(stub.passes().len())
}

/// The request `after` begins with `first`'s messages byte for byte, then holds one message more
/// (the fold) and one that says `question`; none of `gone` is in it.
fn goes_on(first: &[Value], after: &[Value], question: &str, gone: &[String]) -> bool {
    let n = first.len();
    let same = n > 0 && after.len() == n + 2 && first.iter().zip(after.iter()).all(|(a, b)| serde_json::to_vec(a).ok() == serde_json::to_vec(b).ok());
    let texts = after.iter().map(text_of).collect::<Vec<_>>().join("\n");
    same && after.last().is_some_and(|m| text_of(m).contains(question)) && gone.iter().all(|g| !texts.contains(g))
}

async fn drive(rig: &Rig, stub: &Mock, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let ui = Ui::new(pg);
    let chat = ui.chat_of(CHAT);
    ui.expect("the chat drew", 30.0, || async { chat.drawn().await }).await?;
    // the passes the group's stub served before this case: the first request is the one after them
    let base = stub.passes().len();
    ask(&ui, stub, ASKED[0]).await?;
    ask(&ui, stub, ASKED[1]).await?;
    let first = messages(stub, base);
    let stored = history(rig).await?;
    let after_first = stored.iter().skip_while(|x| !x["head"].as_str().is_some_and(|h| h.contains(ASKED[0]))).skip(1).count();
    info.insert("stored".into(), json!({"rows": stored.len(), "after_first": after_first, "first_request": first.len()}));

    // a) asked first; Cancel sends nothing
    ui.expect("the way back at the message", 10.0, || async { chat.part("rewind")?.present().await }).await?;
    chat.part("rewind")?.click().await?;
    let asked = ui.until(10.0, || async { chat.part("rewind-ask")?.shown().await }).await?;
    chat.part("rewind-no")?.click().await?;
    let closed = ui.until(10.0, || async { Ok(!chat.part("rewind-ask")?.present().await?) }).await?;
    r.set("E349: a) the page asks first, and Cancel sends nothing", asked && closed && rewinds(rig).await?.is_empty() && history(rig).await?.len() == stored.len());

    // b) confirmed: the shorter conversation, one line for the rows set aside
    back_to_first(&ui).await?;
    let short = shorter(&ui, after_first).await?;
    info.insert("after_rewind".into(), json!({"sequence": chat.sequence().await?, "line": chat.part("aside-line")?.text().await?}));
    r.set("E349: b) the rows after the message leave the transcript; one line stands for them, with their count", short && after_first >= 3);

    // c) nothing deleted; the fold is `context_fold`'s and ends the view
    let now = history(rig).await?;
    let kept = stored.iter().all(|x| now.iter().any(|y| y["id"] == x["id"]));
    let made = rewinds(rig).await?;
    info.insert("folds".into(), json!(made));
    r.set("E349: c) every row is still stored, behind one fold that `context_fold` made at the end of the view", kept && made.len() == 1);

    // d) the next request: the first one's messages, the fold, the new message
    let n = ask(&ui, stub, ASKED[2]).await?;
    let next = messages(stub, n - 1);
    let gone = vec![reply_to(ASKED[0]), ASKED[1].to_string(), reply_to(ASKED[1])];
    info.insert("next_request".into(), json!(next.iter().map(text_of).collect::<Vec<_>>()));
    r.set("E349: d) the next request begins with the first request byte for byte, then the fold and the new message; nothing set aside is in it", goes_on(&first, &next, ASKED[2], &gone));

    // e) the line shows what was set aside, and hides it again
    let line = chat.part("aside-line")?;
    line.click().await?;
    let aside = chat.part("aside-rows")?;
    let bubbles = || chat.aside_texts();
    let said = |b: &[Value], t: &str| b.iter().any(|x| x.as_str().is_some_and(|s| s.contains(t)));
    let open = ui.until(15.0, || async { let b = bubbles().await?; Ok(aside.shown().await? && gone.iter().all(|g| said(&b, g))) }).await?;
    info.insert("aside".into(), json!(bubbles().await?));
    line.click().await?;
    let hidden = ui.until(10.0, || async { Ok(!aside.shown().await?) }).await?;
    r.set("E349: e) a press on the line shows the rows set aside, a second press hides them", open && hidden);

    // f) a second rewind takes the first one's fold whole
    let before_second = history(rig).await?.iter().filter(|x| x["kind"] != "fold").skip_while(|x| !x["head"].as_str().is_some_and(|h| h.contains(ASKED[0]))).skip(1).count();
    back_to_first(&ui).await?;
    let short = shorter(&ui, before_second).await?;
    let made = rewinds(rig).await?;
    let n = ask(&ui, stub, ASKED[3]).await?;
    let next = messages(stub, n - 1);
    let mut gone2 = gone.clone();
    gone2.extend([ASKED[2].to_string(), reply_to(ASKED[2])]);
    info.insert("second".into(), json!({"folds": made, "line_rows": before_second, "request": next.iter().map(text_of).collect::<Vec<_>>()}));
    r.set("E349: f) a second rewind takes the first one's fold whole: one line, and the next request holds nothing of the exchange between them", short && made.len() == 2 && before_second > after_first && goes_on(&first, &next, ASKED[3], &gone2));

    // g) while a reply streams: stopped first
    let stops = |rows: &[Value]| rows.iter().filter(|x| x["kind"] == "stopped").count();
    let before = stops(&history(rig).await?);
    let served = stub.passes().len();
    chat.say(HELD).await?;
    let held = stub.until(|s| s.passes().len() > served, Duration::from_secs(30)).await;
    let live = held && ui.until(30.0, || async { Ok(["thinking", "streaming"].contains(&chat.phase().await?.0.as_str()) && chat.part("stop")?.shown().await?) }).await?;
    back_to_first(&ui).await?;
    let stopped = ui.until(30.0, || async { Ok(stops(&history(rig).await?) > before && rewinds(rig).await?.len() == 3) }).await?;
    let line = chat.part("aside-line")?.text().await?;
    let n = ask(&ui, stub, ASKED[5]).await?;
    let next = messages(stub, n - 1);
    let mut gone3 = gone2.clone();
    gone3.extend([ASKED[3].to_string(), HELD.to_string(), HELD_PARTIAL.to_string()]);
    info.insert("running".into(), json!({"live": live, "stopped": stopped, "line": line, "request": next.iter().map(text_of).collect::<Vec<_>>(), "sequence": chat.sequence().await?}));
    r.set("E349: g) pressed while a reply streams, the reply is stopped first, then set aside with the rest; the next request holds nothing of it", live && stopped && goes_on(&first, &next, ASKED[5], &gone3));

    // i) a question asked after the message the person goes back to is closed by the way back (#1260)
    let list = ui.agents_list();
    let open = || async { Ok::<_, fantastic_e2e::Error>(rig.cell_call(CHAT, json!({"type": "inquiries"})).await?["inquiries"].as_array().map_or(0, Vec::len)) };
    let card = chat.part("inquiry")?;
    chat.say(ASKS).await?;
    let asked = ui.until(30.0, || async { Ok(card.shown().await? && card.text().await?.unwrap_or_default().contains(QUESTION) && list.badge_kind(CHAT).await?.as_deref() == Some("ask")) }).await? && open().await? == 1;
    // the chat's answer to its own accepted question has ended before the page goes back
    let quiet = ui.until(30.0, || async { Ok(!chat.part("stop")?.shown().await?) }).await?;
    // the question's card made the conversation longer than the pane: the first message is scrolled to
    chat.scroll(-4000.0).await?;
    pg.frames(6).await?;
    back_to_first(&ui).await?;
    let gone = || async { Ok(!card.present().await? && list.badge_kind(CHAT).await?.as_deref() != Some("ask")) };
    let closed = ui.until(30.0, gone).await? && open().await? == 0;
    pg.open(&rig.url).await?;
    let drawn = chat.wait_drawn(30.0).await? && ui.until(30.0, || async { list.row(CHAT).present().await }).await?;
    pg.frames(12).await?;
    let stays = drawn && gone().await? && open().await? == 0;
    info.insert("asked_then_back".into(), json!({"asked": asked, "quiet": quiet, "closed": closed, "drawn": drawn, "stays": stays, "open": open().await?, "badge": list.badge_kind(CHAT).await?}));
    r.set("E349: i) a question the chat asked after the message is closed when the person goes back to it: its card and the list's mark go, the chat lists none open, also after a reload", asked && quiet && closed && stays);
    Ok(())
}

/// THE CASE: its page, a) to g) on it, then the page closed with its storage cleared.
///
/// # Errors
/// The page could not be opened or driven.
pub async fn case(w: &mut super::World) -> Result<()> {
    let super::World { rig, stub, page, r, info, .. } = w;
    let rp = page.insert(rig.page(1400, 900, &[]).await?);
    let res = drive(rig, stub, rp, r, info).await;
    let errs = page_errors(&rp.logs());
    if let Some(rp) = page.take() {
        reset::clear_page(rig, rp).await?;
    }
    res?;
    r.set("E349: h) no page error", errs.is_empty());
    Ok(())
}
