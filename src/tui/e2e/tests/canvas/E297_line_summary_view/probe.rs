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

use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::fixtures::line_fold::{line, DONE};
use fantastic_e2e::mocks::Mock;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "line_summary_view", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const CANVAS: &str = "canvas_root";
const CHAT: &str = "chat_e297";
const LINE: &str = "reading the fixtures";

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
    stub.reply(&[&format!("{}\nnoted.\n{DONE}", line(LINE))]);
    chat.say("go").await?;
    let head = ui.until(30.0, || async { Ok(chat.rows().await?["state"]["pill"].as_str() == Some(LINE)) }).await?;
    r.set("a) the chat head shows the line", head);
    let row = ui.until(30.0, || async { Ok(list.line_of(CHAT).await?.as_deref() == Some(LINE)) }).await?;
    r.set("b) the open tree row shows the same line", row);
    r.set("c) no reload brought either", pg.js("window.__e297 === 1").await? == json!(true));
    info.insert("head".into(), chat.rows().await?["state"].clone());
    info.insert("row".into(), json!(list.line_of(CHAT).await?));
    Ok(())
}

async fn run(rig: &mut Rig, stub: &Mock, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    rig.init(&[], &[], false).await?;
    let rp = rig.page(1600, 1000, &[]).await?;
    // the chat is its own backend (as E281 makes it): the vllm chat on the stub, line summaries on, made while the page is open
    let made = rig
        .page_call(CANVAS, CANVAS, json!({"type": "create", "record": {"id": CHAT, "handler_module": "vllm_backend.tools", "endpoint": stub.url(), "model": "stub", "context_window": 32768, "max_tokens": 4096,
                "kv_slots": 4, "kv_overflow": "evict", "line_summaries": true}, "meta": {"x": 40, "y": 40, "w": 440, "h": 520}}))
        .await?;
    info.insert("made".into(), made);
    let res = drive(stub, &rp, r, info).await;
    let errs = page_errors(&rp.logs());
    rig.close_page(rp).await?;
    res?;
    r.set("d) no page error", errs.is_empty());
    Ok(())
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&["vllm"], None).await?;
    let stub = Mock::vllm("stub").await?;
    rig.make_home(Some(&json!({"handler_module": "vllm_backend.tools", "endpoint": stub.url(), "model": "stub", "context_window": 32768, "max_tokens": 4096, "kv_slots": 4, "kv_overflow": "evict"})), "plug")?;
    let (mut r, mut info) = (Checks::default(), Map::new());
    let res = run(&mut rig, &stub, &mut r, &mut info).await;
    rig.stop().await;
    stub.stop();
    res?;
    Ok(r.finish(&mut rig, info, 3000))
}
