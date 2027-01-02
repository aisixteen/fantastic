//! E281 chat_long_text_badge_gone (#1001, #994): the chat view in a real browser.
//!
//! Why whole product: layout (scrollWidth against the column) and the live event path from the kernel to the drawn DOM exist only in a real browser page.
//!
//! The stub answers `long` with a 400-character unbroken string, `ask me` with an inquiry, anything else with `ok`.
//! a) the person's bubble and the agent's bubble, each holding 400 unbroken characters, stay inside the bubble and the column (scrollWidth <= clientWidth);
//! b) a tool call whose reply holds a 600-character unbroken token and a run of box-drawing characters keeps its group, its `.call pre` and the column inside the column's width;
//! It runs once in each Chrome run its registry tag lists (wide, narrow; #926), the checks named by the run.
//! e) the composer (#1365), typed key by key: a second line by wrapping, a third by Shift+Enter, back to one line by Backspace; in every painted frame the field is as high as its text, the text stands at its top, and the conversation above it stays at its end. Above its largest height the field scrolls. The webkit run holds this check in a WebKitGTK window (Safari's engine; Linux), by the window's own keys.
//! c) the chat view is mounted again (the page reloads) right after a message that opens an inquiry: the new view draws the inquiry card and the state pill, draws a later message's answer live, and the console holds no badge error.
//!
//! Runs as a case of E280's group (#925): [`chats`] (one chat per Chrome run) is seeded at the group's launch, and [`case`]
//! plays on that host with its own stub, each run showing its own chat alone; every check is named `E281: <its name>`.

use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::{chat_cells, Rig};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::kernel_fx;
use fantastic_e2e::mocks::{newest_message, Mock, Plan};
use fantastic_e2e::ui::chat::{drawn_expr, Chat, COMPOSER_COPY, COMPOSER_NOTED, NOTE_COMPOSER};
use fantastic_e2e::ui::{js, Ui, Q};
use fantastic_e2e::ui_registry::{self, Config, Driver, Run};
use fantastic_e2e::value::truthy;
use fantastic_e2e::webdriver::{self, WebKitGtk};
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::time::{Duration, Instant};

/// Its entry in the UI registry: its tag's runs are the runs of this case.
const TEST: &str = "E281_chat_long_text_badge_gone";

/// The question to the person: the chat's own `inquiry`, sent to itself (#1260).
const ASK: &str = r#"{"name":"send","arguments":{"routing":{"target_id":"chat_e281"},"type":"inquiry","text":"Which colour?","kind":"single","options":["red","blue"]}}"#;
const LEN: usize = 400;
/// The tool call the stub makes: the reply is the error naming this unknown verb, so the reply text holds a long unbroken token and a run of ═.
const TOOL: &str = r#"{"name":"send","arguments":{"routing":{"target_id":"chat_e281"},"type":"══════════════════════════════════════zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz"}}"#;

/// The chat of the run now going (a run makes its own chat: a deleted chat's history would come back under the same id).
static CHAT: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// How many times the stub was asked for the inquiry: the page's message reached the kernel.
static ASKED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn responder(req: &Value) -> (String, Plan) {
    let last = newest_message(req);
    if last.contains("RUNTOOL") {
        return (
            TOOL.replace("chat_e281", &CHAT.lock().expect("lock")),
            Plan::default(),
        );
    }
    if last.contains("zzzzzzzzzz") {
        return ("tool done".to_string(), Plan::default());
    }
    if last.contains("ask me") {
        ASKED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        return (
            ASK.replace("chat_e281", &CHAT.lock().expect("lock")),
            Plan::default(),
        );
    }
    if last.contains("long") {
        return (format!("{}", "y".repeat(LEN)), Plan::default());
    }
    if last.contains("ping") {
        return ("pong live".to_string(), Plan::default());
    }
    ("ok".to_string(), Plan::default())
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

async fn drive(
    rig: &Rig,
    pg: &Page,
    r: &mut Checks,
    info: &mut Map<String, Value>,
    tag: &str,
) -> Result<()> {
    *CHAT.lock().expect("lock") = format!("chat_e281_{tag}");
    let chat = Ui::new(pg).chat(0);
    if !chat.wait_drawn(30.0).await? {
        return Err(format!("the chat view never drew ({tag})").into());
    }
    chat.say(&format!("long {}", "x".repeat(LEN))).await?;
    until(
        pg,
        |g| {
            g["agent"].as_array().is_some_and(|a| {
                a.iter()
                    .any(|m| m.as_str().is_some_and(|t| t.starts_with("yyyy")))
            })
        },
        30.0,
    )
    .await?;
    // both bubbles drawn: the user's and the answer (the answer row can be read before its bubble is laid out)
    pg.until_fn(10.0, || async {
        Ok(chat.bubble_fit(LEN).await?["n"]
            .as_i64()
            .is_some_and(|n| n >= 2))
    })
    .await?;
    let fit = chat.bubble_fit(LEN).await?;
    info.insert(format!("E281: {tag} fit"), fit.clone());
    r.set(&format!("E281: {tag}: a) 400 unbroken characters in both bubbles stay inside the bubble and the column"), fit["n"].as_i64().is_some_and(|n| n >= 2) && fit["column_fits"] == json!(true) && fit["bubbles_fit"] == json!(true));

    // a tool call: its group, its `.call pre` and the column stay inside the column's width
    chat.say("RUNTOOL").await?;
    until(
        pg,
        |g| {
            g["agent"].as_array().is_some_and(|a| {
                a.iter()
                    .any(|m| m.as_str().is_some_and(|t| t.starts_with("tool done")))
            })
        },
        30.0,
    )
    .await?;
    // a closed group holds no text of its calls (#1520)
    pg.until_fn(20.0, || async {
        Ok(len_of(&chat.rows().await?["tools"]) > 0)
    })
    .await?;
    chat.open_tools().await?;
    pg.until_fn(20.0, || async {
        Ok(chat.tools_fit().await?["pres"]
            .as_i64()
            .is_some_and(|n| n > 0))
    })
    .await?;
    let tool = chat.tools_fit().await?;
    info.insert(format!("E281: {tag} tool_fit"), tool.clone());
    r.set(&format!("E281: {tag}: b) the tool call's group, `.call pre` and the column stay inside the column"), tool["pres"].as_i64().is_some_and(|n| n > 0) && tool["column_fits"] == json!(true) && tool["inside"] == json!(true));

    // c) the view is mounted again while an inquiry was just opened
    let asked_before = ASKED.load(std::sync::atomic::Ordering::SeqCst);
    chat.say("ask me").await?;
    // the message has left the page: a page that goes before that takes it along
    let left = fantastic_e2e::kernel_fx::until(std::time::Duration::from_secs(30), || async {
        Ok(ASKED.load(std::sync::atomic::Ordering::SeqCst) > asked_before)
    })
    .await?;
    if !left {
        return Err(format!("the message that asks never reached the model ({tag})").into());
    }
    pg.clear_logs();
    pg.open(&rig.url_of("canvas_root")).await?;
    if !chat.wait_drawn(30.0).await? {
        return Err("the chat view never drew again after the reload".into());
    }
    let asked = until(pg, |g| len_of(&g["inquiries"]) > 0, 30.0).await?;
    info.insert(
        format!("E281: {tag} asked"),
        json!({"inquiries": asked["inquiries"], "pill": asked["state"]["pill"]}),
    );
    r.set(&format!("E281: {tag}: c1) the mounted-again view draws the inquiry card and the state pill says it asks"), len_of(&asked["inquiries"]) == 1 && asked["state"]["pill"].as_str().is_some_and(|p| p.contains("asks")));
    let before = len_of(&asked["agent"]);
    chat.say("ping").await?;
    let live = until(
        pg,
        |g| {
            g["agent"].as_array().is_some_and(|a| {
                a.iter()
                    .any(|m| m.as_str().is_some_and(|t| t.contains("pong live")))
            })
        },
        30.0,
    )
    .await?;
    info.insert(
        format!("E281: {tag} live"),
        json!({"agent": live["agent"], "before": before}),
    );
    r.set(
        &format!("E281: {tag}: c2) the mounted-again view draws a later answer live"),
        len_of(&live["agent"]) > before,
    );
    let errs = page_errors(&pg.logs());
    info.insert(format!("E281: {tag} errors"), json!(errs));
    r.set(
        &format!("E281: {tag}: c3) the console holds no badge error"),
        !errs
            .iter()
            .any(|e| e.contains("badge") || e.contains("dataset")),
    );
    Ok(())
}

/// The page the composer is typed in: a Chrome page over CDP, or a WebKitGTK window over WebDriver.
enum Composer<'a> {
    Chrome(&'a Page, Chat<'a>),
    Gtk(&'a WebKitGtk),
}

/// A key a person presses in the composer.
#[derive(Clone, Copy)]
enum Key {
    NewLine,
    Back,
}

impl Composer<'_> {
    /// `body`, over the driver's prelude, in the page.
    async fn js(&self, step: &str, body: &str) -> Result<Value> {
        let expr = js::wrap(body);
        js::answer(
            step,
            match self {
                Self::Chrome(pg, _) => pg.js(&expr).await?,
                Self::Gtk(wk) => wk.js(&expr).await?,
            },
        )
    }

    async fn text(&self, text: &str) -> Result<()> {
        match self {
            Self::Chrome(pg, _) => pg
                .cdp("Input.insertText", json!({"text": text}))
                .await
                .map(|_| ()),
            Self::Gtk(wk) => {
                wk.type_into("type into the composer", &[Q::part("text")], text)
                    .await
            }
        }
    }

    async fn key(&self, key: Key) -> Result<()> {
        match (self, key) {
            (Self::Chrome(_, chat), Key::NewLine) => chat.key("Enter", true).await,
            (Self::Chrome(_, chat), Key::Back) => chat.key("Backspace", false).await,
            (Self::Gtk(_), Key::NewLine) => {
                self.text(&String::from_iter([
                    webdriver::SHIFT,
                    webdriver::ENTER,
                    webdriver::RELEASE,
                ]))
                .await
            }
            (Self::Gtk(_), Key::Back) => self.text(&webdriver::BACKSPACE.to_string()).await,
        }
    }

    /// The painted states since the last read, added to `seen`; the last one.
    async fn noted(&self, seen: &mut Vec<Value>) -> Result<Value> {
        let got = self.js("the composer's notes", COMPOSER_NOTED).await?;
        seen.extend(got.as_array().cloned().unwrap_or_default());
        Ok(seen.last().cloned().unwrap_or_default())
    }
}

/// The most keys a step presses to reach its line.
const KEYS: usize = 80;
/// The field's largest height, as its style says (px).
const TALLEST: i64 = 140;
/// The room under the letters of the field's last line, its padding and what its font leaves under them
/// (less than a line): a browser may leave it out of sight.
const UNDER: i64 = 12;

/// A message higher than the dialog, stored and answered: the conversation has an end to stay at.
async fn tall(rig: &Rig, id: &str) -> Result<()> {
    let text = (1..=60)
        .map(|n| format!("line {n}"))
        .collect::<Vec<_>>()
        .join("\n");
    let sent = rig
        .cell_call(
            id,
            json!({"type": "send", "client_id": "e281", "text": text}),
        )
        .await?;
    let Some(re) = sent["re"].as_i64() else {
        return Err(format!("{id}: the tall message was not stored: {sent}").into());
    };
    let answered = kernel_fx::until(Duration::from_secs(30), || async {
        let h = rig
            .cell_call(id, json!({"type": "history", "after": re}))
            .await?;
        Ok(h["rows"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|x| x["role"] == "assistant")))
    })
    .await?;
    if answered {
        Ok(())
    } else {
        Err(format!("{id}: the tall message was not answered").into())
    }
}

/// e) the composer grows and shrinks with its text and moves nothing else (#1365); the chat holds [`tall`]'s message.
async fn composer(
    at: &Composer<'_>,
    r: &mut Checks,
    info: &mut Map<String, Value>,
    tag: &str,
) -> Result<()> {
    at.js("watch the composer", NOTE_COMPOSER).await?;
    // the conversation drawn, at its end
    let (mut before, by) = (Vec::new(), Instant::now() + Duration::from_secs(30));
    let (first, still) = loop {
        let now = at.noted(&mut before).await?;
        let ok = now["room"].as_i64().is_some_and(|n| n > 200)
            && now["end"].as_i64().is_some_and(|n| n <= 1);
        if ok || Instant::now() > by {
            break (now, ok);
        }
    };
    let one = first["height"].as_i64().unwrap_or(0);
    info.insert(format!("E281: {tag} composer_first"), first);
    let (mut seen, mut last) = (Vec::new(), Value::Null);
    let height = |v: &Value| v["height"].as_i64().unwrap_or(one);
    if let Composer::Chrome(_, chat) = at {
        // the CDP keys go to the focused element; WebDriver's take it first
        chat.part("text")?.focus().await?;
    }
    // a second line by wrapping, and more of it
    let mut words = 0;
    while words < KEYS && height(&last) <= one {
        at.text("word ").await?;
        last = at.noted(&mut seen).await?;
        words += 1;
    }
    let two = height(&last);
    for _ in 0..3 {
        at.text("w").await?;
        at.noted(&mut seen).await?;
    }
    // a third by Shift+Enter
    at.key(Key::NewLine).await?;
    at.text("x").await?;
    last = at.noted(&mut seen).await?;
    let three = height(&last);
    // back to one line
    let mut backs = 0;
    while backs < KEYS && height(&last) > one {
        at.key(Key::Back).await?;
        last = at.noted(&mut seen).await?;
        backs += 1;
    }
    let shrunk = height(&last) == one;
    let n = |v: &Value, k: &str| v[k].as_i64().unwrap_or(i64::MAX);
    let bad = |pred: &dyn Fn(&Value) -> bool| {
        seen.iter()
            .filter(|v| pred(v))
            .take(4)
            .cloned()
            .collect::<Vec<_>>()
    };
    let text_moved = bad(&|v| n(v, "top") != 0 || n(v, "text") > height(v) + 1);
    let off_end = bad(&|v| n(v, "end") > 1);
    // above the largest height it scrolls to the line typed
    for _ in 0..9 {
        at.key(Key::NewLine).await?;
        at.text("y").await?;
    }
    let full = at.noted(&mut Vec::new()).await?;
    let copy = at
        .js("the composer's copy of its text", COMPOSER_COPY)
        .await?;
    info.insert(format!("E281: {tag} composer"), json!({"heights": [one, two, three], "words": words, "backs": backs, "states": seen.len(), "text_moved": text_moved, "off_end": off_end, "full": full, "copy": copy}));
    r.set(&format!("E281: {tag}: e1) the composer grows by a line at a wrap and at Shift+Enter, and shrinks back to one line"), still && one > 0 && two > one && three > two && shrunk);
    r.set(&format!("E281: {tag}: e2) in every painted frame of it the text stands at the top of a field as high as the text"), text_moved.is_empty());
    r.set(
        &format!("E281: {tag}: e3) in every painted frame of it the conversation stays at its end"),
        off_end.is_empty(),
    );
    r.set(
        &format!(
            "E281: {tag}: e4) above its largest height the composer scrolls to the line typed"
        ),
        n(&full, "height") == TALLEST
            && n(&full, "text") > TALLEST
            && n(&full, "text") - n(&full, "height") - n(&full, "top") <= UNDER
            && n(&full, "end") <= 1,
    );
    Ok(())
}

/// The webkit run: check e) alone, in a WebKitGTK window. A machine with no window (not Linux, no
/// driver or display) notes why; E88 is the probe that requires one.
async fn webkit(
    rig: &Rig,
    cfg: &Config,
    run: Run,
    id: &str,
    r: &mut Checks,
    info: &mut Map<String, Value>,
) -> Result<()> {
    let tag = run.name();
    let why = if cfg!(target_os = "linux") {
        webdriver::missing()
    } else {
        Some(format!(
            "WebKitGTK is Linux only (this is {})",
            std::env::consts::OS
        ))
    };
    if let Some(why) = why {
        info.insert(format!("E281: {tag} run"), json!(format!("not run: {why}")));
        return Ok(());
    }
    tall(rig, id).await?;
    let (w, h) = cfg.viewport(run);
    let mut wk = WebKitGtk::start(&rig.url_of("canvas_root"), w, h, &rig.art).await?;
    info.insert(format!("E281: {tag} ua"), json!(wk.ua));
    // the page opens in fit, on the list's first chat: spatial draws the one cell shown, this run's
    // chat, and the page loads again in it (as E88 does)
    let spatial = wk.js("(window.__before = true, localStorage.setItem('fantastic:canvas:canvas_root:view', 'spatial'), location.reload(), true)").await;
    let drawn = format!("!window.__before && {}", drawn_expr(id));
    let up = match spatial {
        Ok(_) => wk.until(&drawn, 30.0).await,
        Err(e) => Err(e),
    };
    let res = match up {
        Ok(true) => composer(&Composer::Gtk(&wk), r, info, tag).await,
        Ok(false) => Err(format!("the chat view never drew ({tag})").into()),
        Err(e) => Err(e),
    };
    wk.close().await;
    res
}

/// The runs of this case: the runs its registry tag lists (#926).
fn runs() -> Result<(ui_registry::Config, Vec<Run>)> {
    let (cfg, all) = ui_registry::load(&fantastic_e2e::repo_root())?;
    let runs = ui_registry::runs_of(&cfg, &all, TEST)?;
    Ok((cfg, runs))
}

/// The chats as records the group's launch seeds, each with its provider at the stub: one per
/// run (a run makes its own chat: a deleted chat's history would come back under the same id).
pub fn chats(stub: &Mock) -> Result<(Vec<Value>, Vec<(String, Value)>)> {
    let plug = json!({"handler_module": "vllm_backend.tools", "endpoint": stub.url(), "model": "stub", "context_window": 32768, "max_tokens": 4096, "kv_slots": 4, "kv_overflow": "evict"});
    let (_, runs) = runs()?;
    let ids: Vec<String> = runs
        .iter()
        .map(|run| format!("chat_e281_{}", run.name()))
        .collect();
    let at: Vec<(&str, [i64; 4])> = ids
        .iter()
        .map(|id| (id.as_str(), [300, 200, 440, 520]))
        .collect();
    Ok(chat_cells(&plug, &at))
}

/// The runs of this case on the group's host: each Chrome run opens the page at the viewport the registry gives it
/// (#926), the run's chat (seeded at launch) the only cell shown, and deleted after; each page closed with the origin's storage cleared. A run WebKitGTK drives holds check e) alone ([`webkit`]).
pub async fn case(
    rig: &mut Rig,
    stub: &Mock,
    r: &mut Checks,
    info: &mut Map<String, Value>,
) -> Result<()> {
    stub.set_script(responder);
    let (cfg, runs) = runs()?;
    for run in runs {
        let id = format!("chat_e281_{}", run.name());
        reset::hide_except(rig, "canvas_root", &[id.as_str()]).await?;
        if cfg.driver(run) == Driver::Webkitgtk {
            webkit(rig, &cfg, run, &id, r, info).await?;
        } else {
            let rp = rig.run_page(&cfg, run, &[]).await?;
            let mut res = drive(rig, &rp, r, info, run.name()).await;
            if res.is_ok() {
                res = tall(rig, &id).await;
            }
            if res.is_ok() {
                res = composer(
                    &Composer::Chrome(&rp, Ui::new(&rp).chat(0)),
                    r,
                    info,
                    run.name(),
                )
                .await;
            }
            reset::clear_page(rig, rp).await?;
            res?;
        }
        rig.page_call(
            "canvas_root",
            "canvas_root",
            json!({"type": "delete", "id": id}),
        )
        .await?;
    }
    r.set(
        "E281: d) the stub answered the passes",
        stub.pass_count() >= 5,
    );
    Ok(())
}
