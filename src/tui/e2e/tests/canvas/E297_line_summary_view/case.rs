//! E297 line_summary_view (#709): a scripted reply calls `line_summary`; the open agents-list row and the chat head show the line without a reload.
//!
//! Why whole product: the chat's `line_summary` call goes through the packaged host and the canvas page, and the line is read from the drawn tree row and the drawn chat head.
//!
//! One `ai_chat.tools` chat (record `line_summaries: true`) on a scripted vLLM stub, a cell of the canvas.
//! The page is open on the chat and the agents list (Full). The person says one thing; the stub's
//! reply opens with a `line_summary` call, then words.
//! a) the chat head's state pill reads the line;
//! b) the agents list's row of the chat shows the same line (`row-line`);
//! c) neither needed a reload: a mark set on the page before the reply is still there;
//! d) the line is the recent one the views show for `RECENT_SECS` (600 s, `chat_renderer.js`, `agents_renderer.js`), so it shows now.
//!
//! Runs as a case of E157's group (#925): the group's host (`../E157_chat_view_renders/probe.rs`)
//! seeds the chat at its one launch and calls [`case`]; each check is named `E297: <its name>`.

use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::chat_cells;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::fixtures::line_fold::line;
use fantastic_e2e::mocks::DONE;
use fantastic_e2e::mocks::{Mock, Plan};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::collections::VecDeque;
use std::sync::Mutex;

const CHAT: &str = "chat_e297";
const LINE: &str = "reading the fixtures";

/// The chats of this case: shown while it runs, every other chat of the group hidden.
pub const CHATS: &[&str] = &[CHAT];

/// The stub's queue of answers as this case had it on a stub of its own: `texts` one per
/// pass, in order, then the bare `done` once they are used up (the group's stub carries the
/// script of the case before; a script answers ahead of the stub's own queue).
fn queued(texts: Vec<String>) -> impl Fn(&Value) -> (String, Plan) + Send + Sync + 'static {
    let left = Mutex::new(VecDeque::from(texts));
    move |_| (left.lock().expect("queue").pop_front().unwrap_or_else(|| DONE.to_string()), Plan::default())
}

/// This case's scripted model, set on the group's stub by the reset before the case: no
/// answer queued yet.
pub fn script(stub: &Mock) {
    stub.set_script(queued(Vec::new()));
}

/// The chat and its provider (the vllm stub) as records, the chat's line summaries on. Seeded
/// at the group's launch.
pub fn seeds(stub: &Mock) -> (Vec<Value>, Vec<(String, Value)>) {
    let plug = json!({"handler_module": "vllm_backend.tools", "endpoint": stub.url(), "model": "stub", "context_window": 32768, "max_tokens": 4096, "kv_slots": 4, "kv_overflow": "evict"});
    let (mut cells, agents) = chat_cells(&plug, &[(CHAT, [40, 40, 440, 520])]);
    cells[0]["line_summaries"] = json!(true);
    (cells, agents)
}

async fn drive(stub: &Mock, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let ui = Ui::new(pg);
    let chat = ui.chat(0);
    if !chat.wait_drawn(30.0).await? {
        return Err("the chat view never drew".into());
    }
    // the agents list shows the whole kernel, so the chat's row is there
    let list = ui.agents_list();
    ui.expect("the agents list", 30.0, || async { list.shown().await }).await?;
    list.set_full(true).await?;
    ui.expect("the chat's row", 30.0, || async { list.row(CHAT).present().await }).await?;
    // the page is not reloaded: this mark is gone if it is
    pg.js("window.__e297 = 1").await?;
    stub.set_script(queued(vec![format!("{}\nnoted.", line(LINE))]));
    chat.say("go").await?;
    let head = ui.until(30.0, || async { Ok(chat.rows().await?["state"]["pill"].as_str() == Some(LINE)) }).await?;
    r.set("E297: a) the chat head shows the line", head);
    let row = ui.until(30.0, || async { Ok(list.line_of(CHAT).await?.as_deref() == Some(LINE)) }).await?;
    r.set("E297: b) the open tree row shows the same line", row);
    r.set("E297: c) no reload brought either", pg.js("window.__e297 === 1").await? == json!(true));
    info.insert("head".into(), chat.rows().await?["state"].clone());
    info.insert("row".into(), json!(list.line_of(CHAT).await?));
    Ok(())
}

/// THE CASE: its page, a) to d) on it, then the page closed with its storage cleared.
///
/// # Errors
/// The page could not be opened or driven.
pub async fn case(w: &mut super::World) -> Result<()> {
    let super::World { rig, stub, page, r, info, .. } = w;
    let rp = page.insert(rig.page(1600, 1000, &[]).await?);
    let res = drive(stub, rp, r, info).await;
    let errs = page_errors(&rp.logs());
    if let Some(rp) = page.take() {
        reset::clear_page(rig, rp).await?;
    }
    res?;
    r.set("E297: d) no page error", errs.is_empty());
    Ok(())
}
