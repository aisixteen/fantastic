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
//! i) the chat asks the person a question (its card in the chat, the `?` on its row in the agents list), then the person goes back to the first message: the question is closed (#1260): the card and the row's mark go, the chat lists no open question, and a reload shows the same;
//! k) ANOTHER AGENT starts it: a second chat, played by the scripted model, holds `stop` and `context_fold` on the first one and is asked to take it back while a reply streams there. It calls `stop`, then `context_fold` from the row it was given: the reply is stopped in that agent's name, the page that watches draws the shorter conversation with no press, and the next request begins with the first one byte for byte and holds nothing set aside.
//!
//! Then the page is closed, THE KERNEL RESTARTS on the same project, and a new page is opened:
//! l) the rows set aside stay so: the same transcript, the same line with the same count, the same folds, every row still stored;
//! m) the chat goes on from the point it was taken back to: the next request is the last one before the restart byte for byte, its answer, the note of the recall a chat owes after a start, then the new message, and holds nothing set aside;
//! n) the way back still works: the line shows its rows and hides them, and "back to here" on the first message takes the conversation back once more.
//!
//! Runs as a case of E157's group (#925): the group's host (`../E157_chat_view_renders/probe.rs`)
//! seeds the chat at its one launch and calls [`case`]; each check is named `E349: <its name>`.
//! The group's stub served the cases before: "the first request" is the first one of this case.

use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::{chat_cells, Rig, RigPage};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::lines::call;
use fantastic_e2e::mocks::{newest_message, Mock, Plan};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::time::Duration;

const CHAT: &str = "chat_e349";
/// The agent that takes the chat back (k): a chat of its own, holding [`HELD_VERBS`] on [`CHAT`].
const LEAD: &str = "chat_e349_lead";
/// The verbs a rewind is made of: all the lead holds on the chat.
const HELD_VERBS: [&str; 2] = ["stop", "context_fold"];

/// The chats of this case: shown while it runs, every other chat of the group hidden.
pub const CHATS: &[&str] = &[CHAT, LEAD];

/// The two chats, side by side, and their providers (the stub) as records. Seeded at the group's launch.
pub fn seeds(stub: &Mock) -> (Vec<Value>, Vec<(String, Value)>) {
    let plug = json!({"handler_module": "vllm_backend.tools", "endpoint": stub.url(), "model": "stub", "context_window": 32768, "max_tokens": 4096, "kv_slots": 4, "kv_overflow": "evict"});
    let (mut cells, agents) = chat_cells(&plug, &[(CHAT, [40, 40, 480, 700]), (LEAD, [560, 40, 480, 700])]);
    for c in cells.iter_mut().filter(|c| c["id"] == LEAD) {
        c["can"][CHAT] = call(&HELD_VERBS);
    }
    (cells, agents)
}

/// This case's scripted model, set on the group's stub by the reset before the case.
pub fn script(stub: &Mock) {
    stub.set_script(responder);
}

/// The person's messages, in the order they are first sent; the reply to [`HELD`] is held mid-generation.
const ASKED: [&str; 9] = ["alpha question", "bravo question", "charlie question", "delta question", "echo question", "foxtrot question", "hotel question", "india question", "juliett question"];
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

/// What the lead is asked, the row the chat's fold starts at after it, and the text it gives that fold.
const TAKE_BACK: &str = "take the chat back from row ";
const TAKEN_BACK: &str = "The lead took the conversation back to this point.";

/// How the note of a recall begins: a chat owes one on its first pass after a start.
const RECALL_NOTE: &str = "[recall ";

/// The row the lead was asked to fold from: in the newest message of its request that says [`TAKE_BACK`].
fn row_asked(req: &Value) -> Option<i64> {
    let asked = req["messages"].as_array()?.iter().rev().map(text_of).find(|t| t.contains(TAKE_BACK))?;
    let digits: String = asked.split_once(TAKE_BACK)?.1.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// The lead's answer to its newest message, when it is the lead's: asked, it stops the chat; told
/// the chat is stopped, it folds from the row it was given; told of the fold, it is done.
fn lead_answer(req: &Value, newest: &str) -> Option<String> {
    let to_chat = |payload: Value| {
        let mut arguments = payload;
        arguments["routing"] = json!({"target_id": CHAT});
        json!({"name": "send", "arguments": arguments}).to_string()
    };
    if newest.contains(&format!("{CHAT} {}", HELD_VERBS[1])) {
        return Some("the chat is back".to_string());
    }
    if newest.contains(&format!("{CHAT} {}", HELD_VERBS[0])) {
        return Some(to_chat(json!({"type": HELD_VERBS[1], "from": row_asked(req)?, "summary": TAKEN_BACK})));
    }
    newest.contains(TAKE_BACK).then(|| to_chat(json!({"type": HELD_VERBS[0]})))
}

fn responder(req: &Value) -> (String, Plan) {
    let newest = newest_message(req);
    if let Some(said) = lead_answer(req, &newest) {
        return (said, Plan::default());
    }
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

/// Every stored history row of chat `id`, oldest first: the newest page, then back with `before`.
async fn history_of(rig: &Rig, id: &str) -> Result<Vec<Value>> {
    let mut out: Vec<Value> = Vec::new();
    let mut ask = json!({"type": "history"});
    loop {
        let r = rig.cell_call(id, ask).await?;
        let mut page = r["rows"].as_array().cloned().unwrap_or_default();
        let older = r["next"].as_i64().filter(|_| !page.is_empty());
        page.append(&mut out);
        out = page;
        match older {
            Some(before) => ask = json!({"type": "history", "before": before}),
            None => return Ok(out),
        }
    }
}

/// The chat's stored history rows.
async fn history(rig: &Rig) -> Result<Vec<Value>> {
    history_of(rig, CHAT).await
}

/// The rows of `rows` that say a reply was stopped.
fn stops(rows: &[Value]) -> Vec<&Value> {
    rows.iter().filter(|x| x["kind"] == "stopped").collect()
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
    // scrolled up until the message is in view: a redraw can cut one scroll short
    let (dialog, first) = (chat.part("dialog")?, chat.part("rewind")?);
    let in_view = || async {
        let there = dialog.rect().await?.zip(first.rect().await?).is_some_and(|(d, b)| b.y >= d.y);
        if !there {
            chat.scroll(-4000.0).await?;
        }
        Ok(there)
    };
    ui.expect("the first message in view", 10.0, in_view).await?;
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

/// How many rows the one line stands for, once the transcript is the first message alone and the line
/// stands for more rows than `than`; `None` when that does not come.
async fn back_at_first(ui: &Ui<'_>, than: usize) -> Result<Option<usize>> {
    let chat = ui.chat_of(CHAT);
    let there = ui
        .until(30.0, || async { Ok(chat.sequence().await? == [("user".to_string(), ASKED[0].to_string())] && aside_count(ui).await?.is_some_and(|n| n > than)) })
        .await?;
    Ok(if there { aside_count(ui).await? } else { None })
}

/// The number of rows the closed line says it stands for; `None` while there is no such line.
async fn aside_count(ui: &Ui<'_>) -> Result<Option<usize>> {
    let line = ui.chat_of(CHAT).part("aside-line")?;
    if !line.present().await? {
        return Ok(None);
    }
    Ok(line.text().await?.and_then(|t| t.strip_suffix(" rows set aside · show")?.parse().ok()))
}

/// The transcript is the first message, `question` and its reply.
async fn went_on(ui: &Ui<'_>, question: &str) -> Result<bool> {
    let want = [("user", ASKED[0].to_string()), ("user", question.to_string()), ("assistant", reply_to(question))];
    let chat = ui.chat_of(CHAT);
    ui.until(30.0, || async {
        let seq = chat.sequence().await?;
        Ok(seq.len() == want.len() && seq.iter().zip(&want).all(|((role, text), (r, t))| role == r && text.trim() == t))
    })
    .await
}

/// The messages of the first request after the stub's first `since` passes whose newest message says
/// `question`: the lead's own requests reach the same stub.
fn request_for(stub: &Mock, since: usize, question: &str) -> Vec<Value> {
    (since..stub.passes().len()).map(|i| messages(stub, i)).find(|m| m.last().is_some_and(|x| text_of(x).contains(question))).unwrap_or_default()
}

/// `question` sent and answered, the reply drawn and stored (the page draws it as it comes, its row
/// is written at its end): the stub's passes then.
async fn ask(rig: &Rig, ui: &Ui<'_>, stub: &Mock, question: &str) -> Result<usize> {
    let chat = ui.chat_of(CHAT);
    let before = stub.passes().len();
    let want = reply_to(question);
    let replies = |rows: Vec<Value>| rows.iter().filter(|x| x["head"].as_str().is_some_and(|h| h.contains(&want))).count();
    let had = replies(history(rig).await?);
    chat.say(question).await?;
    chat.rows_until(30.0, |g| g["agent"].as_array().is_some_and(|a| a.iter().any(|m| m.as_str().is_some_and(|t| t.contains(&want))))).await?;
    stub.until(|s| s.passes().len() > before, Duration::from_secs(30)).await;
    ui.expect("the reply is stored", 30.0, || async { Ok(replies(history(rig).await?) > had) }).await?;
    Ok(stub.passes().len())
}

/// Where `after` first leaves `first`: the message's place and both its forms.
fn leaves(first: &[Value], after: &[Value]) -> Value {
    let at = (0..first.len().max(after.len())).find(|i| first.get(*i) != after.get(*i));
    json!({"of": [first.len(), after.len()], "at": at, "before": at.and_then(|i| first.get(i)), "after": at.map(|i| &after[i.min(after.len())..])})
}

/// The request `after` begins with `first`'s messages byte for byte, then holds one message more
/// (the fold after a rewind; the answer to `first` when the chat just goes on) and one that says
/// `question`; none of `gone` is in it.
fn goes_on(first: &[Value], after: &[Value], question: &str, gone: &[String]) -> bool {
    let n = first.len();
    let same = n > 0 && after.len() == n + 2 && first.iter().zip(after.iter()).all(|(a, b)| serde_json::to_vec(a).ok() == serde_json::to_vec(b).ok());
    let texts = after.iter().map(text_of).collect::<Vec<_>>().join("\n");
    same && after.last().is_some_and(|m| text_of(m).contains(question)) && gone.iter().all(|g| !texts.contains(g))
}

/// What the case holds of the chat when its first page is closed: the restart is measured against it.
struct Before {
    /// The messages of the case's first request.
    first: Vec<Value>,
    /// The messages of the last request.
    last: Vec<Value>,
    /// The texts set aside.
    gone: Vec<String>,
    /// The rows the one line stands for.
    aside: usize,
    /// The folds of the rewinds.
    folds: Vec<i64>,
    /// The ids of the stored rows.
    rows: Vec<Value>,
}

fn ids(rows: &[Value]) -> Vec<Value> {
    rows.iter().map(|x| x["id"].clone()).collect()
}

async fn drive(rig: &Rig, stub: &Mock, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<Before> {
    let ui = Ui::new(pg);
    let chat = ui.chat_of(CHAT);
    ui.expect("the chat drew", 30.0, || async { chat.drawn().await }).await?;
    // the passes the group's stub served before this case: the first request is the one after them
    let base = stub.passes().len();
    ask(rig, &ui, stub, ASKED[0]).await?;
    ask(rig, &ui, stub, ASKED[1]).await?;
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
    let n = ask(rig, &ui, stub, ASKED[2]).await?;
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
    let n = ask(rig, &ui, stub, ASKED[3]).await?;
    let next = messages(stub, n - 1);
    let mut gone2 = gone.clone();
    gone2.extend([ASKED[2].to_string(), reply_to(ASKED[2])]);
    info.insert("second".into(), json!({"folds": made, "line_rows": before_second, "request": next.iter().map(text_of).collect::<Vec<_>>()}));
    r.set("E349: f) a second rewind takes the first one's fold whole: one line, and the next request holds nothing of the exchange between them", short && made.len() == 2 && before_second > after_first && goes_on(&first, &next, ASKED[3], &gone2));

    // g) while a reply streams: stopped first
    let before = stops(&history(rig).await?).len();
    let served = stub.passes().len();
    chat.say(HELD).await?;
    let held = stub.until(|s| s.passes().len() > served, Duration::from_secs(30)).await;
    let live = held && ui.until(30.0, || async { Ok(["thinking", "streaming"].contains(&chat.phase().await?.0.as_str()) && chat.part("stop")?.shown().await?) }).await?;
    back_to_first(&ui).await?;
    let stopped = ui.until(30.0, || async { Ok(stops(&history(rig).await?).len() > before && rewinds(rig).await?.len() == 3) }).await?;
    let line = chat.part("aside-line")?.text().await?;
    let n = ask(rig, &ui, stub, ASKED[5]).await?;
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

    // k) another agent takes the chat back while a reply streams, with `stop` and `context_fold`
    let was = back_at_first(&ui, 0).await?.unwrap_or_default();
    let made = rewinds(rig).await?;
    // the view ends with the last rewind's fold: the first row after the first message
    let from = made.last().copied().ok_or("the case's rewinds left no fold")?;
    let before = stops(&history(rig).await?).len();
    let served = stub.passes().len();
    chat.say(HELD).await?;
    let held = stub.until(|s| s.passes().len() > served, Duration::from_secs(30)).await;
    let live = held && ui.until(30.0, || async { Ok(["thinking", "streaming"].contains(&chat.phase().await?.0.as_str()) && chat.part("stop")?.shown().await?) }).await?;
    let told = rig.cell_call(LEAD, json!({"type": "send", "client_id": "cli", "text": format!("{TAKE_BACK}{from}")})).await?;
    // its three passes: the stop, the fold, its last word
    let led = stub.until(|s| s.passes().len() >= served + 4, Duration::from_secs(30)).await;
    let count = back_at_first(&ui, was).await?;
    let folds = rewinds(rig).await?;
    let rows = history(rig).await?;
    let by_lead = stops(&rows).len() == before + 1 && stops(&rows).last().is_some_and(|x| x["head"].as_str().is_some_and(|h| h.contains(&format!("stopped by {LEAD}"))));
    let answers = history_of(rig, LEAD).await?;
    let answered = |verb: &str, says: &str| answers.iter().any(|x| x["head"].as_str().is_some_and(|h| h.contains(&format!("{CHAT} {verb}")) && h.contains(says)));
    let called = answered(HELD_VERBS[0], r#""stopped":true"#) && answered(HELD_VERBS[1], r#""folded":"#);
    let since = stub.passes().len();
    ask(rig, &ui, stub, ASKED[6]).await?;
    let next = request_for(stub, since, ASKED[6]);
    let mut gone4 = gone3.clone();
    gone4.extend([ASKED[5].to_string(), reply_to(ASKED[5]), ASKS.to_string(), QUESTION.to_string()]);
    let on = went_on(&ui, ASKED[6]).await?;
    info.insert(
        "by_an_agent".into(),
        json!({"told": told, "live": live, "led": led, "line_rows": [was, count], "folds": folds, "stopped_by_lead": by_lead,
            "lead": answers.iter().map(|x| x["head"].clone()).collect::<Vec<_>>(), "request": next.iter().map(text_of).collect::<Vec<_>>(), "sequence": chat.sequence().await?}),
    );
    r.set("E349: k) another agent calls `stop`, then `context_fold`, while a reply streams: the reply is stopped in its name, and the page draws the shorter conversation with no press", told.get("error").is_none() && live && led && called && by_lead && count.is_some() && folds.len() == made.len() + 1);
    r.set("E349: k) after the agent's rewind the next request begins with the first one byte for byte, then the fold and the new message; nothing set aside is in it", goes_on(&first, &next, ASKED[6], &gone4) && on);
    Ok(Before { first, last: next, gone: gone4, aside: count.unwrap_or_default(), folds, rows: ids(&history(rig).await?) })
}

/// The new page after the kernel's restart (l, m, n).
async fn after_restart(rig: &Rig, stub: &Mock, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>, was: &Before) -> Result<()> {
    let ui = Ui::new(pg);
    let chat = ui.chat_of(CHAT);
    ui.expect("the chat drew after the restart", 30.0, || async { chat.drawn().await }).await?;

    // l) what was set aside stays set aside
    let same = went_on(&ui, ASKED[6]).await?;
    let (count, folds, rows) = (aside_count(&ui).await?, rewinds(rig).await?, ids(&history(rig).await?));
    info.insert("restarted".into(), json!({"sequence": chat.sequence().await?, "line_rows": [was.aside, count], "folds": [was.folds, folds], "rows": [was.rows.len(), rows.len()]}));
    r.set("E349: l) after a kernel restart the rows set aside stay so: the same transcript, line, folds and stored rows", same && was.aside > 0 && count == Some(was.aside) && folds == was.folds && rows == was.rows);

    // m) the chat goes on from there
    let since = stub.passes().len();
    ask(rig, &ui, stub, ASKED[7]).await?;
    let next = request_for(stub, since, ASKED[7]);
    info.insert("restarted_request".into(), json!(next.iter().map(text_of).collect::<Vec<_>>()));
    // the note stands between the answer and the new message; without it the request goes on as any other
    let noted = next.iter().filter(|m| text_of(m).starts_with(RECALL_NOTE)).count() == 1 && next.len() > 2 && text_of(&next[next.len() - 2]).starts_with(RECALL_NOTE);
    let rest: Vec<Value> = next.iter().filter(|m| !text_of(m).starts_with(RECALL_NOTE)).cloned().collect();
    let on = noted && goes_on(&was.last, &rest, ASKED[7], &was.gone) && next.iter().all(|m| was.gone.iter().all(|g| !text_of(m).contains(g))) && rest.iter().any(|m| text_of(m).contains(&reply_to(ASKED[6])));
    if !on {
        println!("  E349: m) the request leaves the one before at {}", leaves(&was.last, &next));
    }
    r.set("E349: m) after the restart the next request is the last one before it byte for byte, its answer, the recall's note and the new message; nothing set aside is in it", on);

    // n) the way back: the line shows its rows and hides them, and the control goes back once more
    // the conversation is longer than the view now, and the line stands near its start
    chat.scroll(-5000.0).await?;
    let line = chat.part("aside-line")?;
    ui.expect("the line in view", 10.0, || async { Ok(line.rect().await?.is_some_and(|b| b.y > 0.0)) }).await?;
    line.click().await?;
    let aside = chat.part("aside-rows")?;
    let open = ui.until(15.0, || async { Ok(aside.shown().await? && chat.aside_texts().await?.iter().any(|t| t.as_str().is_some_and(|t| t.contains(HELD)))) }).await?;
    line.click().await?;
    let hidden = ui.until(10.0, || async { Ok(!aside.shown().await?) }).await?;
    back_to_first(&ui).await?;
    let more = back_at_first(&ui, was.aside).await?;
    let folds = rewinds(rig).await?;
    let since = stub.passes().len();
    ask(rig, &ui, stub, ASKED[8]).await?;
    let next = request_for(stub, since, ASKED[8]);
    let mut gone = was.gone.clone();
    gone.extend([ASKED[6].to_string(), reply_to(ASKED[6]), ASKED[7].to_string(), reply_to(ASKED[7])]);
    info.insert("restarted_back".into(), json!({"open": open, "hidden": hidden, "line_rows": more, "folds": folds, "request": next.iter().map(text_of).collect::<Vec<_>>()}));
    r.set("E349: n) after the restart the line shows its rows and hides them, and the way back takes the conversation to the first message once more", open && hidden && more.is_some() && folds.len() == was.folds.len() + 1 && goes_on(&was.first, &next, ASKED[8], &gone));
    Ok(())
}

/// One page of the case closed with its storage cleared; its errors.
async fn close(rig: &mut Rig, page: &mut Option<RigPage>) -> Result<Vec<String>> {
    let Some(rp) = page.take() else {
        return Ok(Vec::new());
    };
    let errs = page_errors(&rp.logs());
    reset::clear_page(rig, rp).await?;
    Ok(errs)
}

/// THE CASE: its page, a) to k) on it, the page closed with its storage cleared; the kernel
/// restarted on the same project; l) to n) on a new page, closed the same way. The restart is what
/// the case measures, no reset: the group's launch goes on in the new process.
///
/// # Errors
/// A page could not be opened or driven, or the host did not come back.
pub async fn case(w: &mut super::World) -> Result<()> {
    let super::World { rig, stub, page, r, info, .. } = w;
    let rp = page.insert(rig.page(1400, 900, &[]).await?);
    let res = drive(rig, stub, rp, r, info).await;
    let mut errs = close(rig, page).await?;
    let before = res?;
    rig.stop().await;
    rig.start().await?;
    let rp = page.insert(rig.page(1400, 900, &[]).await?);
    let res = after_restart(rig, stub, rp, r, info, &before).await;
    errs.extend(close(rig, page).await?);
    res?;
    r.set("E349: h) no page error", errs.is_empty());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(texts: &[&str]) -> String {
        responder(&json!({"messages": texts.iter().map(|t| json!({"role": "user", "content": t})).collect::<Vec<_>>()})).0
    }

    #[test]
    fn the_lead_stops_the_chat_then_folds_from_the_row_it_was_given() {
        let asked = format!("{TAKE_BACK}412");
        let stop: Value = serde_json::from_str(&said(&[&asked])).unwrap();
        assert_eq!(stop["arguments"], json!({"type": "stop", "routing": {"target_id": CHAT}}));
        let stopped = format!("[reply to 7 · {CHAT} stop · ↑6]\n{{\"stopped\":true}}");
        let fold: Value = serde_json::from_str(&said(&[&asked, "calls", &stopped])).unwrap();
        assert_eq!(fold["arguments"], json!({"type": "context_fold", "from": 412, "summary": TAKEN_BACK, "routing": {"target_id": CHAT}}));
        let folded = format!("[reply to 9 · {CHAT} context_fold · ↑8]\n{{\"folded\":413}}");
        assert_eq!(said(&[&asked, "calls", &stopped, "calls", &folded]), "the chat is back");
    }

    #[test]
    fn a_request_goes_on_only_from_the_same_bytes_with_nothing_set_aside() {
        let m = |t: &str| json!({"role": "user", "content": t});
        let first = [m("system"), m("alpha")];
        let gone = ["bravo".to_string()];
        assert!(goes_on(&first, &[m("system"), m("alpha"), m("fold"), m("hotel")], "hotel", &gone));
        assert!(!goes_on(&first, &[m("system"), m("alpha "), m("fold"), m("hotel")], "hotel", &gone));
        assert!(!goes_on(&first, &[m("system"), m("alpha"), m("fold, bravo"), m("hotel")], "hotel", &gone));
        assert!(!goes_on(&first, &[m("system"), m("alpha"), m("hotel")], "hotel", &gone));
    }
}
