//! E281 chat_long_text_badge_gone (#1001, #994): the chat view in a real browser.
//!
//! Why whole product: layout (scrollWidth against the column) and the live event path from the kernel to the drawn DOM exist only in a real browser page.
//!
//! The stub answers `long` with a 400-character unbroken string, `ask me` with an inquiry, anything else with `ok`.
//! a) the person's bubble and the agent's bubble, each holding 400 unbroken characters, stay inside the bubble and the column (scrollWidth <= clientWidth);
//! b) a tool call whose reply holds a 600-character unbroken token and a run of box-drawing characters keeps its group, its `.call pre` and the column inside the column's width;
//! It runs once in each Chrome run its registry tag lists (wide, narrow; #926), the checks named by the run.
//! c) the chat view is mounted again (the page reloads) right after a message that opens an inquiry: the new view draws the inquiry card and the state pill, draws a later message's answer live, and the console holds no badge error.

use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::rig::{chat_drawn, chat_eval, chat_rows, say, Rig};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::mocks::{newest_message, Mock, Plan, DONE};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui_registry::{self, Driver};
use fantastic_e2e::value::truthy;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "chat_long_text_badge_gone", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const ASK: &str = r#"{"name":"send","arguments":{"routing":{"target_id":"user"},"payload":{"type":"inquiry","text":"Which colour?","kind":"single","options":["red","blue"]}}}"#;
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
        return (ASK.to_string(), Plan::default());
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
        let now = chat_rows(pg, 0).await?;
        let hit = truthy(&now) && pred(&now);
        *got.lock().expect("lock") = now;
        Ok(hit)
    })
    .await?;
    Ok(got.into_inner().expect("lock"))
}

/// Per bubble: whether its content fits its box, and whether its box lies inside the column's right edge.
const FIT: &str = "(()=>{const col=d.getElementById('dialog'); const c=col.getBoundingClientRect(); const bubbles=[...col.querySelectorAll('.who .msg')].filter(m=>m.textContent.length>=400); return {n: bubbles.length, column_fits: col.scrollWidth<=col.clientWidth, bubbles_fit: bubbles.every(m=>m.scrollWidth<=m.clientWidth && m.getBoundingClientRect().right<=c.right+1)};})()";

/// The tool group's `.call pre` blocks, the groups and the column: each box lies inside the column's right edge and the column does not scroll sideways.
const TOOL_FIT: &str = "(()=>{const col=d.getElementById('dialog'); const c=col.getBoundingClientRect(); const pres=[...col.querySelectorAll('details.tools .call pre')]; const boxes=[...col.querySelectorAll('details.tools'), ...pres]; return {pres: pres.length, column_fits: col.scrollWidth<=col.clientWidth, inside: boxes.every(b=>b.getBoundingClientRect().right<=c.right+1)};})()";

async fn drive(rig: &Rig, stub: &Mock, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>, tag: &str) -> Result<()> {
    let chat = format!("chat_e281_{tag}");
    *CHAT.lock().expect("lock") = chat.clone();
    let made = rig
        .web_call("canvas_root", "canvas_root", json!({"type": "create", "record": {"id": chat, "handler_module": "vllm_backend.tools", "endpoint": stub.url(), "model": "stub", "context_window": 32768, "max_tokens": 4096, "kv_slots": 4, "kv_overflow": "evict"}, "meta": {"x": 300, "y": 200, "w": 440, "h": 520}}))
        .await?;
    info.insert(format!("{tag} made"), made.clone());
    if !chat_drawn(pg, 30.0, 0).await? {
        return Err(format!("the chat view never drew: {made}").into());
    }
    say(pg, &format!("long {}", "x".repeat(LEN)), 0).await?;
    until(pg, |g| g["agent"].as_array().is_some_and(|a| a.iter().any(|m| m.as_str().is_some_and(|t| t.starts_with("yyyy")))), 30.0).await?;
    let fit = chat_eval(pg, FIT, 0).await?;
    info.insert(format!("{tag} fit"), fit.clone());
    r.set(&format!("{tag}: a) 400 unbroken characters in both bubbles stay inside the bubble and the column"), fit["n"].as_i64().is_some_and(|n| n >= 2) && fit["column_fits"] == json!(true) && fit["bubbles_fit"] == json!(true));

    // a tool call: its group, its `.call pre` and the column stay inside the column's width
    say(pg, "RUNTOOL", 0).await?;
    until(pg, |g| g["agent"].as_array().is_some_and(|a| a.iter().any(|m| m.as_str().is_some_and(|t| t.starts_with("tool done")))), 30.0).await?;
    pg.until_fn(20.0, || async { Ok(chat_eval(pg, "d.querySelectorAll('#dialog details.tools .call pre').length>0", 0).await? == json!(true)) }).await?;
    chat_eval(pg, "(()=>{for(const g of d.querySelectorAll('#dialog details.tools')) g.open=true; return true;})()", 0).await?;
    let tool = chat_eval(pg, TOOL_FIT, 0).await?;
    info.insert(format!("{tag} tool_fit"), tool.clone());
    r.set(&format!("{tag}: b) the tool call's group, `.call pre` and the column stay inside the column"), tool["pres"].as_i64().is_some_and(|n| n > 0) && tool["column_fits"] == json!(true) && tool["inside"] == json!(true));

    // c) the view is mounted again while an inquiry was just opened
    say(pg, "ask me", 0).await?;
    pg.clear_logs();
    pg.open(&rig.url_of("canvas_root")).await?;
    if !chat_drawn(pg, 30.0, 0).await? {
        return Err("the chat view never drew again after the reload".into());
    }
    let asked = until(pg, |g| len_of(&g["inquiries"]) > 0, 30.0).await?;
    info.insert(format!("{tag} asked"), json!({"inquiries": asked["inquiries"], "pill": asked["state"]["pill"]}));
    r.set(&format!("{tag}: c1) the mounted-again view draws the inquiry card and the state pill says it asks"), len_of(&asked["inquiries"]) == 1 && asked["state"]["pill"].as_str().is_some_and(|p| p.contains("asks")));
    let before = len_of(&asked["agent"]);
    say(pg, "ping", 0).await?;
    let live = until(pg, |g| g["agent"].as_array().is_some_and(|a| a.iter().any(|m| m.as_str().is_some_and(|t| t.contains("pong live")))), 30.0).await?;
    info.insert(format!("{tag} live"), json!({"agent": live["agent"], "before": before}));
    r.set(&format!("{tag}: c2) the mounted-again view draws a later answer live"), len_of(&live["agent"]) > before);
    let errs = page_errors(&pg.logs());
    info.insert(format!("{tag} errors"), json!(errs));
    r.set(&format!("{tag}: c3) the console holds no badge error"), !errs.iter().any(|e| e.contains("badge") || e.contains("dataset")));
    Ok(())
}

/// The runs of this test (its registry tag's runs): each Chrome run opens the page at the viewport the registry gives it
/// (#926), the chat made for it and deleted after. A run WebKitGTK drives is not a page of this probe: its note says so.
async fn run(rig: &mut Rig, stub: &Mock, r: &mut Checks, info: &mut Map<String, Value>, test: &str) -> Result<()> {
    let (cfg, all) = ui_registry::load(&fantastic_e2e::repo_root())?;
    rig.init(&[], &[], false).await?;
    for run in ui_registry::runs_of(&cfg, &all, test)? {
        if cfg.driver(run) != Driver::Chrome {
            info.insert(format!("{} run", run.name()), json!("not here: WebKitGTK is driven by its own probe (E88)"));
            continue;
        }
        let rp = rig.run_page(&cfg, run, &[]).await?;
        let res = drive(rig, stub, &rp, r, info, run.name()).await;
        rig.close_page(rp).await?;
        res?;
        rig.web_call("canvas_root", "canvas_root", json!({"type": "delete", "id": format!("chat_e281_{}", run.name())})).await?;
    }
    r.set("d) the stub answered the passes", stub.pass_count() >= 5);
    Ok(())
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&["vllm"], None).await?;
    let stub = Mock::vllm("stub").await?;
    stub.set_script(responder);
    rig.make_home(Some(&json!({"handler_module": "vllm_backend.tools", "endpoint": stub.url(), "model": "stub", "context_window": 32768, "max_tokens": 4096, "kv_slots": 4, "kv_overflow": "evict"})), "plug")?;
    let (mut r, mut info) = (Checks::default(), Map::new());
    let test = ctx.dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let res = run(&mut rig, &stub, &mut r, &mut info, &test).await;
    rig.stop().await;
    stub.write_requests(&rig.art.join("stub").join("stub"))?;
    stub.stop();
    res?;
    Ok(r.finish(&mut rig, info, 4000))
}
