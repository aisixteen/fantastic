//! E298 embed_cards (#515): a chat's `embed` of a terminal and of another chat draws each as a card with that agent's own renderer; `unembed` takes the card out.
//!
//! Why whole product: the chat's `embed` and `unembed` calls go through the packaged host and the canvas page mounts each embedded agent's renderer in a card, read from the drawn page.
//!
//! One scripted chat; a terminal (an exec agent) and a second chat are the agents it embeds.
//! a) the terminal's card draws the terminal renderer (its `terminal` part), not the html panel;
//! b) the second chat's card draws the chat renderer (its `dialog` part);
//! c) `unembed` of the terminal takes its card out of the page, and the chat's card stays.
//!
//! Not covered here (#515 stays open): a live update reaching card and cell alike, the watch torn
//! down on unembed and on cell removal, reconnect after a socket drop, and a missing grant refused
//! with one reason. The embed-loop depth cap is a TS unit (`client_renderers.test.ts`).

use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::fixtures::line_fold::DONE;
use fantastic_e2e::fixtures::provider;
use fantastic_e2e::mocks::Mock;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "embed_cards", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const CANVAS: &str = "canvas_root";
const PROV: &str = "prov_e298";
const CHAT: &str = "chat_e298";
const OTHER: &str = "other_e298";
const TERM: &str = "term_e298";

fn call(name: &str, args: &Value) -> String {
    json!({"name": name, "arguments": args}).to_string()
}

fn chat_record(id: &str, x: i64) -> Value {
    json!({"id": id, "handler_module": "ai_chat.tools", "provider_id": PROV, "model": "stub", "max_tokens": 4096, "context_window": 32768,
           "system_prompt": "You are a test chat.", "can": {PROV: provider()}, "x": x, "y": 40, "w": 440, "h": 520})
}

async fn drive(stub: &Mock, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let ui = Ui::new(pg);
    let chat = ui.chat_of(CHAT);
    ui.expect("the chat drew", 30.0, || async { chat.drawn().await }).await?;
    stub.reply(&[
        &format!("{}\n{}\nembedded.\n{DONE}", call("embed", &json!({"id": TERM})), call("embed", &json!({"id": OTHER}))),
        &format!("done. {DONE}"),
    ]);
    chat.say("show them").await?;
    let term_card = ui.until(30.0, || async { chat.card_part(TERM, "terminal").present().await }).await?;
    r.set("a) the terminal's card draws the terminal renderer", term_card);
    let chat_card = ui.until(30.0, || async { chat.card_part(OTHER, "dialog").present().await }).await?;
    r.set("b) the second chat's card draws the chat renderer", chat_card);
    chat.wait_quiet(60.0, 3.0).await?;
    stub.reply(&[&format!("{}\ntaken out.\n{DONE}", call("unembed", &json!({"id": TERM}))), &format!("done. {DONE}")]);
    chat.say("take the terminal out").await?;
    let gone = ui.until(30.0, || async { Ok(!chat.card(TERM).present().await?) }).await?;
    r.set("c) unembed takes the terminal's card out, the chat's card stays", gone && chat.card(OTHER).present().await?);
    info.insert("passes".into(), json!(stub.pass_count()));
    Ok(())
}

async fn run(rig: &mut Rig, stub: &Mock, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    rig.init(&[], &[], false).await?;
    rig.seed(CANVAS, &json!({"id": PROV, "handler_module": "vllm_backend.tools", "endpoint": stub.url(), "model": "stub", "context_window": 32768, "kv_slots": 4, "kv_overflow": "evict"})).await?;
    rig.seed(CANVAS, &chat_record(CHAT, 40)).await?;
    rig.seed(CANVAS, &chat_record(OTHER, 520)).await?;
    rig.seed(CANVAS, &json!({"id": TERM, "handler_module": "exec_bridge.tools", "cwd": ".", "inherit_env": ["*"], "shell": "login", "x": 1000, "y": 40, "w": 480, "h": 320})).await?;
    let st = rig.cell_call(TERM, json!({"type": "start", "pty": {"cols": 80, "rows": 24}})).await?;
    if let Some(e) = st.get("error") {
        return Err(format!("{TERM}: no shell: {e}").into());
    }
    let rp = rig.page(1900, 1000, &[]).await?;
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
    rig.make_home(None, "plug")?;
    let (mut r, mut info) = (Checks::default(), Map::new());
    let res = run(&mut rig, &stub, &mut r, &mut info).await;
    rig.stop().await;
    stub.stop();
    res?;
    Ok(r.finish(&mut rig, info, 3000))
}
