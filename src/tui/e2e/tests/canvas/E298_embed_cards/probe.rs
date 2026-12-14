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
use fantastic_e2e::mocks::Mock;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "embed_cards", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const CANVAS: &str = "canvas_root";
const CHAT: &str = "chat_e298";
const OTHER: &str = "other_e298";
const TERM: &str = "term_e298";

fn call(name: &str, args: &Value) -> String {
    let mut payload = args.clone();
    payload["type"] = json!(name);
    json!({"name": "send", "arguments": {"routing": {"target_id": CHAT}, "payload": payload}}).to_string()
}

fn chat_record(id: &str, endpoint: &str, x: i64) -> Value {
    json!({"id": id, "handler_module": "vllm_backend.tools", "endpoint": endpoint, "model": "stub", "context_window": 32768, "max_tokens": 4096,
           "kv_slots": 4, "kv_overflow": "evict", "x": x, "y": 40, "w": 440, "h": 520})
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

/// Make a cell live on the canvas while the page is open (as E281 makes its chat): the record's place becomes the cell's meta.
async fn place(rig: &Rig, mut rec: Value) -> Result<()> {
    let obj = rec.as_object_mut().ok_or("a record is an object")?;
    let mut meta = Map::new();
    for k in ["x", "y", "w", "h"] {
        if let Some(v) = obj.remove(k) {
            meta.insert(k.into(), v);
        }
    }
    rig.page_call(CANVAS, CANVAS, json!({"type": "create", "record": rec, "meta": meta})).await?;
    Ok(())
}

async fn run(rig: &mut Rig, stub: &Mock, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    rig.init(&[], &[], false).await?;
    let rp = rig.page(1900, 1000, &[]).await?;
    for rec in [chat_record(CHAT, &stub.url(), 40), chat_record(OTHER, &stub.url(), 520)] {
        place(rig, rec).await?;
    }
    place(rig, json!({"id": TERM, "handler_module": "exec_bridge.tools", "cwd": ".", "inherit_env": ["*"], "shell": "login", "x": 1000, "y": 40, "w": 480, "h": 320})).await?;
    let st = rig.cell_call(TERM, json!({"type": "start", "pty": {"cols": 80, "rows": 24}})).await?;
    if let Some(e) = st.get("error") {
        return Err(format!("{TERM}: no shell: {e}").into());
    }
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
