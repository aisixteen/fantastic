//! E305 chat_markdown (#1353): Markdown and math drawn in a chat's message and in the preview of a Markdown file.
//!
//! Why whole product: the fonts and the formulas' stylesheet the binary serves, their rules inside a frame's shadow root, layout (what scrolls in what), a copy of a selection and the skins' colours exist only in a real browser page.
//!
//! The stub answers with [`TEXT`], in small pieces with time between them; the same text is a file the previewer shows.
//! a) while the answer is written it is drawn as it grows: a table, a formula and a code block before its last words, and a formula still open as its source;
//!    the code block keeps the words it has coloured while more of it comes (#1520);
//! b) the message is drawn: headings, emphasis, lists, a table, a link, a quote, highlighted code, a formula of each way to mark one, with the formula fonts loaded from the binary;
//! c) markup and a script in it are text and do not run;
//! d) a formula with a mistake, and what the page does not know, stand as they were written;
//! e) a wide table, formula and code line scroll inside the message, which stays inside its column;
//! f) a copy of the message gives its source, one of a part of it that part's;
//! g) each kind of text reads (a contrast of 4.5 and more) in the dark and in the light look;
//! h) the preview of the file draws the same.
//!
//! It runs once in each run its registry tag lists (wide, narrow, webkit; #926), the checks named by the run; the WebKitGTK
//! run opens the chat with the answer stored: a) is the Chrome runs' alone.
//!
//! Runs as a case of E280's group (#925): [`seeds`] (one chat per run, one file view) is seeded at the group's launch, and
//! [`case`] plays on that host with its own stub; every check is named `E305: <its name>`.

use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::{chat_cells, Rig};
use fantastic_e2e::capture::png;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::kernel_fx;
use fantastic_e2e::mocks::{Mock, Opts, Plan, Provider};
use fantastic_e2e::ui::chat::drawn_expr;
use fantastic_e2e::ui::{js, markdown, Ui, Q};
use fantastic_e2e::ui_registry::{self, Config, Driver, Run};
use fantastic_e2e::webdriver::{self, WebKitGtk};
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::time::Duration;

/// Its entry in the UI registry: its tag's runs are the runs of this case.
const TEST: &str = "E305_chat_markdown";
const CANVAS: &str = "canvas_root";
/// The file view, and the file it shows.
const VIEW: &str = "md_e305";
const FILE: &str = "heat.md";
const ASK: &str = "write about heat";

/// The answer, and the file: every kind the page draws, and what it leaves as written.
const TEXT: &str = r#"# Heat in a rod

The **heat equation** says how $u(x,t)$ *spreads*, with ~~no~~ one constant \(\alpha\):

$$
\frac{\partial u}{\partial t} = \alpha \frac{\partial^2 u}{\partial x^2}
$$

## Steps

1. Pick a grid with `dx`
2. Keep it small
   - or it blows up

- [x] derived
- [ ] tested

> A quote with a [link](https://example.com/heat).

| Scheme | Order | Stable for | Cost per step | Remarks |
|:--|:-:|--:|---|---|
| ExplicitEulerForwardInTime | 1 | $\alpha\,dt \le dx^2/2$ | $O(n)$ | simple |
| CrankNicolsonAverageOfBoth | 2 | always | $O(n)$ | TridiagonalSolveInEverySingleStep |

```python
def step(u, r):  # one step of the explicit scheme, written on one line that is wide on purpose
    return u[1:-1] + r * (u[2:] - 2 * u[1:-1] + u[:-2])
```

\[ f(x) = a_0 + a_1 x + a_2 x^2 + a_3 x^3 + a_4 x^4 + a_5 x^5 + a_6 x^6 + a_7 x^7 + a_8 x^8 + a_9 x^9 + a_{10} x^{10} + a_{11} x^{11} \]

A mistake: $\frac{a}$, a price of $5, ==marked==, a note[^1].

<b>bold</b> <script>window.__ran = 1</script> <img src="x" onerror="window.__ran = 2">

The last words."#;

/// What is made of [`TEXT`]: at least so many of each kind (`wrong` and `foreign` exactly).
const MADE: [(&str, i64); 13] = [("heading", 2), ("strong", 1), ("em", 1), ("del", 1), ("item", 5), ("task", 2), ("quote", 1), ("link", 1), ("row", 3), ("pre", 1), ("colored", 5), ("math", 7), ("block", 2)];
/// What stays in the words as it was written.
const AS_WRITTEN: [&str; 4] = ["$\\frac{a}$", "a price of $5", "==marked==", "a note[^1]"];
const MARKUP: &str = "<b>bold</b> <script>window.__ran = 1</script> <img src=\"x\" onerror=\"window.__ran = 2\">";
/// The least contrast of a text a person reads (WCAG AA).
const READS: f64 = 4.5;

fn responder(_: &Value) -> (String, Plan) {
    (format!("{TEXT}"), Plan::default())
}

/// The case's stub: a stream in small pieces with time between them, so the page draws the answer as it grows.
pub async fn stub() -> Result<Mock> {
    Mock::start_with(Provider::Vllm, "stub", Opts { frame_chars: 40, gap: Duration::from_millis(60), ..Opts::default() }).await
}

fn chat_of(run: Run) -> String {
    format!("chat_e305_{}", run.name())
}

/// The runs of this case: the runs its registry tag lists (#926).
fn runs() -> Result<(Config, Vec<Run>)> {
    let (cfg, all) = ui_registry::load(&fantastic_e2e::repo_root())?;
    let runs = ui_registry::runs_of(&cfg, &all, TEST)?;
    Ok((cfg, runs))
}

/// The chats (one per run: a deleted chat's history would come back under its id) and the file view, as records.
pub fn seeds(stub: &Mock) -> Result<(Vec<Value>, Vec<(String, Value)>)> {
    let plug = json!({"handler_module": "vllm_backend.tools", "endpoint": stub.url(), "model": "stub", "context_window": 32768, "max_tokens": 4096, "kv_slots": 4, "kv_overflow": "evict"});
    let ids: Vec<String> = runs()?.1.into_iter().map(chat_of).collect();
    let at: Vec<(&str, [i64; 4])> = ids.iter().map(|id| (id.as_str(), [40, 40, 520, 700])).collect();
    let (mut cells, agents) = chat_cells(&plug, &at);
    cells.push(json!({"id": VIEW, "handler_module": "file_bridge.tools", "display_name": "Heat", "view": "file", "bridge": "files", "path": FILE,
        "can": {"files": {"call": ["list", "read", "watch_path", "unwatch_path"]}}, "x": 40, "y": 40, "w": 520, "h": 700}));
    Ok((cells, agents))
}

/// The page: a Chrome page over CDP, or a WebKitGTK window over WebDriver.
enum At<'a> {
    Chrome(&'a Page),
    Gtk(&'a WebKitGtk),
}

impl At<'_> {
    /// `body`, over the driver's prelude, in the page.
    async fn js(&self, step: &str, body: &str) -> Result<Value> {
        let expr = js::wrap(body);
        js::answer(step, match self {
            Self::Chrome(pg) => pg.js(&expr).await?,
            Self::Gtk(wk) => wk.js(&expr).await?,
        })
    }

    /// The last value of `body` once `ok` holds of it, within `secs`.
    async fn until(&self, step: &str, body: &str, secs: u64, ok: impl Fn(&Value) -> bool) -> Result<Value> {
        let last = std::sync::Mutex::new(Value::Null);
        kernel_fx::until(Duration::from_secs(secs), || async {
            let now = self.js(step, body).await?;
            let done = ok(&now);
            *last.lock().expect("lock") = now;
            Ok(done)
        })
        .await?;
        Ok(last.into_inner().expect("lock"))
    }

    /// The picture of the page, for the person who reads the run.
    async fn picture(&self, rig: &Rig, name: &str) -> Result<()> {
        let png = match self {
            Self::Chrome(pg) => png::base64(pg.cdp("Page.captureScreenshot", json!({"format": "png"})).await?["data"].as_str().unwrap_or_default())?,
            Self::Gtk(wk) => wk.screenshot().await?,
        };
        Ok(std::fs::write(rig.art.join(format!("E305-{name}.png")), png)?)
    }
}

/// Whether the text is drawn to its last words and nothing after them (the answer has settled), its formula fonts loaded.
fn whole(v: &Value) -> bool {
    v["text"].as_str().is_some_and(|t| t.ends_with("The last words.")) && v["fonts"].as_u64().is_some_and(|n| n >= 2)
}

/// What the page draws while the answer is written: its open formula, its code block with one line of it, and near its end every kind of text.
const PARTS: [&str; 3] = ["$$\n\\frac", "def step(u, r):", "a note[^1]."];
const KINDS: [&str; 4] = ["math", "items", "tables", "code"];

/// The states of `seen` before the answer's last words.
fn early(seen: &Value) -> Vec<&Value> {
    seen.as_array().into_iter().flatten().filter(|s| s["text"].as_str().is_some_and(|t| !t.contains("The last"))).collect()
}

/// Was the open formula drawn as its source?
fn open_formula(seen: &Value) -> bool {
    early(seen).iter().any(|s| s["text"].as_str().is_some_and(|t| t.contains(PARTS[0])))
}

/// Was each kind of text drawn before the last words?
fn every_kind(seen: &Value) -> bool {
    KINDS.iter().all(|k| early(seen).iter().any(|s| s[*k].as_u64().is_some_and(|n| n > 0)))
}

/// The states of `seen` with the code block's first statement whole in them, before the answer's last words.
fn coded(seen: &Value) -> Vec<&Value> {
    early(seen).into_iter().filter(|s| s["text"].as_str().is_some_and(|t| t.contains(PARTS[1]))).collect()
}

/// Was the code block drawn before its last line, with coloured words in it?
fn open_code(seen: &Value) -> bool {
    coded(seen).iter().any(|s| s["word"].as_u64().is_some() && s["text"].as_str().is_some_and(|t| !t.contains("u[:-2]")))
}

/// a) the answer drawn while it is written, on a Chrome page. Its stream stands at each of [`PARTS`] until the page drew
/// it: a busy page draws several frames at once, and a state it never drew cannot be seen.
async fn grows(pg: &Page, stub: &Mock, r: &mut Checks, info: &mut Map<String, Value>, tag: &str) -> Result<()> {
    let (ui, at) = (Ui::new(pg), At::Chrome(pg));
    let chat = ui.chat(0);
    if !chat.wait_drawn(30.0).await? {
        return Err(format!("the chat view never drew ({tag})").into());
    }
    at.js("watch the answer", &markdown::watch()).await?;
    let [formula, code, end] = stub.hold_at(TEXT, PARTS);
    chat.say(ASK).await?;
    at.until("the open formula", markdown::GROWN, 60, open_formula).await?;
    formula.notify_one();
    at.until("the open code block", markdown::GROWN, 60, open_code).await?;
    code.notify_one();
    at.until("every kind, and more of the code block, before the end", markdown::GROWN, 60, |v| every_kind(v) && coded(v).len() >= 2).await?;
    end.notify_one();
    at.until("the whole answer", &markdown::drawn(&markdown::in_chat()), 60, whole).await?;
    let seen = at.js("the answer as it grew", markdown::GROWN).await?;
    let (n, before, open) = (seen.as_array().map_or(0, Vec::len), early(&seen), open_formula(&seen));
    info.insert(format!("E305: {tag} grown"), json!({"states": n, "early": before.len(), "open": open, "last": before.last()}));
    r.set(&format!("E305: {tag}: a) the answer is drawn as it is written: a formula, a list, a table and code before its last words, an open formula as its source"), before.len() >= PARTS.len() && open && every_kind(&seen));
    let coded = coded(&seen);
    r.set(&format!("E305: {tag}: a) the code block keeps its first coloured word, the same node, while more of it comes"), open_code(&seen) && coded.len() >= 2 && coded.iter().all(|s| s["word"] == coded[0]["word"]));
    Ok(())
}

/// b) to e) of the text `path` reaches, drawn whole.
async fn drawn(at: &At<'_>, path: &[Q], r: &mut Checks, info: &mut Map<String, Value>, name: &str) -> Result<()> {
    let got = at.until("the text drawn", &markdown::drawn(path), 40, whole).await?;
    info.insert(format!("E305: {name} drawn"), got.clone());
    let (made, text) = (&got["made"], got["text"].as_str().unwrap_or_default());
    let styled = got["styled"].as_str().is_some_and(|f| f.contains("KaTeX_Main"));
    r.set(&format!("E305: {name}: b) every kind of Markdown and formula is drawn, in the formulas' own fonts"), whole(&got) && styled && MADE.iter().all(|(k, n)| made[*k].as_i64().is_some_and(|m| m >= *n)));
    r.set(&format!("E305: {name}: c) markup and a script in the text are text and do not run"), text.contains(MARKUP) && made["foreign"] == json!(0) && got["ran"].is_null());
    r.set(&format!("E305: {name}: d) a wrong formula and what the page does not know stand as written"), made["wrong"] == json!(1) && AS_WRITTEN.iter().all(|t| text.contains(t)));
    let wide = got["wide"].as_array().cloned().unwrap_or_default();
    let inside = got["out"].as_object().is_some_and(|o| o.len() == 3 && o.values().all(|v| v.as_i64().is_some_and(|px| px <= 0)));
    r.set(&format!("E305: {name}: e) the wide table, formula and code line scroll inside the text, which fits its place"), wide.len() == 3 && inside && got["column"] == json!(true));
    Ok(())
}

/// f) a copy of the message and of a part of it.
async fn copies(at: &At<'_>, path: &[Q], r: &mut Checks, info: &mut Map<String, Value>, tag: &str) -> Result<()> {
    let mut got = Vec::new();
    for all in [true, false] {
        got.push(match at {
            At::Chrome(pg) => {
                at.js("select the text", &markdown::copy(path, all, true)).await?;
                let key = |typ: &str| json!({"type": typ, "key": "c", "code": "KeyC", "windowsVirtualKeyCode": 67, "modifiers": 2, "commands": if typ == "keyDown" { json!(["copy"]) } else { json!([]) }});
                pg.cdp("Input.dispatchKeyEvent", key("keyDown")).await?;
                pg.cdp("Input.dispatchKeyEvent", key("keyUp")).await?;
                at.until("the copy", markdown::COPIED, 10, |v| !v.is_null()).await?
            }
            At::Gtk(_) => at.js("copy the text", &markdown::copy(path, all, false)).await?,
        });
    }
    info.insert(format!("E305: {tag} copied"), json!(got));
    r.set(&format!("E305: {tag}: f) a copy of the message is its source, a copy of a part of it that part's"), got[0] == json!(TEXT) && got[1] == json!("**heat equation** says how $u(x,t)$"));
    Ok(())
}

/// g) the contrast of each kind of text under a dark and a light skin.
async fn reads(rig: &Rig, at: &At<'_>, path: &[Q], r: &mut Checks, info: &mut Map<String, Value>, tag: &str) -> Result<()> {
    let mut ok = true;
    for skin in ["day", "dark"] {
        let set = rig.page_call(CANVAS, "kernel", json!({"type": "update_agent", "id": "skin", "skin": skin})).await?;
        if let Some(e) = set.get("error") {
            return Err(format!("the skin {skin}: {e}").into());
        }
        at.until("the skin", "document.documentElement.dataset.skin ?? null", 10, |v| v == skin).await?;
        let reads = |v: &Value| v.as_object().is_some_and(|m| m.len() == 10 && m.values().all(|x| x.as_f64().is_some_and(|x| x >= READS)));
        // a frame takes the new skin a moment after the page's root names it
        let got = at.until("the contrast", &markdown::contrast(path), 10, reads).await?;
        ok &= reads(&got);
        info.insert(format!("E305: {tag} {skin}"), got);
        at.picture(rig, &format!("{}-{skin}", tag.replace([' ', ':', '\'', ')'], ""))).await?;
    }
    r.set(&format!("E305: {tag}: g) every kind of text reads in the light and the dark look"), ok);
    Ok(())
}

/// b) to h) on a page that shows the run's chat, answered; then the file view is the only cell shown.
async fn look(rig: &Rig, at: &At<'_>, r: &mut Checks, info: &mut Map<String, Value>, tag: &str) -> Result<()> {
    let chat = markdown::in_chat();
    drawn(at, &chat, r, info, tag).await?;
    copies(at, &chat, r, info, tag).await?;
    reads(rig, at, &chat, r, info, tag).await?;
    reset::hide_except(rig, CANVAS, &[VIEW]).await?;
    let (file, tag) = (markdown::in_preview(), format!("{tag}: h) the file's preview"));
    drawn(at, &file, r, info, &tag).await?;
    reads(rig, at, &file, r, info, &tag).await
}

/// The webkit run: the answer is stored first, then a WebKitGTK window shows it. A machine with no window (not Linux, no
/// driver or display) notes why; E88 is the probe that requires one.
async fn webkit(rig: &Rig, cfg: &Config, run: Run, id: &str, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let tag = run.name();
    let why = if cfg!(target_os = "linux") { webdriver::missing() } else { Some(format!("WebKitGTK is Linux only (this is {})", std::env::consts::OS)) };
    if let Some(why) = why {
        info.insert(format!("E305: {tag} run"), json!(format!("not run: {why}")));
        return Ok(());
    }
    let sent = rig.cell_call(id, json!({"type": "send", "client_id": "e305", "text": ASK})).await?;
    let Some(re) = sent["re"].as_i64() else {
        return Err(format!("{id}: the question was not stored: {sent}").into());
    };
    let answered = kernel_fx::until(Duration::from_secs(60), || async {
        let h = rig.cell_call(id, json!({"type": "history", "after": re})).await?;
        Ok(h["rows"].as_array().is_some_and(|rows| rows.iter().any(|x| x["role"] == "assistant")))
    })
    .await?;
    if !answered {
        return Err(format!("{id}: the question was not answered").into());
    }
    let (w, h) = cfg.viewport(run);
    let mut wk = WebKitGtk::start(&rig.url_of(CANVAS), w, h, &rig.art).await?;
    // the page opens in fit, on the list's first chat: spatial draws the one cell shown, and the page loads again in it (as E88 does)
    let spatial = wk.js(&format!("(window.__before = true, localStorage.setItem('fantastic:canvas:{CANVAS}:view', 'spatial'), location.reload(), true)")).await;
    let up = match spatial {
        Ok(_) => wk.until(&format!("!window.__before && {}", drawn_expr(id)), 30.0).await,
        Err(e) => Err(e),
    };
    let res = match up {
        Ok(true) => look(rig, &At::Gtk(&wk), r, info, tag).await,
        Ok(false) => Err(format!("the chat view never drew ({tag})").into()),
        Err(e) => Err(e),
    };
    wk.close().await;
    res
}

/// The runs of this case on the group's host, each with its own chat, then the file view, the only cell shown; the canvas's skin is
/// the launch's again after them.
pub async fn case(rig: &mut Rig, stub: &Mock, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    stub.set_script(responder);
    std::fs::write(rig.proj.join(FILE), TEXT)?;
    let skin = rig.page_call(CANVAS, "skin", json!({"type": "reflect"})).await?["skin"].clone();
    let (cfg, runs) = runs()?;
    for run in runs {
        let id = chat_of(run);
        reset::hide_except(rig, CANVAS, &[id.as_str()]).await?;
        if cfg.driver(run) == Driver::Webkitgtk {
            webkit(rig, &cfg, run, &id, r, info).await?;
        } else {
            let rp = rig.run_page(&cfg, run, &[]).await?;
            let mut res = grows(&rp, stub, r, info, run.name()).await;
            if res.is_ok() {
                res = look(rig, &At::Chrome(&rp), r, info, run.name()).await;
            }
            let errs = page_errors(&rp.logs());
            info.insert(format!("E305: {} errors", run.name()), json!(errs));
            reset::clear_page(rig, rp).await?;
            res?;
            r.set(&format!("E305: {}: i) no page error", run.name()), errs.is_empty());
        }
        let back = rig.page_call(CANVAS, "kernel", json!({"type": "update_agent", "id": "skin", "skin": skin})).await?;
        if let Some(e) = back.get("error") {
            return Err(format!("the launch's skin: {e}").into());
        }
        rig.page_call(CANVAS, CANVAS, json!({"type": "delete", "id": id})).await?;
    }
    Ok(())
}
