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
//! f) two more chats, one in our `xml` form, one of a model family with a form of its own
//!    (#1313): the person's message is answered in words and a raw call in the chat's form; once
//!    the pass settles the bubble shows the words alone, with no reload (#951); two calls in that
//!    form are ONE row `2 tool calls`, as in a);
//! j) in the `xml` chat of f), an answer with a call that runs and two the chat refuses: once the
//!    reply of the one and the report of the others are answered, the view waits for no call (#1358); that
//!    report is one closed line, opened and closed by a press (#1452).
//!
//! Then the view's history controls (#923, one wiring check each), read back from the chat's history:
//! g) Earlier: messages from outside fill the history past the rows the view keeps; the control
//!    offers the rows past them, as many as the history holds, and a press draws the first message again;
//!    the view nobody scrolled is still at its end then;
//! h) Down: the view scrolled up by the wheel offers it; a press brings the last message back, in a glide (#1518);
//!    a small scroll up while a pass streams holds through the pass's head changes and new text (#1289);
//! i) Clear: the history stores a clear row.
//!
//! The model is the parity chat stub: the newest message that came to the chat picks the pass.
//!
//! Runs as a case of E157's group (#925): the group's host (`probe.rs` beside this file)
//! seeds both chats at its one launch and calls [`case`]; each check is named `E157: <its name>`.

use fantastic_e2e::ai::forms::Form;
use fantastic_e2e::browser::canvas::CANVAS;
use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::{chat_cells, Rig};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::lines::{create_any, ROOT};
use fantastic_e2e::mocks::{newest_message, Mock, Plan};
use fantastic_e2e::ui::chat::Chat;
use fantastic_e2e::ui::Ui;
use fantastic_e2e::value::truthy;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

const LIST: &str =
    r#"{"name":"send","arguments":{"routing":{"target_id":"chat_e157"},"type":"inquiries"}}"#;
/// The question to the person: the chat's own `inquiry`, sent to itself (#1260).
const ASK: &str = r#"{"name":"send","arguments":{"routing":{"target_id":"chat_e157"},"type":"inquiry","text":"Which colour?","kind":"single","options":["red","blue"]}}"#;
/// The message sent to the chat from outside the page, and how long the stub holds its answer.
const OUTSIDE: &str = "a note from outside the page";
const HOLD: f64 = 6.0;
/// The pass read while scrolled up a little (#1289): its first line streams, the rest comes `READ_HOLD` s later.
const READ_ON: &str = "keep writing while I read";
const READ_FIRST: &str = "Writing the first line.";
const READ_REST: &str = "And the rest of it.";
const READ_HOLD: f64 = 6.0;
/// The answer of j): one call that runs, then two in another form than the chat's, which are refused.
const REFUSED: &str = "write two calls the wrong way";
/// The chats of f): each with its form and the model its provider names.
const FORMED: [(&str, &str, &str); 2] = [
    ("chat_e157x", "xml", "stub-xml"),
    ("chat_e157n", "qwen35", "qwen3.5-mock"),
];
/// Where on the canvas the chats of f) place the agent each makes: below the chats, over none.
const PLACE: [(&str, i64); 4] = [("x", 310), ("y", 760), ("w", 333), ("h", 122)];
/// The form the asked model writes.
fn form_of(req: &Value) -> Form {
    FORMED
        .iter()
        .find(|(_, _, model)| req["model"] == *model)
        .map_or(Form::of("json"), |(_, form, _)| Form::of(form))
}
/// An answer of `words`, then a raw call in `form` (one the chat may make).
fn settled(form: Form, words: &str) -> String {
    format!("{words}\n{}", settle_call(form))
}

/// The call [`settled`] writes after its words.
fn settle_call(form: Form) -> String {
    form.send(MAIN, &json!({"type": "inquiries"}))
}

/// What the model says to the answer of its question.
const ANSWERED: &str = "Red it is.";
/// What it says to the replies of its calls.
const BACK: &str = "Both calls are back.";

/// The newest message that came to the chat. What came during a pass is followed by the harness's
/// own notice of it, the last message of the request.
fn asked(req: &Value) -> String {
    let mut all = req["messages"].as_array().cloned().unwrap_or_default();
    let is_notice = |m: &Value| {
        let text = m["content"].as_str().unwrap_or("");
        text.starts_with('[') && text.contains("message(s) arrived while you were working")
    };
    while all.last().is_some_and(is_notice) {
        all.pop();
    }
    newest_message(&json!({ "messages": all }))
}

/// The scripted model: the newest message that came picks the pass.
fn responder(req: &Value) -> (String, Plan) {
    let last = asked(req);
    let form = form_of(req);
    let first_line = last.split('\n').next().unwrap_or("");
    if last.starts_with("[reply to") && first_line.contains("inquiry") {
        return ("Thanks, noted.".to_string(), Plan::default());
    }
    if last.starts_with("[reply to") {
        return (BACK.to_string(), Plan::default());
    }
    // the person's answer to the card: a message with the question's `re`
    if first_line.starts_with("[from") && first_line.contains("· re ") {
        return (format!("{ANSWERED}"), Plan::default());
    }
    if last.contains("hello") {
        return (
            format!("Listing with `ls` now.\n{LIST}\n{LIST}"),
            Plan::default(),
        );
    }
    if last.contains("ask me") {
        return (ASK.to_string(), Plan::default());
    }
    if last.contains(OUTSIDE) {
        return ("Outside answered.".to_string(), Plan::stalled(HOLD));
    }
    if last.contains(READ_ON) {
        return (
            format!("{READ_FIRST}\n{READ_REST}"),
            Plan::stalled_mid(READ_HOLD),
        );
    }
    if last.contains(REFUSED) {
        let foreign = Form::of("qwen3").send(MAIN, &json!({"type": "inquiries"}));
        let list = form.send(MAIN, &json!({"type": "inquiries"}));
        return (format!("{list}\n{foreign}\n{foreign}"), Plan::default());
    }
    if last.contains("settle first") {
        return (settled(form, "Warmed up."), Plan::default());
    }
    if last.contains("settle now") {
        return (settled(form, "All set."), Plan::default());
    }
    if last.contains("place one") {
        let make = json!({"type": "create_agent", "handler_module": "file_bridge.tools", "parent_id": CANVAS, "id": format!("made_{}", form.id), "meta": PLACE.map(|(k, n)| (k.to_string(), json!(n))).into_iter().collect::<Map<_, _>>()});
        return (form.send(ROOT, &make), Plan::default());
    }
    if last.contains("list twice") {
        let list = form.send(MAIN, &json!({"type": "inquiries"}));
        return (format!("Listing now.\n{list}\n{list}"), Plan::default());
    }
    ("ok".to_string(), Plan::default())
}

fn strings(v: &Value) -> Vec<&str> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

fn len_of(v: &Value) -> usize {
    v.as_array().map_or(0, Vec::len)
}

/// The chat's rows once `pred` holds of them (they must have drawn), read at each change of the page for `secs`.
async fn until(pg: &Page, pred: impl Fn(&Value) -> bool, secs: f64) -> Result<Value> {
    let got = std::sync::Mutex::new(json!({}));
    pg.until_fn(secs, || async {
        let now = Ui::new(pg).chat_of(MAIN).rows().await?;
        let hit = truthy(&now) && pred(&now);
        *got.lock().expect("lock") = now;
        Ok(hit)
    })
    .await?;
    let got = got.into_inner().expect("lock");
    Ok(got)
}

/// The chat of a) to e), and of g) to i).
const MAIN: &str = "chat_e157";
/// The newest history rows the view keeps (`chat_renderer.js`, `historyTail`): the rest is what Earlier loads.
const KEEP: i64 = 300;
/// The chats of this case: shown while it runs, every other chat of the group hidden.
pub const CHATS: &[&str] = &[MAIN, FORMED[0].0, FORMED[1].0];

/// The chats as records, each with its provider (the stub) beneath it, placed at their
/// cells; each frame draws the chat bundle's renderer. Seeded at the group's launch.
pub fn seeds(stub: &Mock) -> (Vec<Value>, Vec<(String, Value)>) {
    let plug = json!({"handler_module": "vllm_backend.tools", "endpoint": stub.url(), "model": "stub",
        "context_window": 32768, "max_tokens": 4096, "kv_slots": 4, "kv_overflow": "evict"});
    let (mut cells, mut agents) = chat_cells(
        &plug,
        &[
            (MAIN, [300, 200, 440, 520]),
            (FORMED[0].0, [760, 200, 400, 520]),
            (FORMED[1].0, [1180, 200, 400, 520]),
        ],
    );
    for (i, (_, form, model)) in FORMED.iter().enumerate() {
        agents[i + 1].1["model"] = json!(model);
        cells[i + 1]["model"] = json!(model);
        if let Some(form) = Form::of(form).call_form() {
            cells[i + 1]["call_form"] = json!(form);
        }
        // it makes an agent on the canvas
        cells[i + 1]["can"][CANVAS] = create_any();
    }
    (cells, agents)
}

async fn open_chat(pg: &Page) -> Result<()> {
    if !Ui::new(pg).chat_of(MAIN).wait_drawn(30.0).await? {
        return Err("the chat view never drew".into());
    }
    Ok(())
}

/// e) a message from outside the page: drawn when stored, before the held answer; then
/// once, above the answer.
async fn outside(
    rig: &Rig,
    stub: &Mock,
    pg: &Page,
    r: &mut Checks,
    info: &mut Map<String, Value>,
) -> Result<()> {
    let before = stub.posts();
    let sent = rig
        .cell_call(
            MAIN,
            json!({"type": "send", "text": OUTSIDE, "client_id": "outside"}),
        )
        .await?;
    info.insert("outside_sent".into(), sent);
    until(
        pg,
        |g| strings(&g["user"]).iter().any(|m| m.contains(OUTSIDE)),
        HOLD - 2.0,
    )
    .await?;
    // the stub holds the pass's answer from its arrival: the view is read once it has arrived
    let held = stub
        .until(|m| m.posts() > before, std::time::Duration::from_secs(3))
        .await;
    let got = Ui::new(pg).chat_of(MAIN).rows().await?;
    info.insert(
        "outside_early".into(),
        json!({"held": held, "user": got["user"], "agent": got["agent"]}),
    );
    r.set(
        "E157: 8 a message from outside shows before its answer",
        held && strings(&got["user"]).iter().any(|m| m.contains(OUTSIDE))
            && !strings(&got["agent"])
                .iter()
                .any(|m| m.contains("Outside answered")),
    );
    until(
        pg,
        |g| {
            strings(&g["agent"])
                .iter()
                .any(|m| m.contains("Outside answered"))
        },
        20.0,
    )
    .await?;
    // the bubbles in the order the dialog draws them: the person's note once, above the answer
    let seq = Ui::new(pg).chat_of(MAIN).sequence().await?;
    let mine: Vec<usize> = seq
        .iter()
        .enumerate()
        .filter(|(_, (role, text))| role == "user" && text.contains(OUTSIDE))
        .map(|(i, _)| i)
        .collect();
    let answer_at = seq
        .iter()
        .position(|(role, text)| role == "assistant" && text.contains("Outside answered"));
    let order = json!({"n": mine.len(), "at": mine.first().map_or(-1, |i| *i as i64), "answer": answer_at.map_or(-1, |i| i as i64)});
    info.insert("outside_after".into(), order.clone());
    r.set(
        "E157: 9 after its answer it shows once, above the answer",
        order["n"] == 1
            && order["at"].as_i64().unwrap_or(-1) >= 0
            && order["at"].as_i64() < order["answer"].as_i64(),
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
        let seen = chat
            .recorded()
            .await?
            .iter()
            .any(|t| t.trim().starts_with(&head));
        let (phase, reason) = chat.phase().await?;
        Ok(seen && phase == "idle" && reason == "ok")
    })
    .await
}

/// f) a chat writing calls in a form of its own: once a pass settles, its bubble is the
/// answer's words, the raw call gone, with no reload. Two passes: the first of a fresh
/// view is drawn again anyway (its view still owes a redraw from its boot); the second
/// is the case. Then two calls of one answer are one row.
async fn in_its_form(
    rig: &Rig,
    pg: &Page,
    r: &mut Checks,
    info: &mut Map<String, Value>,
    (id, form, _): (&str, &str, &str),
) -> Result<()> {
    let chat = Ui::new(pg).chat_of(id);
    if !chat.wait_drawn(30.0).await? {
        return Err(format!("the {form} chat view never drew").into());
    }
    let f = Form::of(form);
    // the last line of the answers' call in this form: no settled bubble may hold it
    let call = settle_call(f);
    let closer = call.lines().last().unwrap_or(&call).to_string();
    // what the bubbles show live, kept as they change: the raw call is seen streaming
    chat.record_agent_text(&closer).await?;
    chat.say("please settle first").await?;
    let first = streamed_and_ended(pg, id, &settled(f, "Warmed up."), 25.0).await?;
    // the answer's call came back in a pass of its own: a message sent before it would share that pass
    let backs = |g: &Value| {
        strings(&g["agent"])
            .iter()
            .filter(|m| m.trim() == BACK)
            .count()
    };
    chat.rows_until(25.0, |g| backs(g) >= 1).await?;
    chat.say("please settle now").await?;
    let ended = streamed_and_ended(pg, id, &settled(f, "All set."), 25.0).await?;
    chat.rows_until(25.0, |g| backs(g) >= 2).await?;
    let raw = |g: &Value| strings(&g["agent"]).iter().any(|m| m.contains(&closer));
    let words = |g: &Value| {
        let agent = strings(&g["agent"]);
        agent.iter().any(|m| m.trim() == "Warmed up.")
            && agent.iter().any(|m| m.trim() == "All set.")
            && !raw(g)
    };
    let got = chat.rows_until(10.0, words).await?;
    let live = json!(chat.recorded().await?);
    let hist = rig.cell_call(id, json!({"type": "history"})).await?;
    let rows: Vec<Value> = hist["rows"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|x| json!([x["id"], x["role"], x["kind"], x["head"]]))
        .collect();
    r.set(
        &format!("E157: 10 a settled {form} answer shows its words, no raw call, with no reload"),
        first
            && ended
            && strings(&got["user"])
                .iter()
                .any(|m| m.contains("please settle now"))
            && words(&got),
    );
    chat.say("please list twice").await?;
    let listed = |g: &Value| {
        let agent = strings(&g["agent"]);
        // the two settled answers made a call each: a row each, then the row of this answer
        let last = &g["tools"][2];
        last["n"] == "2 tool calls"
            && last["calls"] == 2
            && len_of(&g["tools"]) == 3
            && agent.iter().any(|m| m.trim() == "Listing now.")
            && agent.iter().filter(|m| m.trim() == BACK).count() >= 3
            && !raw(g)
    };
    let calls = chat.rows_until(25.0, listed).await?;
    r.set(
        &format!("E157: 10b two calls in {form} are ONE row, 2 tool calls"),
        listed(&calls),
    );
    // a call whose place is numbers
    chat.say("please place one").await?;
    let made = format!("made_{form}");
    let at = std::sync::Mutex::new(Value::Null);
    let placed = pg
        .until_fn(20.0, || async {
            let state = rig.canvas_state(CANVAS).await?;
            let place = state["cells"]
                .as_array()
                .and_then(|a| a.iter().find(|c| c["id"] == made.as_str()))
                .map_or(Value::Null, |c| c["place"].clone());
            let there = PLACE
                .iter()
                .all(|(k, n)| place[*k].as_f64() == Some(*n as f64));
            *at.lock().expect("lock") = place;
            Ok(there)
        })
        .await?;
    r.set(
        &format!("E157: 10c an agent made in {form} stands where the call asked"),
        placed,
    );
    info.insert(
        format!("in_{form}"),
        json!({"first": first, "ended": ended, "view": got, "live_raw": live, "history": rows, "calls": calls,
               "place": at.into_inner().expect("lock")}),
    );
    Ok(())
}

/// How many rows the chat's history holds now (its `total`).
async fn total(rig: &Rig) -> Result<i64> {
    Ok(
        rig.cell_call(MAIN, json!({"type": "history"})).await?["total"]
            .as_i64()
            .unwrap_or(0),
    )
}

/// Every row the chat stores, oldest first: its id, its role and its text (a page of the history
/// holds only as many as fit).
async fn stored(rig: &Rig, id: &str) -> Result<Vec<(i64, String, String)>> {
    let got = rig.cell_call(id, json!({"type": "rows"})).await?;
    let text = |v: &Value| v.as_str().unwrap_or("").to_string();
    let rows = got["rows"].as_array().into_iter().flatten();
    Ok(rows
        .map(|m| {
            (
                m["id"].as_i64().unwrap_or(0),
                text(&m["role"]),
                text(&m["content"]),
            )
        })
        .collect())
}

/// Whether the chat `id` runs no pass now (its `status` has no current call).
async fn idle(rig: &Rig, id: &str) -> Result<bool> {
    let st = rig.cell_call(id, json!({"type": "status"})).await?;
    Ok(!st["current"].as_object().is_some_and(|c| !c.is_empty()))
}

/// j) in a chat of f), calls refused beside one that ran have no reply: once the reply of the one
/// and the report of the others are answered and the view has drawn that, it calls nothing.
async fn refused(
    rig: &Rig,
    pg: &Page,
    r: &mut Checks,
    info: &mut Map<String, Value>,
) -> Result<()> {
    let id = FORMED[0].0;
    let chat = Ui::new(pg).chat_of(id);
    chat.say(REFUSED).await?;
    let got = std::sync::Mutex::new(json!({}));
    let ended = pg
        .until_fn(45.0, || async {
            let rows = stored(rig, id).await?;
            let asked = rows.iter().rposition(|(_, _, text)| text.contains(REFUSED));
            let since = asked.map_or(&[][..], |at| &rows[at..]);
            let reply = |none: bool| {
                since.iter().any(|(_, _, text)| {
                    text.starts_with("[reply to ") && text.contains("[malformed call") == none
                })
            };
            let back = |(_, role, text): &&(i64, String, String)| {
                role == "assistant" && text.starts_with(BACK)
            };
            let drawn = chat.rows().await?;
            let drawn = strings(&drawn["agent"]);
            let now = json!({
                "reply": reply(false),
                "report": reply(true),
                "idle": idle(rig, id).await?,
                "newest": rows.last().map(|(_, role, _)| role),
                "said": rows.iter().filter(back).count(),
                "drawn": drawn.iter().filter(|m| m.contains(BACK)).count(),
            });
            let hit = now["reply"] == true
                && now["report"] == true
                && now["idle"] == true
                && now["newest"] == "assistant"
                && now["said"] == now["drawn"];
            *got.lock().expect("lock") = now;
            Ok(hit)
        })
        .await?;
    let (line, state) = (chat.part("live-status")?, chat.part("state")?);
    let quiet = pg
        .until_fn(5.0, || async {
            Ok(!line.shown().await? && state.attr("data-state").await?.as_deref() == Some("done"))
        })
        .await?;
    let mut seen = got.into_inner().expect("lock");
    let first = |(id, role, text): (i64, String, String)| {
        json!([id, role, text.chars().take(70).collect::<String>()])
    };
    seen["rows"] = stored(rig, id).await?.into_iter().map(first).collect();
    seen["view"] = json!({"line": line.text().await?, "line_shown": line.shown().await?,
        "state": state.attr("data-state").await?, "phase": chat.phase().await?});
    info.insert("refused".into(), seen);
    r.set(
        "E157: 15 calls refused beside one that ran are not waited for: the view says done",
        ended && quiet,
    );
    correction(pg, &chat, r, info).await
}

/// The correction of those calls (#1452): one closed line; a press opens its text in the warning's colours,
/// another closes it.
async fn correction(
    pg: &Page,
    chat: &Chat<'_>,
    r: &mut Checks,
    info: &mut Map<String, Value>,
) -> Result<()> {
    let line = chat.part("report-line")?;
    let says = |v: &Value| v["line"] == "2 broken callsthe other calls ran";
    // the two come one by one, and are one line once the answer after them is drawn from the store
    let one = pg
        .until_fn(10.0, || async { Ok(says(&chat.correction().await?)) })
        .await?;
    let mut seen = vec![chat.correction().await?];
    for _ in 0..2 {
        line.eval("(e) => (e.scrollIntoView({block: 'center'}), true)")
            .await?;
        line.click().await?;
        seen.push(chat.correction().await?);
    }
    let closed = |v: &Value| v["open"] == false && v["text"] == "";
    let opened = seen[1]["open"] == true
        && seen[1]["own"] == true
        && seen[1]["text"]
            .as_str()
            .is_some_and(|t| t.starts_with("[malformed call"));
    r.set(
        "E157: 16 a correction of broken calls is one closed line; a press opens its text in its own colour, another closes it (#1452)",
        one && seen.iter().all(says) && closed(&seen[0]) && opened && closed(&seen[2]),
    );
    info.insert("correction".into(), json!(seen));
    Ok(())
}

/// g) to i): Earlier, Down and Clear, each pressed and read back.
async fn history_controls(
    rig: &Rig,
    pg: &Page,
    r: &mut Checks,
    info: &mut Map<String, Value>,
) -> Result<()> {
    let ui = Ui::new(pg);
    let chat = ui.chat_of(MAIN);
    // g) more rows than the view keeps: messages from outside the page, until the history holds them
    let mut sent = 0;
    while total(rig).await? < KEEP + 20 {
        for _ in 0..20 {
            rig.cell_call(MAIN, json!({"type": "send", "text": format!("an older note {sent}"), "client_id": "outside"})).await?;
            sent += 1;
        }
    }
    // the passes they woke have ended, and the view, idle (no Stop), offers the rows past the ones it keeps
    let (earlier, stop) = (chat.part("earlier")?, chat.part("stop")?);
    let got = std::sync::Mutex::new(json!({}));
    let offered = ui
        .until(60.0, || async {
            let (n, text) = (total(rig).await?, earlier.text().await?.unwrap_or_default());
            let hit = idle(rig, MAIN).await?
                && earlier.shown().await?
                && !stop.shown().await?
                && text == format!("Earlier: {} messages", n - KEEP);
            *got.lock().expect("lock") = json!({"total": n, "control": text});
            Ok(hit)
        })
        .await?;
    // nobody scrolled: past the rows it keeps too, each new one at the end took the view along
    let end = ui.until(5.0, || async { chat.at_end().await }).await?;
    let at_end = json!({"at_end": end, "down": chat.part("down")?.shown().await?});
    r.set(
        "E157: 12c a view nobody scrolled is at its end, with more rows in the chat than it keeps",
        offered && at_end == json!({"at_end": true, "down": false}),
    );
    info.insert("unscrolled".into(), at_end);
    // what the view draws: its person bubbles (how many, the first and the last)
    let drawn = || async {
        let rows = chat.rows().await?;
        let u = strings(&rows["user"]);
        Ok::<Value, fantastic_e2e::Error>(
            json!({"users": u.len(), "first": u.first(), "last": u.last(), "control": earlier.text().await?, "shown": earlier.shown().await?}),
        )
    };
    let at_offer = drawn().await?;
    // the history read page by page as the view reads it (newest first, then `before` the oldest
    // id read): how many rows the pages give, how many distinct, against the total it says
    let (mut ids, mut before, mut said) = (Vec::<i64>::new(), Value::Null, 0);
    for _ in 0..50 {
        let mut ask = json!({"type": "history"});
        if before.is_i64() {
            ask["before"] = before.clone();
        }
        let page = rig.cell_call(MAIN, ask).await?;
        if !before.is_i64() {
            said = page["total"].as_i64().unwrap_or(0);
        }
        ids.extend(
            page["rows"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| x["id"].as_i64()),
        );
        before = page["next"].clone();
        if !before.is_i64() {
            break;
        }
    }
    let distinct = ids.iter().collect::<std::collections::HashSet<_>>().len();
    info.insert(
        "history_pages".into(),
        json!({"total": said, "rows": ids.len(), "distinct": distinct}),
    );
    // the ids go back along the sent order, and the pages give every row once all the same (#1277)
    let every_row_once = said > 0 && ids.len() as i64 == said && distinct as i64 == said;
    let first_hidden = !strings(&chat.rows().await?["user"])
        .iter()
        .any(|m| m.contains("hello there"));
    let (mut drew_first, mut none_left) = (false, false);
    let mut after = json!(null);
    if offered {
        // the control heads the dialog: the wheel scrolls up to it first, as a person does
        let dialog = chat.part("dialog")?;
        chat.scroll(-100_000.0).await?;
        ui.until(10.0, || async {
            Ok(match (dialog.rect().await?, earlier.rect().await?) {
                (Some(d), Some(e)) => e.y >= d.y && e.y + e.h <= d.y + d.h,
                _ => false,
            })
        })
        .await?;
        earlier.click().await?;
        drew_first = ui
            .until(30.0, || async {
                Ok(strings(&chat.rows().await?["user"])
                    .iter()
                    .any(|m| m.contains("hello there")))
            })
            .await?;
        none_left = drew_first
            && ui
                .until(5.0, || async { Ok(!earlier.shown().await?) })
                .await?;
        after = drawn().await?;
    }
    info.insert("earlier".into(), json!({"sent": sent, "offered": got.into_inner().expect("lock"), "drawn": at_offer, "first_hidden": first_hidden, "drew_first": drew_first, "none_left": none_left, "after_press": after, "total_after": total(rig).await?}));
    r.set(
        "E157: 12 Earlier offers the rows the history holds past the newest 300, and a press draws the first message again",
        offered && first_hidden && drew_first,
    );
    r.set(
        "E157: 12b the history's pages give every row once, so no Earlier is left after the press (#1277)",
        every_row_once && none_left,
    );
    // h) scrolled up by the wheel, the view offers Down; a press brings the last message back. At the top
    // already (12), it is not turned again: a Mac bounces there, and the bounce pulls the view off the end
    let down = chat.part("down")?;
    if chat.at_end().await? {
        chat.scroll(-3000.0).await?;
    }
    let up = ui.until(10.0, || async { down.shown().await }).await?;
    let left_end = !chat.at_end().await?;
    let mut back = false;
    // a second of frames: with the reader's hand still on the wheel the view goes to its end at once, not in a glide
    pg.frames(60).await?;
    chat.watch_way().await?;
    if up {
        down.click().await?;
        back = ui
            .until(10.0, || async {
                Ok(chat.at_end().await? && !down.shown().await?)
            })
            .await?;
        // the end counts as reached within two px: the glide's last steps are painted too
        pg.frames(10).await?;
    }
    let way = chat.way().await?;
    info.insert(
        "down".into(),
        json!({"offered": up, "left_end": left_end, "back": back, "way": way}),
    );
    r.set(
        "E157: 13 Down, offered once the view is scrolled up, brings the last message back",
        up && left_end && back,
    );
    // the way back is a glide: several painted places, each nearer to the end
    let last = way.iter().rev().take_while(|d| **d < 1500).count();
    let near = &way[way.len() - last..];
    r.set(
        "E157: 13a the view glides to its end: it is painted on the way, each time nearer (#1518)",
        near.len() > 4 && near.windows(2).all(|w| w[1] < w[0]) && near.last() == Some(&0),
    );
    // #1289: a small scroll up while a pass streams holds: neither the pass's head changes nor the
    // text it adds below pull the view back to the end; Down then returns
    chat.say(READ_ON).await?;
    let streaming = chat
        .rows_until(30.0, |g| {
            strings(&g["agent"]).iter().any(|m| m.contains(READ_FIRST))
        })
        .await?;
    let mid = strings(&streaming["agent"])
        .iter()
        .any(|m| m.contains(READ_FIRST))
        && ui.until(10.0, || async { chat.at_end().await }).await?;
    chat.watch_way().await?;
    chat.scroll(-30.0).await?;
    let left = ui
        .until(5.0, || async {
            Ok(!chat.at_end().await? && down.shown().await?)
        })
        .await?;
    let small = chat.way().await?;
    let ended = chat
        .rows_until(30.0, |g| {
            strings(&g["agent"]).iter().any(|m| m.contains(READ_REST))
        })
        .await?;
    let rest = strings(&ended["agent"])
        .iter()
        .any(|m| m.contains(READ_REST));
    let settled = rest
        && ui.until(30.0, || async { idle(rig, MAIN).await }).await?
        && chat.wait_quiet(10.0, 1.5).await?;
    let stayed = settled && !chat.at_end().await? && down.shown().await?;
    let mut returned = false;
    if stayed {
        down.click().await?;
        returned = ui
            .until(10.0, || async {
                Ok(chat.at_end().await? && !down.shown().await?)
            })
            .await?;
    }
    info.insert("small_scroll".into(), json!({"mid": mid, "left": left, "way": small, "rest": rest, "settled": settled, "stayed": stayed, "returned": returned}));
    r.set(
        "E157: 13b a small scroll up while a pass streams holds through its head changes and new text; Down returns (#1289)",
        mid && left && stayed && returned,
    );
    // i) Clear: a new thread, the history's clear row
    chat.part("clear")?.click().await?;
    let cleared = ui
        .until(30.0, || async {
            let h = rig.cell_call(MAIN, json!({"type": "history"})).await?;
            Ok(h["rows"]
                .as_array()
                .is_some_and(|a| a.iter().any(|x| x["kind"] == "clear")))
        })
        .await?;
    r.set(
        "E157: 14 Clear starts a new thread: the history stores a clear row",
        cleared,
    );
    Ok(())
}

async fn drive(
    rig: &Rig,
    stub: &Mock,
    pg: &Page,
    r: &mut Checks,
    info: &mut Map<String, Value>,
) -> Result<()> {
    open_chat(pg).await?;
    let got = until(pg, |g| truthy(&g["name"]), 25.0).await?;
    info.insert("head".into(), json!({"name": got["name"]}));
    r.set(
        "E157: 1 the view draws, header names the chat",
        truthy(&got["name"]),
    );
    let chat = Ui::new(pg).chat_of(MAIN);
    chat.say("hello there").await?;
    let got = until(
        pg,
        |g| {
            strings(&g["agent"])
                .iter()
                .any(|m| m.contains("Both calls are back"))
                && truthy(&g["tools"])
        },
        25.0,
    )
    .await?;
    info.insert("pass1".into(), got.clone());
    r.set(
        "E157: 2 a person bubble",
        strings(&got["user"])
            .iter()
            .any(|m| m.contains("hello there")),
    );
    r.set(
        "E157: 3 an agent bubble with a code chip",
        strings(&got["agent"])
            .iter()
            .any(|m| m.contains("Listing with"))
            && strings(&got["code"]).contains(&"ls"),
    );
    let tools = got["tools"].as_array().cloned().unwrap_or_default();
    r.set(
        "E157: 4 ONE row, 2 tool calls, two entries",
        tools.len() == 1 && tools[0]["n"] == "2 tool calls" && tools[0]["calls"] == 2,
    );
    chat.say("please ask me").await?;
    let got = until(pg, |g| truthy(&g["inquiries"]), 25.0).await?;
    info.insert("pass2".into(), got.clone());
    let inq = got["inquiries"]
        .get(0)
        .cloned()
        .unwrap_or_else(|| json!({}));
    r.set(
        "E157: 5 an inquiry card with its options, state asks you",
        inq["q"] == "Which colour?"
            && inq["options"] == json!(["red", "blue"])
            && got["state"]["pill"]
                .as_str()
                .unwrap_or("")
                .starts_with("asks you")
            && !truthy(&got["state"]["pill_hidden"]),
    );
    // the agent's next answer comes above the card, and its end moves it once more: the click is at a card that stands
    until(
        pg,
        |g| {
            strings(&g["agent"])
                .iter()
                .any(|m| m.contains("Thanks, noted."))
        },
        25.0,
    )
    .await?;
    let stands = Ui::new(pg).until(25.0, || chat.at_rest()).await?;
    info.insert("card_stands".into(), json!(stands));
    chat.choose("red").await?;
    // the answer is a message of the person's, and the card it answered goes: nothing of it stays
    // under the agent's next answer
    let noted = |g: &Value| {
        strings(&g["user"]).iter().any(|m| m.trim() == "red")
            && strings(&g["agent"]).iter().any(|m| m.contains(ANSWERED))
    };
    let got = until(
        pg,
        |g| noted(g) && len_of(&g["inquiries"]) == 0 && truthy(&g["state"]["pill_hidden"]),
        25.0,
    )
    .await?;
    info.insert("pass3".into(), got.clone());
    r.set(
        "E157: 6 a click answers it: the answer is the person's message, asks you gone",
        noted(&got) && truthy(&got["state"]["pill_hidden"]),
    );
    r.set(
        "E157: 6b the answered card goes: none stays under the newer messages",
        noted(&got) && len_of(&got["inquiries"]) == 0,
    );
    let before_user = len_of(&got["user"]);
    pg.open(&rig.url).await?;
    let ok = chat.wait_drawn(30.0).await?;
    let got = if ok {
        until(
            pg,
            |g| len_of(&g["user"]) >= before_user && len_of(&g["tools"]) >= 2,
            25.0,
        )
        .await?
    } else {
        json!({})
    };
    info.insert("reloaded".into(), got.clone());
    r.set(
        "E157: 7 a reload replays the history",
        truthy(&got)
            && strings(&got["user"])
                .iter()
                .any(|m| m.contains("hello there"))
            && len_of(&got["tools"]) >= 2
            && got["tools"][0]["n"] == "2 tool calls"
            && !strings(&got["user"])
                .iter()
                .any(|m| m.contains("[reply to"))
            && strings(&got["agent"])
                .iter()
                .any(|m| m.contains("Both calls are back")),
    );
    let hist = rig.cell_call(MAIN, json!({"type": "history"})).await?;
    let rows: Vec<Value> = hist["rows"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|x| json!([x["role"], x["kind"], x["head"]]))
        .collect();
    info.insert("history".into(), json!(rows));
    outside(rig, stub, pg, r, info).await?;
    for chat in FORMED {
        in_its_form(rig, pg, r, info, chat).await?;
    }
    refused(rig, pg, r, info).await?;
    history_controls(rig, pg, r, info).await?;
    let errs = page_errors(&pg.logs());
    r.set("E157: 11 no page error", errs.is_empty());
    info.insert("page_errors".into(), json!(errs));
    Ok(())
}

/// This case's scripted model, set on the group's stub by the reset before the case.
pub fn script(stub: &Mock) {
    stub.set_script(responder);
}

/// THE CASE: its page, a) to j) on it, then the page closed with its storage cleared.
///
/// # Errors
/// The page could not be opened or driven.
pub async fn case(w: &mut super::World) -> Result<()> {
    let super::World {
        rig,
        stub,
        page,
        r,
        info,
        ..
    } = w;
    let rp = page.insert(rig.page(2060, 1000, &[]).await?);
    let res = drive(rig, stub, rp, r, info).await;
    if let Some(rp) = page.take() {
        reset::clear_page(rig, rp).await?;
    }
    res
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
        assert_eq!(pick("[reply to 3]\nx"), "Both calls are back.".to_string());
        assert_eq!(
            pick("[reply to 4 · user inquiry]\nred"),
            "Thanks, noted.".to_string()
        );
        assert_eq!(pick("[from web_1 · re 4]\nred"), format!("{ANSWERED}"));
        assert_eq!(pick("something"), "ok".to_string());
        // what came during a pass is picked past the harness's own notice of it
        let notice = "[1 message(s) arrived while you were working — they are above.]";
        let during = json!({"messages": [{"content": "hello"}, {"content": notice}]});
        assert!(responder(&during).0.starts_with("Listing"));
        assert_eq!(
            pick(&format!("[from x]\n{OUTSIDE}")),
            "Outside answered.".to_string()
        );
        for (_, form, model) in FORMED {
            let form = Form::of(form);
            let ask =
                |text: &str| responder(&json!({"model": model, "messages": [{"content": text}]})).0;
            assert_eq!(ask("please settle now"), settled(form, "All set."));
            assert_eq!(ask("please settle first"), settled(form, "Warmed up."));
            assert_eq!(ask("list twice").matches(form.opener()).count(), 2);
            assert_eq!(ask("[reply to 3]\nx"), BACK);
            assert_eq!(ask("something"), "ok");
        }
        assert_eq!(pick(READ_ON), format!("{READ_FIRST}\n{READ_REST}"));
    }

    #[test]
    fn a_message_is_picked_as_sent() {
        assert!(pick("hello").starts_with("Listing"));
    }
}
