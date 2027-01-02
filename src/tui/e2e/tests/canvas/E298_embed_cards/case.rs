//! E298 embed_cards (#515): a chat's `embed` of a terminal and of another chat draws each as a card with that agent's own renderer; `unembed` takes the card out.
//!
//! Why whole product: the chat's `embed` and `unembed` calls go through the packaged host and the canvas page mounts each embedded agent's renderer in a card, read from the drawn page.
//!
//! One scripted chat; a terminal (an exec agent) and a second chat are the agents it embeds.
//! a) the terminal's card draws the terminal renderer (its `terminal` part), not the html panel;
//! b) the second chat's card draws the chat renderer (its `dialog` part);
//! c) a live update reaches the card and the cell alike: a message to the second chat and its
//!    answer draw in its card and in its own cell;
//! d) after a socket drop the card and the cell resume: with no new `embed`, the next answer of
//!    the second chat draws in both once the page's socket is back;
//! e) `unembed` of the terminal takes its card out of the page, and the chat's card stays;
//! f) `unembed` and the cell's removal tear the watch down: once the terminal's card is out and
//!    its cell deleted, the page sends `unwatch` for it (the page counts its watches per agent and
//!    sends `unwatch` when the last one ends, so a card that kept its watch holds it back);
//! h) the second chat is deleted while its card is on show: the card says `deleted` at once (#339);
//!    the person presses the card's ✕: the chat's `unembed` is called by the page, the card goes, and the
//!    chat's history holds the `unembed` row (so it stays out after a reload);
//! i) a missing grant is refused with one reason in both paths, on a tree where the page may not open every agent (its
//!    line on the root is taken out, [`narrowed`]; the shipped tree has it, #1469): [`SEALED`] is a store seeded at
//!    the root, outside the canvas, so the page's leg holds no line on it and the kernel refuses
//!    it the store's `renderer`. The chat's `embed` of it draws a card that says its name and
//!    that refusal, word for word;
//! j) the canvas says the same: in fit, the store picked in the agents list is drawn as a cell of
//!    the canvas, and the cell says the name and the refusal the card says;
//! k) the page's only error lines from i) on are its own two about the refused renderer.
//!
//! The embed-loop depth cap is a JS unit (`client_renderers.test.js`).
//!
//! Runs as a case of E280's group (#925): [`chats`] is seeded at the group's launch, and [`case`]
//! plays on that host with its own stub, its two chats the only cells shown; every check is named `E298: <its name>`.

use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::{chat_cells, Rig};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::mocks::Mock;
use fantastic_e2e::ui::Ui;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

const CANVAS: &str = "canvas_root";
const CHAT: &str = "chat_e298";
const OTHER: &str = "other_e298";
const TERM: &str = "term_e298";
/// A store at the root, outside the canvas: the page's leg holds no line on it.
const SEALED: &str = "sealed_e298";

fn call(name: &str, args: &Value) -> String {
    let mut arguments = args.clone();
    arguments["type"] = json!(name);
    arguments["routing"] = json!({"target_id": CHAT});
    json!({"name": "send", "arguments": arguments}).to_string()
}

/// The two chats as records the group's launch seeds, each with its provider at the stub, at their cells;
/// and [`SEALED`], a store's record at the root with no line of anyone's on it.
pub fn chats(endpoint: &str) -> (Vec<Value>, Vec<(String, Value)>) {
    let plug = json!({"handler_module": "vllm_backend.tools", "endpoint": endpoint, "model": "stub", "context_window": 32768, "max_tokens": 4096,
                      "kv_slots": 4, "kv_overflow": "evict"});
    let (cells, mut agents) = chat_cells(&plug, &[(CHAT, [40, 40, 440, 520]), (OTHER, [520, 40, 440, 520])]);
    agents.push((String::new(), json!({"id": SEALED, "handler_module": "ram_store.tools"})));
    (cells, agents)
}

/// Record every frame the page sends on its socket (`window.__sent`), and the socket itself
/// (`window.__ws`), from here on.
const SENT_JS: &str = "(() => { if (!window.__sentHook) { window.__sentHook = 1; window.__sent = []; const o = WebSocket.prototype.send; WebSocket.prototype.send = function (d) { window.__ws = this; try { window.__sent.push(JSON.parse(d)); } catch (e) {} return o.call(this, d); }; } })()";

/// Cut the page's socket at once and block the page's next sockets for 3 s.
const CUT_JS: &str = "(() => { const O = window.__WS0 || (window.__WS0 = WebSocket); window.__blockUntil = Date.now() + 3000; window.WebSocket = function (u, p) { return Date.now() < window.__blockUntil ? new O('ws://127.0.0.1:1/x') : new O(u, p); }; window.WebSocket.prototype = O.prototype; window.WebSocket.OPEN = 1; window.__old = window.__ws; window.__ws && window.__ws.close(); })()";

/// Whether the second chat's answer `needle` is drawn in its card in the first chat and in its own cell.
async fn in_card_and_cell(ui: &Ui<'_>, needle: &str) -> Result<(bool, bool)> {
    let card = ui.chat_of(CHAT).card(OTHER).text().await?.is_some_and(|t| t.contains(needle));
    let rows = ui.chat_of(OTHER).rows().await?;
    let cell = rows["agent"].as_array().is_some_and(|a| a.iter().any(|m| m.as_str().is_some_and(|t| t.contains(needle))));
    Ok((card, cell))
}

/// c) and d): a message to the second chat (from outside the page) and its answer `needle`, in its card and its cell.
async fn both_draw(rig: &Rig, stub: &Mock, ui: &Ui<'_>, needle: &str) -> Result<(bool, bool)> {
    stub.reply(&[&format!("{needle}")]);
    rig.cell_call(OTHER, json!({"type": "send", "text": format!("say {needle}"), "client_id": "e298"})).await?;
    ui.until(30.0, || async {
        let now = in_card_and_cell(ui, needle).await?;
        Ok(now.0 && now.1)
    })
    .await?;
    in_card_and_cell(ui, needle).await
}

async fn drive(rig: &Rig, stub: &Mock, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let ui = Ui::new(pg);
    let chat = ui.chat_of(CHAT);
    ui.expect("the chat drew", 30.0, || async { chat.drawn().await }).await?;
    pg.js(SENT_JS).await?;
    stub.reply(&[
        &format!("{}\n{}\nembedded.", call("embed", &json!({"id": TERM})), call("embed", &json!({"id": OTHER}))),
        "done.",
    ]);
    chat.say("show them").await?;
    let term_card = ui.until(30.0, || async { chat.card_part(TERM, "terminal").present().await }).await?;
    r.set("E298: a) the terminal's card draws the terminal renderer", term_card);
    let chat_card = ui.until(30.0, || async { chat.card_part(OTHER, "dialog").present().await }).await?;
    r.set("E298: b) the second chat's card draws the chat renderer", chat_card);
    chat.wait_quiet(60.0, 3.0).await?;
    let live = both_draw(rig, stub, &ui, "live-e298").await?;
    info.insert("E298: live".into(), json!([live.0, live.1]));
    r.set("E298: c) a live update draws in the card and in the cell alike", live.0 && live.1);
    pg.js(CUT_JS).await?;
    let back = ui.until(60.0, || async { pg.js_true("window.__ws && window.__ws !== window.__old && window.__ws.readyState === 1").await }).await?;
    r.set("E298: d) the page's socket came back", back);
    let resumed = both_draw(rig, stub, &ui, "after-cut-e298").await?;
    info.insert("E298: resumed".into(), json!([resumed.0, resumed.1]));
    r.set("E298: d) after the drop the card (still there) and the cell draw the next answer", resumed.0 && resumed.1 && chat.card(OTHER).present().await?);
    stub.reply(&[&format!("{}\ntaken out.", call("unembed", &json!({"id": TERM}))), "done."]);
    chat.say("take the terminal out").await?;
    let gone = ui.until(30.0, || async { Ok(!chat.card(TERM).present().await?) }).await?;
    r.set("E298: e) unembed takes the terminal's card out, the chat's card stays", gone && chat.card(OTHER).present().await?);
    rig.page_call(CANVAS, CANVAS, json!({"type": "delete", "id": TERM})).await?;
    let unwatched = ui
        .until(30.0, || async { pg.js_true(&format!("window.__sent.some(f => f && f.type === 'unwatch' && f.src === {})", json!(TERM))).await })
        .await?;
    r.set("E298: f) unembed and the cell's removal tear the terminal's watch down: the page unwatches it", unwatched);
    rig.page_call(CANVAS, CANVAS, json!({"type": "delete", "id": OTHER})).await?;
    let said = ui.until(30.0, || async { Ok(chat.card(OTHER).text().await?.is_some_and(|t| t.contains("deleted"))) }).await?;
    r.set("E298: h) the card of a deleted agent says it was deleted", said);
    chat.remove_card(OTHER).await?;
    let out = ui.until(30.0, || async { Ok(!chat.card(OTHER).present().await?) }).await?;
    let rows = rig.cell_call(CHAT, json!({"type": "history"})).await?;
    let stored = rows["rows"].as_array().is_some_and(|a| a.iter().any(|x| x["kind"] == "unembed" && x["head"] == OTHER));
    info.insert("E298: removed".into(), json!([out, stored]));
    r.set("E298: h) the ✕ of the deleted agent's card takes the card out, as a stored unembed row", out && stored);
    // every error line up to here; from here on the page's own lines about the refused renderer are expected (k)
    let errors = page_errors(&pg.logs());
    r.set("E298: g) no page error", errors.is_empty());
    info.insert("E298: page errors".into(), json!(errors));
    pg.clear_logs();
    refused(rig, stub, &ui, r, info).await?;
    info.insert("E298: passes".into(), json!(stub.pass_count()));
    Ok(())
}

/// i) and j): [`SEALED`], which the page's leg may not view, as a card of the chat and as a cell of the canvas.
async fn refused(rig: &Rig, stub: &Mock, ui: &Ui<'_>, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let chat = ui.chat_of(CHAT);
    // the kernel's refusal as the page's leg reads it: what both paths must say
    let no = rig.page_call(CANVAS, "kernel", json!({"type": "renderer", "id": SEALED})).await?;
    let why = no["error"].as_str().unwrap_or("").to_string();
    info.insert("E298: refusal".into(), no.clone());
    let want = format!("{SEALED}{why}");
    stub.reply(&[&format!("{}\nembedded.", call("embed", &json!({"id": SEALED}))), "done."]);
    chat.say("show the sealed store").await?;
    // the card: its head (`embedded`, the id and its ✕), then what the page's mount drew: the name and the reason
    let head = format!("embedded{SEALED}✕");
    let card = ui.until(30.0, || async { Ok(chat.card(SEALED).text().await?.is_some_and(|t| t == format!("{head}{want}"))) }).await?;
    let card_text = chat.card(SEALED).text().await?.unwrap_or_default();
    info.insert("E298: refused card".into(), json!(card_text));
    r.set("E298: i) the card of an agent the page may not view says its name and the kernel's refusal", card && !why.is_empty());
    // the canvas: fit shows the agent the list picks, a cell of the canvas though no child of it
    ui.canvas().set_view_mode("fit").await?;
    let list = ui.agents_list();
    list.set_filter(SEALED).await?;
    list.click(SEALED).await?;
    let cell = ui.until(30.0, || async { Ok(ui.cell(SEALED).text().await?.is_some_and(|t| t == want)) }).await?;
    let cell_text = ui.cell(SEALED).text().await?.unwrap_or_default();
    info.insert("E298: refused cell".into(), json!(cell_text));
    r.set("E298: j) its cell on the canvas says the same reason, word for word", cell && !why.is_empty() && card_text.strip_prefix(&head) == Some(cell_text.as_str()));
    Ok(())
}

/// Make a cell live on the canvas while the page is open: the record's place becomes the cell's meta.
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

/// The page's leg without its line on the root: it reaches the agents its other lines name, and no other.
async fn narrowed(rig: &mut Rig) -> Result<()> {
    let mut can = rig.host_record("canvas_ws").ok_or("no record of the page's leg")?["can"].clone();
    can.as_object_mut().and_then(|c| c.shift_remove("kernel_state")).ok_or("the page's leg holds no line on the root")?;
    rig.stop().await;
    rig.patch_host_agent("canvas_ws", &json!({"can": can}))?;
    rig.start().await
}

/// The case on the group's host: its chats seeded at launch and the only cells shown; the terminal made live by the page;
/// its page closed with the origin's storage cleared.
pub async fn case(rig: &mut Rig, stub: &Mock, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    narrowed(rig).await?;
    let rp = rig.page(1900, 1000, &[]).await?;
    place(rig, json!({"id": TERM, "handler_module": "exec_bridge.tools", "cwd": ".", "inherit_env": ["*"], "shell": "login", "x": 1000, "y": 40, "w": 480, "h": 320})).await?;
    let st = rig.cell_call(TERM, json!({"type": "start", "pty": {"cols": 80, "rows": 24}})).await?;
    if let Some(e) = st.get("error") {
        return Err(format!("{TERM}: no shell: {e}").into());
    }
    let res = drive(rig, stub, &rp, r, info).await;
    let errs = page_errors(&rp.logs());
    reset::clear_page(rig, rp).await?;
    res?;
    info.insert("E298: refused lines".into(), json!(errs));
    let named = errs.iter().filter(|e| e.contains(&format!("[renderer] {SEALED}: "))).count();
    r.set("E298: k) the page's only error lines are its two about the refused renderer", errs.len() == 2 && named == 2);
    Ok(())
}
