//! E281 chat_long_text_badge_gone (#1001, #994): the chat view in a real browser.
//!
//! Why whole product: layout (scrollWidth against the column) and the live event path from the kernel to the drawn DOM exist only in a real browser page.
//!
//! The stub answers `long` with a 400-character unbroken string, `ask me` with an inquiry, anything else with `ok`.
//! a) the person's bubble and the agent's bubble, each holding 400 unbroken characters, stay inside the bubble and the column (scrollWidth <= clientWidth);
//! b) a tool call whose reply holds a 600-character unbroken token and a run of box-drawing characters keeps its group, its `.call pre` and the column inside the column's width;
//! It runs once in each Chrome run its registry tag lists (wide, narrow; #926), the checks named by the run.
//! c) the chat view is mounted again (the page reloads) right after a message that opens an inquiry: the new view draws the inquiry card and the state pill, draws a later message's answer live, and the console holds no badge error.
//!
//! Runs as a case of E280's group (#925): [`chats`] (one chat per Chrome run) is seeded at the group's launch, and [`case`]
//! plays on that host with its own stub, each run showing its own chat alone; every check is named `E281: <its name>`.

use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::{chat_cells, Rig};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::mocks::{newest_message, Mock, Plan, DONE};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::ui_registry::{self, Driver, Run};
use fantastic_e2e::value::truthy;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

/// Its entry in the UI registry: its tag's runs are the runs of this case.
const TEST: &str = "E281_chat_long_text_badge_gone";

/// The question to the person: the chat's own `inquiry`, sent to itself (#1260).
const ASK: &str = r#"{"name":"send","arguments":{"routing":{"target_id":"chat_e281"},"payload":{"type":"inquiry","text":"Which colour?","kind":"single","options":["red","blue"]}}}"#;
const LEN: usize = 400;
/// The tool call the stub makes: the reply is the error naming this unknown verb, so the reply text holds a long unbroken token and a run of ═.
const TOOL: &str = r#"{"name":"send","arguments":{"routing":{"target_id":"chat_e281"},"payload":{"type":"══════════════════════════════════════zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz"}}}"#;

/// The chat of the run now going (a run makes its own chat: a deleted chat's history would come back under the same id).
static CHAT: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

fn responder(req: &Value) -> (String, Plan) {
    let last = newest_message(req);
    if last.contains("RUNTOOL") {
        return (TOOL.replace("chat_e281", &CHAT.lock().expect("lock")), Plan::default());
    }
    if last.contains("zzzzzzzzzz") {
        return (format!("tool done {DONE}"), Plan::default());
    }
    if last.contains("ask me") {
        return (ASK.replace("chat_e281", &CHAT.lock().expect("lock")), Plan::default());
    }
    if last.contains("long") {
        return (format!("{} {DONE}", "y".repeat(LEN)), Plan::default());
    }
    if last.contains("ping") {
        return (format!("pong live {DONE}"), Plan::default());
    }
    (format!("ok {DONE}"), Plan::default())
}

fn len_of(v: &Value) -> usize {
    v.as_array().map_or(0, Vec::len)
}

/// The chat's rows once `pred` holds of them, read at each change of the page for `secs`.
async fn until(pg: &Page, pred: impl Fn(&Value) -> bool, secs: f64) -> Result<Value> {
    let got = std::sync::Mutex::new(json!({}));
    pg.until_fn(secs, || async {
        let now = Ui::new(pg).chat(0).rows().await?;
        let hit = truthy(&now) && pred(&now);
        *got.lock().expect("lock") = now;
        Ok(hit)
    })
    .await?;
    Ok(got.into_inner().expect("lock"))
}

async fn drive(rig: &Rig, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>, tag: &str) -> Result<()> {
    *CHAT.lock().expect("lock") = format!("chat_e281_{tag}");
    let chat = Ui::new(pg).chat(0);
    if !chat.wait_drawn(30.0).await? {
        return Err(format!("the chat view never drew ({tag})").into());
    }
    chat.say(&format!("long {}", "x".repeat(LEN))).await?;
    until(pg, |g| g["agent"].as_array().is_some_and(|a| a.iter().any(|m| m.as_str().is_some_and(|t| t.starts_with("yyyy")))), 30.0).await?;
    // both bubbles drawn: the user's and the answer (the answer row can be read before its bubble is laid out)
    pg.until_fn(10.0, || async { Ok(chat.bubble_fit(LEN).await?["n"].as_i64().is_some_and(|n| n >= 2)) }).await?;
    let fit = chat.bubble_fit(LEN).await?;
    info.insert(format!("E281: {tag} fit"), fit.clone());
    r.set(&format!("E281: {tag}: a) 400 unbroken characters in both bubbles stay inside the bubble and the column"), fit["n"].as_i64().is_some_and(|n| n >= 2) && fit["column_fits"] == json!(true) && fit["bubbles_fit"] == json!(true));

    // a tool call: its group, its `.call pre` and the column stay inside the column's width
    chat.say("RUNTOOL").await?;
    until(pg, |g| g["agent"].as_array().is_some_and(|a| a.iter().any(|m| m.as_str().is_some_and(|t| t.starts_with("tool done")))), 30.0).await?;
    pg.until_fn(20.0, || async { Ok(chat.tools_fit().await?["pres"].as_i64().is_some_and(|n| n > 0)) }).await?;
    chat.open_tools().await?;
    let tool = chat.tools_fit().await?;
    info.insert(format!("E281: {tag} tool_fit"), tool.clone());
    r.set(&format!("E281: {tag}: b) the tool call's group, `.call pre` and the column stay inside the column"), tool["pres"].as_i64().is_some_and(|n| n > 0) && tool["column_fits"] == json!(true) && tool["inside"] == json!(true));

    // c) the view is mounted again while an inquiry was just opened
    chat.say("ask me").await?;
    pg.clear_logs();
    pg.open(&rig.url_of("canvas_root")).await?;
    if !chat.wait_drawn(30.0).await? {
        return Err("the chat view never drew again after the reload".into());
    }
    let asked = until(pg, |g| len_of(&g["inquiries"]) > 0, 30.0).await?;
    info.insert(format!("E281: {tag} asked"), json!({"inquiries": asked["inquiries"], "pill": asked["state"]["pill"]}));
    r.set(&format!("E281: {tag}: c1) the mounted-again view draws the inquiry card and the state pill says it asks"), len_of(&asked["inquiries"]) == 1 && asked["state"]["pill"].as_str().is_some_and(|p| p.contains("asks")));
    let before = len_of(&asked["agent"]);
    chat.say("ping").await?;
    let live = until(pg, |g| g["agent"].as_array().is_some_and(|a| a.iter().any(|m| m.as_str().is_some_and(|t| t.contains("pong live")))), 30.0).await?;
    info.insert(format!("E281: {tag} live"), json!({"agent": live["agent"], "before": before}));
    r.set(&format!("E281: {tag}: c2) the mounted-again view draws a later answer live"), len_of(&live["agent"]) > before);
    let errs = page_errors(&pg.logs());
    info.insert(format!("E281: {tag} errors"), json!(errs));
    r.set(&format!("E281: {tag}: c3) the console holds no badge error"), !errs.iter().any(|e| e.contains("badge") || e.contains("dataset")));
    Ok(())
}

/// The runs of this case: the runs its registry tag lists (#926).
fn runs() -> Result<(ui_registry::Config, Vec<Run>)> {
    let (cfg, all) = ui_registry::load(&fantastic_e2e::repo_root())?;
    let runs = ui_registry::runs_of(&cfg, &all, TEST)?;
    Ok((cfg, runs))
}

/// The chats as records the group's launch seeds, each with its provider at the stub: one per
/// Chrome run (a run makes its own chat: a deleted chat's history would come back under the same id).
pub fn chats(stub: &Mock) -> Result<(Vec<Value>, Vec<(String, Value)>)> {
    let plug = json!({"handler_module": "vllm_backend.tools", "endpoint": stub.url(), "model": "stub", "context_window": 32768, "max_tokens": 4096, "kv_slots": 4, "kv_overflow": "evict"});
    let (cfg, runs) = runs()?;
    let ids: Vec<String> = runs.iter().filter(|run| cfg.driver(**run) == Driver::Chrome).map(|run| format!("chat_e281_{}", run.name())).collect();
    let at: Vec<(&str, [i64; 4])> = ids.iter().map(|id| (id.as_str(), [300, 200, 440, 520])).collect();
    Ok(chat_cells(&plug, &at))
}

/// The runs of this case on the group's host: each Chrome run opens the page at the viewport the registry gives it
/// (#926), the run's chat (seeded at launch) the only cell shown, and deleted after; each page closed with the origin's storage cleared. A run WebKitGTK drives is not a page of this probe: its note says so.
pub async fn case(rig: &mut Rig, stub: &Mock, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    stub.set_script(responder);
    let (cfg, runs) = runs()?;
    for run in runs {
        if cfg.driver(run) != Driver::Chrome {
            info.insert(format!("E281: {} run", run.name()), json!("not here: WebKitGTK is driven by its own probe (E88)"));
            continue;
        }
        let id = format!("chat_e281_{}", run.name());
        reset::hide_except(rig, "canvas_root", &[id.as_str()]).await?;
        let rp = rig.run_page(&cfg, run, &[]).await?;
        let res = drive(rig, &rp, r, info, run.name()).await;
        reset::clear_page(rig, rp).await?;
        res?;
        rig.page_call("canvas_root", "canvas_root", json!({"type": "delete", "id": id})).await?;
    }
    r.set("E281: d) the stub answered the passes", stub.pass_count() >= 5);
    Ok(())
}
