//! E307 chat_files (#1374): the files an agent's answer names open from the chat, with a way back.
//!
//! Why whole product: where a file opens (beside the chat or in its place) is layout; the small pictures are read through a
//! file view of the real canvas and drawn by the browser; Back is the browser's own history; the buttons exist only for
//! what the host's file agent lists.
//!
//! The stub answers with [`text`]: paths of files that are in the project (full, relative, in a code span, in a code
//! block with a line), a folder, a file that is not there and a path outside the project.
//! a) while the answer is written there is no button;
//! b) the finished answer has an Open button at each path that is there and none at the others, and a card of its files
//!    with the picture files as small pictures;
//! c) the card out of view holds no picture;
//! d) a click opens the picture: beside the chat in the wide runs, in its place in the narrow one;
//! e) next and previous go through the card's files: a picture, a PDF, a Markdown file;
//! f) the preview's Back shows the chat at the same place with its draft, and leaves the browser's history off the
//!    file's entry;
//! g) the browser's own Back does the same;
//! h) a file deleted since the answer says so in the preview, and Back still works;
//! i) a reload with a file open leaves no file open and the history off the file's entry; the buttons are there again;
//! j) a folder's button shows the folder in the page's file list;
//! l) a path written with a line opens the file at that line;
//! n) in columns, another cell that comes to the page and goes leaves the chat where the reader scrolled it (#1470);
//! m) the kernel restarted under the open page: the answer's Open button still opens the file, as it is on the disk now
//!    (it is written again while the kernel is down).
//!
//! It runs once in each run its registry tag lists (wide, narrow, webkit; #926), the checks named by the run; the WebKitGTK
//! run opens the chat with the answer stored: a) is the Chrome runs' alone.
//!
//! Runs as a case of E280's group (#925): [`seeds`] (one chat per run) is seeded at the group's launch, and [`case`]
//! plays on that host with its own stub; every check is named `E307: <its name>`. It restarts the host (m), so the group
//! runs it last.

use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::resume;
use fantastic_e2e::browser::rig::{chat_cells, Rig};
use fantastic_e2e::capture::png;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::kernel_fx;
use fantastic_e2e::mocks::{Mock, Opts, Plan, Provider};
use fantastic_e2e::ui::chat::drawn_expr;
use fantastic_e2e::ui::files::{self, STATE};
use fantastic_e2e::ui::{js, Ui};
use fantastic_e2e::ui_registry::{self, Config, Driver, Run};
use fantastic_e2e::webdriver::{self, WebKitGtk};
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::sync::OnceLock;
use std::time::Duration;

/// Its entry in the UI registry: its tag's runs are the runs of this case.
const TEST: &str = "E307_chat_files";
const CANVAS: &str = "canvas_root";
const ASK: &str = "what did you make";
const DRAFT: &str = "half a thought";
const LAST: &str = "The last words.";
/// Where the chat is scrolled to before a file is opened: not its end.
const PLACE: i64 = 30;
/// The line the answer names in `src/run.py`, and how many that file has: far enough that the line is not in view at its top.
const LINE: usize = 120;
const LINES: usize = 200;
/// A 1x1 PNG.
const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
const PDF: &str = "%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 200]>>endobj\ntrailer<</Root 1 0 R>>\n%%EOF\n";

/// The answer, once the project's folder is known.
static TEXT: OnceLock<String> = OnceLock::new();

/// The answer for a project at `root`: long enough to scroll.
fn text(root: &str) -> String {
    let lines: Vec<String> = (1..=60).map(|i| format!("- line {i}")).collect();
    format!(
        "Done. The plots are {root}/plots/loss.png and `plots/acc.png`, the report is ./report.pdf and the notes are ./notes.md. The folder {root}/out holds the rest.\n\nNot there: {root}/plots/missing.png, and /tmp/e307-outside/x.png is outside.\n\n```\nTraceback: src/run.py:{LINE}\n```\n\n{}\n\n{LAST}",
        lines.join("\n")
    )
}

/// The Open buttons of the answer, in order: the words of each and the project path it opens.
fn opens(acc: bool) -> Value {
    let mut all = vec![json!(["Open", "plots/loss.png"])];
    if acc {
        all.push(json!(["Open", "plots/acc.png"]));
    }
    all.extend([json!(["Open", "report.pdf"]), json!(["Open", "notes.md"]), json!(["Open", "out"]), json!([format!("Open: run.py:{LINE}"), "src/run.py"])]);
    json!(all)
}

/// `src/run.py`: its first line `first`, its line [`LINE`] the one the answer names.
fn run_py(first: &str) -> String {
    (1..=LINES)
        .map(|i| match i {
            1 => format!("{first}\n"),
            LINE => "raise SystemExit(1)\n".to_string(),
            _ => format!("n = {i}\n"),
        })
        .collect()
}

fn responder(_: &Value) -> (String, Plan) {
    (format!("{}", TEXT.get().map_or("", String::as_str)), Plan::default())
}

/// The case's stub: a stream in small pieces with time between them, so the page draws the answer as it grows.
pub async fn stub() -> Result<Mock> {
    Mock::start_with(Provider::Vllm, "stub", Opts { frame_chars: 40, gap: Duration::from_millis(120), ..Opts::default() }).await
}

fn chat_of(run: Run) -> String {
    format!("chat_e307_{}", run.name())
}

/// The runs of this case: the runs its registry tag lists (#926).
fn runs() -> Result<(Config, Vec<Run>)> {
    let (cfg, all) = ui_registry::load(&fantastic_e2e::repo_root())?;
    let runs = ui_registry::runs_of(&cfg, &all, TEST)?;
    Ok((cfg, runs))
}

/// The chats (one per run: a deleted chat's history would come back under its id), as records.
pub fn seeds(stub: &Mock) -> Result<(Vec<Value>, Vec<(String, Value)>)> {
    let plug = json!({"handler_module": "vllm_backend.tools", "endpoint": stub.url(), "model": "stub", "context_window": 32768, "max_tokens": 4096, "kv_slots": 4, "kv_overflow": "evict"});
    let ids: Vec<String> = runs()?.1.into_iter().map(chat_of).collect();
    let at: Vec<(&str, [i64; 4])> = ids.iter().map(|id| (id.as_str(), [40, 40, 520, 700])).collect();
    Ok(chat_cells(&plug, &at))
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

    /// What the page shows ([`STATE`]) once `ok` holds of it, within 30 s; the step's error names what it showed last.
    async fn shows(&self, step: &str, ok: impl Fn(&Value) -> bool) -> Result<Value> {
        let last = std::sync::Mutex::new(Value::Null);
        let done = kernel_fx::until(Duration::from_secs(30), || async {
            let now = self.js(step, STATE).await?;
            let done = ok(&now);
            *last.lock().expect("lock") = now;
            Ok(done)
        })
        .await?;
        let last = last.into_inner().expect("lock");
        if done {
            Ok(last)
        } else {
            Err(format!("`{step}` never came; the page shows {last}").into())
        }
    }

    /// A click on the `n`th element of part `part` that is drawn, where a click lands on it.
    async fn click(&self, part: &str, n: usize) -> Result<()> {
        let body = files::click(part, n);
        self.js(&format!("click {part} #{n}"), &body).await.map(|_| ())
    }

    /// The picture of the page, for the person who reads the run.
    async fn picture(&self, rig: &Rig, name: &str) -> Result<()> {
        let png = match self {
            Self::Chrome(pg) => png::base64(pg.cdp("Page.captureScreenshot", json!({"format": "png"})).await?["data"].as_str().unwrap_or_default())?,
            Self::Gtk(wk) => wk.screenshot().await?,
        };
        Ok(std::fs::write(rig.art.join(format!("E307-{name}.png")), png)?)
    }
}

fn name_is(v: &Value, name: &str) -> bool {
    v["file"]["name"].as_str().is_some_and(|n| n.contains(name))
}

/// `src/run.py` is open and its line [`LINE`] is in view, its first one not.
fn at_line(v: &Value) -> bool {
    let line = |i: usize| v["file"]["lines"][i].as_f64().unwrap_or(f64::NAN);
    name_is(v, "run.py") && line(0) > 1.0 && line(0) <= LINE as f64 && line(1) >= LINE as f64
}

fn closed(v: &Value) -> bool {
    v["file"].is_null() && v["chat"]["seen"] == json!(true)
}

/// The page in fit (the page's own default; the rig's pages start in the free canvas), showing the run's chat with its answer whole.
async fn fit(at: &At<'_>, tag: &str) -> Result<Value> {
    at.js("fit", &format!("(window.__before = true, localStorage.setItem('fantastic:canvas:{CANVAS}:view', 'fit'), location.reload(), true)")).await?;
    kernel_fx::until(Duration::from_secs(30), || async { Ok(at.js("the page again", files::PAGE_AGAIN).await.is_ok_and(|v| v == json!(true))) }).await?;
    at.shows(&format!("the answer in fit ({tag})"), |v| v["answer"].as_str().is_some_and(|t| t.ends_with(LAST)) && v["opens"].as_array().is_some_and(|o| o.len() == 6) && v["card"].as_array().is_some_and(|c| c.len() == 5)).await
}

/// b) to j) and l) to n) on a page that shows the run's chat, answered. m) restarts the host.
async fn play(rig: &mut Rig, at: &At<'_>, r: &mut Checks, info: &mut Map<String, Value>, tag: &str) -> Result<()> {
    let name = |what: &str| format!("E307: {tag}: {what}");
    let wide = tag != "narrow";
    let before = fit(at, tag).await?;
    // what stands on the free canvas before any file is opened (for o)
    let mut stood = Value::Null;
    if wide {
        at.click("view:spatial", 0).await?;
        at.shows("the chat on the free canvas", |v| v["chat"]["seen"] == json!(true)).await?;
        stood = at.js("the cells of the free canvas", files::CELLS).await?;
        at.click("view:fit", 0).await?;
        at.shows("the chat in fit, no file opened yet", |v| closed(v) && v["answer"].as_str().is_some_and(|t| t.ends_with(LAST)) && v["card"].as_array().is_some_and(|c| c.len() == 5)).await?;
    }
    // b) the buttons and the card; the card is in view at the end of the answer
    let got = at.shows("the small pictures", |v| v["drawn"] == json!(2)).await.unwrap_or(before);
    info.insert(name("answered"), got.clone());
    r.set(&name("b) an Open button at each path that is there, none at a missing or an outside one; a card of the files, its pictures small"), got["opens"] == opens(true) && got["card"] == json!(["plots/loss.png", "plots/acc.png", "report.pdf", "notes.md", "src/run.py"]) && got["drawn"] == json!(2) && got["thumbs"] == json!(2));
    at.picture(rig, &format!("{tag}-card")).await?;
    // c) scrolled up, the card is out of view: its pictures go; the chat stands at PLACE with a draft
    at.js("scroll up, type a draft", &files::place_and_draft(PLACE, DRAFT)).await?;
    let up = at.shows("the card out of view", |v| v["thumbs"] == json!(0) && v["chat"]["top"] == json!(PLACE)).await?;
    r.set(&name("c) the card out of view holds no picture"), up["thumbs"] == json!(0));
    let alone = up["chat"]["box"]["w"].as_f64().unwrap_or(0.0);
    // d) the first Open: the picture, beside the chat or in its place
    at.click("file-open", 0).await?;
    let pic = at.shows("the picture opened", |v| name_is(v, "loss.png") && v["file"]["img"] == json!(true)).await?;
    info.insert(name("opened"), pic.clone());
    at.picture(rig, &format!("{tag}-opened")).await?;
    let (chat, file) = (&pic["chat"], &pic["file"]);
    let (cw, cx, fx) = (chat["box"]["w"].as_f64().unwrap_or(0.0), chat["box"]["x"].as_f64().unwrap_or(0.0), file["box"]["x"].as_f64().unwrap_or(-1.0));
    let placed = if wide { chat["seen"] == json!(true) && cw < alone * 0.6 && fx >= cx + cw - 2.0 } else { chat["seen"] == json!(false) };
    r.set(&name(if wide { "d) the file opens beside the chat: the chat keeps the left half" } else { "d) the file opens in the chat's place" }), placed && file["pos"] == json!("1 of 5") && pic["entry"] == json!(true));
    // e) next, next, next, previous
    let mut walked = Vec::new();
    for (part, want) in [("preview.next", "acc.png"), ("preview.next", "report.pdf"), ("preview.next", "notes.md"), ("preview.prev", "report.pdf")] {
        at.click(part, 0).await?;
        let v = at.shows(&format!("{want} after {part}"), |v| name_is(v, want) && (v["file"]["img"] == json!(true) || v["file"]["pdf"] == json!(true) || v["file"]["md"] == json!(true))).await?;
        walked.push(json!([v["file"]["pos"], v["file"]["img"], v["file"]["pdf"], v["file"]["md"], v["entry"], v["len"]]));
    }
    info.insert(name("walked"), json!(walked));
    let len = &pic["len"];
    r.set(&name("e) next and previous go through the card's files: a picture, a PDF, a Markdown file, with one history entry for all"), json!(walked) == json!([["2 of 5", true, false, false, true, len], ["3 of 5", false, true, false, true, len], ["4 of 5", false, false, true, true, len], ["3 of 5", false, true, false, true, len]]));
    // f) the preview's Back
    at.click("preview.back", 0).await?;
    let back = at.shows("the chat after Back", |v| closed(v) && v["entry"] == json!(false)).await?;
    info.insert(name("back"), back.clone());
    let same = |v: &Value| (v["chat"]["top"].as_i64().unwrap_or(-99) - PLACE).abs() <= 2 && v["draft"] == json!(DRAFT) && (v["chat"]["box"]["w"].as_f64().unwrap_or(0.0) - alone).abs() <= 2.0;
    r.set(&name("f) Back in the preview: the chat at the same place, its draft kept, the history off the file's entry"), same(&back) && back["entry"] == json!(false));
    // g) the browser's own Back
    at.click("file-open", 1).await?;
    at.shows("the second picture opened", |v| name_is(v, "acc.png") && v["entry"] == json!(true)).await?;
    at.js("the browser's Back", "(history.back(), true)").await?;
    let own = at.shows("the chat after the browser's Back", |v| closed(v) && v["entry"] == json!(false)).await?;
    r.set(&name("g) the browser's own Back closes the file the same way"), same(&own) && own["entry"] == json!(false));
    // n) in columns another cell comes to the page and goes: the columns are built again (a phone's page has no such switch)
    if wide {
        let id = format!("chat_e307_{tag}");
        let other = format!("e307_other_{tag}");
        let in_col = |id: String, on: bool| async move { kernel_fx::until(Duration::from_secs(30), || async { Ok(at.js("the columns", &files::in_columns(&id)).await? == json!(on)) }).await };
        at.click("view:col", 0).await?;
        let mut ok = in_col(id, true).await?;
        at.shows("the chat in its column", |v| v["chat"]["seen"] == json!(true) && v["answer"].as_str().is_some_and(|t| t.ends_with(LAST)) && v["opens"].as_array().is_some_and(|o| o.len() == 6)).await?;
        at.js("scroll the column", &files::place(PLACE)).await?;
        rig.page_call(CANVAS, "kernel", json!({"type": "create_agent", "handler_module": "view_group.tools", "parent_id": CANVAS, "id": other})).await?;
        ok &= in_col(other.clone(), true).await?;
        let beside = at.js("the chat beside the other cell", STATE).await?;
        rig.page_call(CANVAS, "kernel", json!({"type": "delete_agent", "id": other})).await?;
        ok &= in_col(other, false).await?;
        let left = at.js("the chat left alone", STATE).await?;
        info.insert(name("another cell"), json!([ok, beside["chat"], left["chat"]]));
        r.set(&name("n) in columns another cell comes and goes: the chat stays at its place"), ok && [&beside, &left].iter().all(|v| (v["chat"]["top"].as_i64().unwrap_or(-99) - PLACE).abs() <= 2));
        at.click("view:fit", 0).await?;
        at.shows("the chat in fit again", |v| closed(v) && v["answer"].as_str().is_some_and(|t| t.ends_with(LAST)) && v["opens"].as_array().is_some_and(|o| o.len() == 6)).await?;
        at.js("scroll back", &files::place(PLACE)).await?;
    }
    // o) what was opened and closed in One is no cell of the free canvas (#1515)
    if wide {
        at.click("view:spatial", 0).await?;
        let last = std::sync::Mutex::new(Value::Null);
        let only = kernel_fx::until(Duration::from_secs(10), || async {
            let now = at.js("the cells of the free canvas", files::CELLS).await?;
            let done = now == stood;
            *last.lock().expect("lock") = now;
            Ok(done)
        })
        .await?;
        info.insert(name("cells"), json!([stood, last.into_inner().expect("lock")]));
        at.picture(rig, &format!("{tag}-free")).await?;
        r.set(&name("o) the files opened and closed in One are no cells of the free canvas"), only);
        at.click("view:fit", 0).await?;
        at.shows("the chat in fit after the free canvas", |v| closed(v) && v["answer"].as_str().is_some_and(|t| t.ends_with(LAST)) && v["opens"].as_array().is_some_and(|o| o.len() == 6)).await?;
        at.js("scroll back", &files::place(PLACE)).await?;
    }
    // l) the path in the code block is written with a line
    at.js("the code block in view", &files::into_view("file-open", 5)).await?;
    at.click("file-open", 5).await?;
    let line = at.shows("the file at its line", at_line).await;
    let ok = line.is_ok();
    info.insert(name("line"), line.map_or_else(|e| json!(e.to_string()), |v| v["file"].clone()));
    at.picture(rig, &format!("{tag}-line")).await?;
    r.set(&name("l) a path written with a line opens the file at that line"), ok);
    at.click("preview.back", 0).await?;
    at.shows("the chat after the file at its line", closed).await?;
    at.js("scroll back", &files::place(PLACE)).await?;
    // h) a file deleted since the answer was drawn
    std::fs::remove_file(rig.proj.join("plots/acc.png"))?;
    at.click("file-open", 1).await?;
    let gone = at.shows("the deleted file's preview", |v| name_is(v, "acc.png") && v["file"]["says"].as_str().is_some_and(|s| s.contains("not found") || s.contains("not in the project") || s.contains("deleted"))).await;
    let said = gone.is_ok();
    info.insert(name("gone"), gone.unwrap_or_else(|e| json!(e.to_string())));
    let after = if said {
        at.click("preview.back", 0).await?;
        at.shows("the chat after the deleted file", closed).await.is_ok_and(|v| same(&v))
    } else {
        false
    };
    r.set(&name("h) a file deleted since then says so in the preview, and Back still works"), said && after);
    // i) a reload with a file open
    at.click("file-open", 0).await?;
    at.shows("the picture opened again", |v| name_is(v, "loss.png") && v["entry"] == json!(true)).await?;
    at.js("reload", "(window.__before = true, location.reload(), true)").await?;
    kernel_fx::until(Duration::from_secs(30), || async { Ok(at.js("the page again", files::PAGE_AGAIN).await.is_ok_and(|v| v == json!(true))) }).await?;
    let again = at.shows("the answer after the reload", |v| v["opens"].as_array().is_some_and(|o| o.len() == 5) && v["entry"] == json!(false)).await;
    let ok = again.as_ref().is_ok_and(|v| closed(v) && v["opens"] == opens(false) && v["card"] == json!(["plots/loss.png", "report.pdf", "notes.md", "src/run.py"]));
    info.insert(name("reloaded"), again.unwrap_or_else(|e| json!(e.to_string())));
    r.set(&name("i) a reload with a file open: no file is open, the history is off the file's entry, the buttons and the card are there again without the deleted file"), ok);
    // m) the kernel restarted under the page, the file written again while it is down
    at.js("follow the page's socket", &format!("({}, true)", resume::HOOK_JS)).await?;
    rig.stop().await;
    std::fs::write(rig.proj.join("src/run.py"), run_py("import os"))?;
    rig.start().await?;
    let up = kernel_fx::until(Duration::from_secs(30), || async { Ok(at.js("the page's new socket", "!!window.__ws && window.__ws.readyState === 1").await? == json!(true)) }).await?;
    if !up {
        return Err(format!("the page's socket never came back after the restart ({tag})").into());
    }
    at.shows("the answer after the restart", |v| closed(v) && v["opens"] == opens(false)).await?;
    at.js("the code block in view", &files::into_view("file-open", 4)).await?;
    at.click("file-open", 4).await?;
    let fresh = at.shows("the file after the restart", |v| name_is(v, "run.py") && v["file"]["code"] == json!("import os")).await;
    let ok = fresh.is_ok();
    info.insert(name("restarted"), fresh.map_or_else(|e| json!(e.to_string()), |v| v["file"].clone()));
    at.picture(rig, &format!("{tag}-restarted")).await?;
    r.set(&name("m) after a kernel restart the answer's Open button still opens the file, as it is on the disk now"), ok);
    at.click("preview.back", 0).await?;
    at.shows("the chat after the restart", closed).await?;
    // j) the folder's button
    at.js("scroll up", &files::place(PLACE)).await?;
    at.click("file-open", 3).await?;
    let listed = at.shows("the folder in the file list", |v| v["list"]["inner"] == json!(1)).await;
    let ok = listed.as_ref().is_ok_and(|v| v["list"]["out"] == json!("true") && v["file"].is_null());
    info.insert(name("folder"), listed.map_or_else(|e| json!(e.to_string()), |v| v["list"].clone()));
    at.picture(rig, &format!("{tag}-folder")).await?;
    r.set(&name("j) a folder's button shows the folder in the page's file list"), ok);
    Ok(())
}

/// a) on a Chrome page: the answer while it is written has no button.
async fn grows(pg: &Page, r: &mut Checks, info: &mut Map<String, Value>, tag: &str) -> Result<()> {
    let (ui, at) = (Ui::new(pg), At::Chrome(pg));
    let chat = ui.chat(0);
    if !chat.wait_drawn(30.0).await? {
        return Err(format!("the chat view never drew ({tag})").into());
    }
    chat.say(ASK).await?;
    let early = at.shows("the answer being written", |v| v["answer"].as_str().is_some_and(|t| t.contains("plots/acc.png"))).await?;
    info.insert(format!("E307: {tag} early"), json!([early["answer"].as_str().map(str::len), early["opens"], early["card"]]));
    r.set(&format!("E307: {tag}: a) an answer being written has no button and no card"), !early["answer"].as_str().unwrap_or(LAST).contains(LAST) && early["opens"] == json!([]) && early["card"] == json!([]));
    at.shows("the whole answer", |v| v["answer"].as_str().is_some_and(|t| t.ends_with(LAST)) && v["opens"].as_array().is_some_and(|o| o.len() == 6)).await?;
    Ok(())
}

/// The webkit run: the answer is stored first, then a WebKitGTK window shows it. A machine with no window (not Linux, no
/// driver or display) notes why; E88 is the probe that requires one.
async fn webkit(rig: &mut Rig, cfg: &Config, run: Run, id: &str, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let tag = run.name();
    let why = if cfg!(target_os = "linux") { webdriver::missing() } else { Some(format!("WebKitGTK is Linux only (this is {})", std::env::consts::OS)) };
    if let Some(why) = why {
        info.insert(format!("E307: {tag} run"), json!(format!("not run: {why}")));
        return Ok(());
    }
    let host: &Rig = rig;
    let sent = host.cell_call(id, json!({"type": "send", "client_id": "e307", "text": ASK})).await?;
    let Some(re) = sent["re"].as_i64() else {
        return Err(format!("{id}: the question was not stored: {sent}").into());
    };
    let answered = kernel_fx::until(Duration::from_secs(60), || async {
        let h = host.cell_call(id, json!({"type": "history", "after": re})).await?;
        Ok(h["rows"].as_array().is_some_and(|rows| rows.iter().any(|x| x["role"] == "assistant")))
    })
    .await?;
    if !answered {
        return Err(format!("{id}: the question was not answered").into());
    }
    let (w, h) = cfg.viewport(run);
    let mut wk = WebKitGtk::start(&rig.url_of(CANVAS), w, h, &rig.art).await?;
    let res = match wk.until(&drawn_expr(id), 30.0).await {
        Ok(true) => play(rig, &At::Gtk(&wk), r, info, tag).await,
        Ok(false) => Err(format!("the chat view never drew ({tag})").into()),
        Err(e) => Err(e),
    };
    let errs = page_errors(&wk.logs());
    info.insert(format!("E307: {tag} errors"), json!(errs));
    wk.close().await;
    res
}

/// The project's files the answer names; the deleted picture is written again for each run.
fn files(rig: &Rig) -> Result<()> {
    for d in ["plots", "out", "src"] {
        std::fs::create_dir_all(rig.proj.join(d))?;
    }
    let pic = png::base64(PNG)?;
    std::fs::write(rig.proj.join("plots/loss.png"), &pic)?;
    std::fs::write(rig.proj.join("plots/acc.png"), &pic)?;
    std::fs::write(rig.proj.join("report.pdf"), PDF)?;
    std::fs::write(rig.proj.join("notes.md"), "# Notes\n\nThe loss fell.\n")?;
    std::fs::write(rig.proj.join("src/run.py"), run_py("import sys"))?;
    Ok(std::fs::write(rig.proj.join("out/inner.txt"), "the rest\n")?)
}

/// The runs of this case on the group's host, each with its own chat.
pub async fn case(rig: &mut Rig, stub: &Mock, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    // the folder the page's file list serves, as its agents list says it: the answer's full paths start with it
    let root = rig.page_call(CANVAS, "agents", json!({"type": "reflect"})).await?["files_root"].as_str().unwrap_or_default().to_string();
    if !root.starts_with('/') {
        return Err(format!("the agents list names no folder: {root:?}").into());
    }
    TEXT.get_or_init(|| text(&root));
    stub.set_script(responder);
    let (cfg, runs) = runs()?;
    for run in runs {
        let id = chat_of(run);
        files(rig)?;
        reset::hide_except(rig, CANVAS, &[id.as_str()]).await?;
        if cfg.driver(run) == Driver::Webkitgtk {
            webkit(rig, &cfg, run, &id, r, info).await?;
        } else {
            let rp = rig.run_page(&cfg, run, &[]).await?;
            let mut res = grows(&rp, r, info, run.name()).await;
            if res.is_ok() {
                res = play(rig, &At::Chrome(&rp), r, info, run.name()).await;
            }
            let errs = page_errors(&rp.logs());
            info.insert(format!("E307: {} errors", run.name()), json!(errs));
            reset::clear_page(rig, rp).await?;
            res?;
            r.set(&format!("E307: {}: k) no page error", run.name()), errs.is_empty());
        }
        rig.page_call(CANVAS, CANVAS, json!({"type": "delete", "id": id})).await?;
    }
    Ok(())
}
