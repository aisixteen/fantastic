//! E158 sidebar_render — the agents list as drawn in the canvas's left column, beside the kernels list and the canvas (#608, #698, #714, #904).
//! It runs as the first case of its own group (#925, `probe.rs`): the launch seeds what it needs ([`launch`]).
//!
//! Why whole product: the agents list is drawn by its renderer in the real page and read through the semantic driver, with two AI chats on a scripted model.
//!
//! The page opens in the fit layout `kernels | agents | canvas`; the agents list is the middle
//! column. Parts 1 to 6 drive the list (its switches, filter, the agent and file rows, a row
//! click that opens its view on the canvas); part 8 (#714) drives two AI chats over a scripted
//! model (the parity OpenAI chat stub, no GPU) through the design's agent states on their real
//! paths, and checks each chat row's badge in the list.
//! It runs once in each Chrome run its registry tag lists (#926): wide drives the list in its
//! column; narrow (under the 768px breakpoint) draws no sidebar, and the list there is the
//! canvas's tree cell, a column of the column view.

use fantastic_e2e::browser::canvas::{page_call, TREE_MODULE};
use super::{On, Pre};
use fantastic_e2e::browser::ordered_checks::page_errors;
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::{Rig, FOLDER, TREE_CELL};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::lines::{call, ROOT};
use fantastic_e2e::mocks::{newest_message, Plan};
use fantastic_e2e::ui::{Ui, Q};
use fantastic_e2e::ui_registry::{self, Run};
use fantastic_e2e::value::truthy;
use fantastic_e2e::ws::{Next, WsWatcher};
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::time::{Duration, Instant};

/// Its registry entry (#926): the runs it is in.
const TEST: &str = "E158_sidebar_render";

/// A's question to the person: its own `inquiry`, sent to itself (#1260).
const ASK: &str = r#"{"name":"send","arguments":{"routing":{"target_id":"c714a"},"type":"inquiry","text":"Which colour?","kind":"single","options":["red","blue"]}}"#;
/// The two chats: A drives the states, B is the work A waits on.
pub const A: &str = "c714a";
pub const B: &str = "c714b";
/// The exec agent A may start one job on (#1002): its row shows the live job, then drops it.
pub const EXEC: &str = "c1002_exec";
/// A message that has the chat change the files agent's record: the fields follow it.
const SET_FILES: &str = "S_FILES ";
/// The canvas: the agent that heads the two chats' group in the compact list.
const CANVAS: &str = "canvas_root";
/// The page's link agent: what the person sends from the page is stored as sent by it.
const WS: &str = "canvas_ws";
/// The one line it allows, and the seconds that job runs (long enough for the chat's head to be
/// read while it runs, #1290).
const JOB_SECS: u32 = 15;
/// A hands B a slow message and ends its answer there (#795); B's answer to it is a message to A,
/// which wakes A (an ack of a message to another AI wakes nothing, so B hands its answer back).
fn handoff() -> String {
    format!(r#"{{"name":"send","arguments":{{"routing":{{"target_id":"{B}"}},"type":"send","text":"S_SLOWB"}}}}"#)
}

/// The scripted model: the newest message's marker picks the answer.
pub fn responder(req: &Value) -> (String, Plan) {
    let last = newest_message(req);
    if last.starts_with("[reply to") {
        return ("noted".to_string(), Plan::default());
    }
    if last.contains("S_SLOWB") {
        return (format!(r#"slow b {{"name":"send","arguments":{{"routing":{{"target_id":"{A}"}},"type":"send","text":"S_BACK"}}}}"#), Plan::stalled(8.0));
    }
    if last.contains("S_SLOW") {
        return ("slow".to_string(), Plan::stalled(6.0));
    }
    if last.contains("S_WRITE") {
        return ("line one\nthe rest".to_string(), Plan::stalled_mid(6.0));
    }
    // the link retry asks again with the harness's own `[retry n/m]` note after the message: it dies again
    if last.contains("S_RETRY") || last.starts_with("[retry ") {
        return ("a stream that dies".to_string(), Plan::cut());
    }
    // an empty answer fails its pass at once (#1359)
    if last.contains("S_DEAD") {
        return ("".to_string(), Plan::default());
    }
    if last.contains("S_JOB") {
        return (format!(r#"{{"name":"send","arguments":{{"routing":{{"target_id":"{EXEC}"}},"type":"start","command":"sleep","args":["{JOB_SECS}"]}}}}"#), Plan::default());
    }
    if let Some((_, fields)) = last.split_once(SET_FILES) {
        let fields = fields.lines().next().unwrap_or_default().trim_start_matches('{');
        return (format!(r#"{{"name":"send","arguments":{{"routing":{{"target_id":"{ROOT}"}},"type":"update_agent","id":"files",{fields}}}"#), Plan::default());
    }
    if last.contains("S_HANDOFF") {
        return (handoff().to_string(), Plan::default());
    }
    if last.contains("S_ASK") {
        return (ASK.to_string(), Plan::default());
    }
    ("ok".to_string(), Plan::default())
}

fn starts(v: &Value, p: &str) -> bool {
    v.as_str().is_some_and(|s| s.starts_with(p))
}

fn words(v: &Value) -> Vec<&str> {
    v.as_str().unwrap_or("").split_whitespace().collect()
}

/// The outline round the tile: a plain 1.5px ring 3px outside it, in the state's colour.
fn ringed(x: &Value, colour: &str) -> bool {
    truthy(x) && {
        let gl = words(&x["gl"]);
        gl.contains(&"ol")
            && !gl.contains(&"ray")
            && !gl.contains(&"dash")
            && x["ol_bg"] == x["tok"][colour]
            && x["ol_img"] == "none"
            && x["ol_inset"] == "-3px -3px"
            && x["ol_pad"] == "1.5px"
    }
}

fn look(x: &Value, kind: &str, glyph: &str, bg: &str, fg: &str, sub: &str) -> bool {
    truthy(x)
        && x["kind"] == kind
        && x["glyph"] == glyph
        && truthy(&x["shown"])
        && x["bg"] == x["tok"][bg]
        && x["fg"] == x["tok"][fg]
        && x["sub"] == sub
        && x["ring"].as_str().is_some_and(|r| x["tok"]["raised"].as_str().is_some_and(|t| r.starts_with(t)))
        && x["face"] == "none"
        && ringed(x, bg)
}

/// The spawned call's answer, or the error that ended it.
async fn joined(h: tokio::task::JoinHandle<Result<Value>>) -> Value {
    match h.await {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => json!({"error": e.to_string()}),
        Err(e) => json!({"error": e.to_string()}),
    }
}

/// A `send` to A in the background, through its page route (`port`: the host's).
fn spawn_send(port: u16, text: &str) -> tokio::task::JoinHandle<Result<Value>> {
    let payload = json!({"type": "send", "client_id": "cli", "text": text});
    tokio::spawn(async move { page_call(port, "canvas_root", A, payload, 60.0).await })
}

/// Whether `got` holds `marks` in order (a subsequence).
fn in_order(got: &[String], marks: &[&str]) -> bool {
    let mut i = 0;
    for g in got {
        if i < marks.len() && g == marks[i] {
            i += 1;
        }
    }
    i == marks.len()
}

/// Part 8's reads: the list's chat rows and what they drew.
struct Part8<'a> {
    pg: &'a Page,
}

impl Part8<'_> {
    async fn seen(&self) -> Result<Vec<String>> {
        Ui::new(self.pg).agents_list().states().await
    }

    /// Until A's drawn states, after the first `after`, hold `marks` in order (kind:word).
    async fn ends(&self, after: usize, marks: &[&str], secs: f64) -> Result<bool> {
        self.pg
            .until_fn(secs, || async {
                let got: Vec<String> = self.seen().await?.iter().skip(after).filter(|x| x.starts_with(&format!("{A}:"))).map(|x| x.split_once(':').map_or(String::new(), |p| p.1.to_string())).collect();
                Ok(in_order(&got, marks))
            })
            .await
    }

    /// A's badge look now, with its word as `sub`.
    async fn now(&self, key: &str, info: &mut Map<String, Value>) -> Result<Value> {
        let list = Ui::new(self.pg).agents_list();
        let mut x = list.badge_look(A).await?;
        if x.is_object() {
            x["sub"] = json!(list.word_of(A).await?);
        }
        info.insert(key.to_string(), x.clone());
        Ok(x)
    }

    /// Until chat `id`'s badge is `kind` and, when given, its word is `word`.
    async fn state(&self, id: &str, kind: &str, word: Option<&str>, secs: f64) -> Result<bool> {
        let list = Ui::new(self.pg).agents_list();
        self.pg
            .until_fn(secs, || async {
                if list.badge_kind(id).await?.as_deref() != Some(kind) {
                    return Ok(false);
                }
                Ok(word.is_none() || list.word_of(id).await?.as_deref() == word)
            })
            .await
    }
}

/// Part 8 (#714): the design's agent states on two scripted chats, each drawn as its badge.
async fn states(rig: &mut Rig, pg: &Page, r: &mut Pre<'_>, info: &mut Map<String, Value>, tag: &str) -> Result<()> {
    let port = rig.port;
    let ui = Ui::new(pg);
    let list = ui.agents_list();
    let p8 = Part8 { pg };
    list.set_filter("").await?;
    list.set_files(false).await?;
    list.set_full(false).await?;
    r.set(
        &format!("{tag}: 8a the two chats are rows of the list, at rest: no badge, no word"),
        pg.until_fn(30.0, || async {
            Ok(list.row(A).present().await? && list.row(B).present().await? && !list.badge_shown(A).await? && list.word_of(A).await?.is_none() && list.word_of(B).await?.is_none())
        })
        .await?,
    );
    // 8a2 (#923): the group's fold twisty: the canvas heads the group of the two chats (compact)
    let mut ok = pg.until_fn(10.0, || async { Ok(list.folded(CANVAS).await? == Some(false)) }).await?;
    if ok {
        list.twisty(CANVAS).click().await?;
        ok = pg.until_fn(10.0, || async { Ok(list.folded(CANVAS).await? == Some(true) && !list.row(A).present().await? && !list.row(B).present().await?) }).await?;
        info.insert("folded_rows".into(), json!(list.rows().await?));
    }
    if ok {
        list.twisty(CANVAS).click().await?;
        ok = pg.until_fn(10.0, || async { Ok(list.folded(CANVAS).await? == Some(false) && list.row(A).present().await? && list.row(B).present().await?) }).await?;
    }
    r.set(&format!("{tag}: 8a2 the group's fold twisty folds it (its chats leave the list) and unfolds it (they come back)"), ok);
    list.watch_states(&[A, B]).await?;

    // Working: thinking while the model has not answered; a second message meanwhile is stored
    // and read by the next pass
    let slow = spawn_send(port, "S_SLOW");
    r.set(&format!("{tag}: 8b Working: the spinner, the word thinking"), p8.state(A, "active", Some("thinking"), 20.0).await?);
    let x = p8.now("thinking", info).await?;
    r.set(
        &format!("{tag}: 8b2 the spinner is the accent ring that spins (no glyph)"),
        truthy(&x)
            && x["glyph"] == ""
            && x["anim"] == "spin"
            && x["border"].as_str().zip(x["tok"]["accent"].as_str()).is_some_and(|(b, a)| b.ends_with(a))
            && x["ring"].as_str().zip(x["tok"]["raised"].as_str()).is_some_and(|(b, a)| b.starts_with(a)),
    );
    let gl = words(&x["gl"]);
    r.set(
        &format!("{tag}: 8b3 Working's outline: a ray running round the tile (accent over the faint line)"),
        truthy(&x)
            && gl.len() >= 2
            && gl[gl.len() - 2..] == ["ol", "ray"]
            && x["ol_anim"] == "ray"
            && starts(&x["ol_img"], "conic-gradient")
            && x["ol_img"].as_str().zip(x["tok"]["accent"].as_str()).is_some_and(|(i, a)| i.contains(a)),
    );
    let second = spawn_send(port, "S_AGAIN");
    r.set(&format!("{tag}: 8c Working: a message sent while a pass runs leaves the tile Working (read by the next pass)"), p8.state(A, "active", None, 20.0).await?);
    info.insert("slow".into(), joined(slow).await);
    info.insert("again".into(), joined(second).await);

    // Done: a call that completed keeps the check until the next call
    r.set(&format!("{tag}: 8d Done: a call that completed, the check on ok"), p8.ends(0, &["active:thinking", "done:done"], 30.0).await?);
    pg.frames(6).await?;
    let x = p8.now("done", info).await?;
    r.set(&format!("{tag}: 8d2 kept after the call: the check on ok, the word done"), look(&x, "done", "\u{2713}", "ok", "ok_on", "done"));

    // Working: writing while the answer streams
    let n = p8.seen().await?.len();
    let write = spawn_send(port, "S_WRITE");
    r.set(&format!("{tag}: 8e Working: the spinner, the word writing (the answer streams)"), p8.state(A, "active", Some("writing"), 20.0).await?);
    info.insert("write".into(), joined(write).await);
    p8.ends(n, &["active:writing", "done:done"], 30.0).await?;

    // Working: retrying after a stream that died; then Failed when the retry dies too
    let n = p8.seen().await?.len();
    let retry = spawn_send(port, "S_RETRY");
    r.set(&format!("{tag}: 8f Working: the spinner, the word retrying (a dropped stream)"), p8.state(A, "active", Some("retrying"), 20.0).await?);
    // the link retry dies too: the call fails, and nothing re-runs it (#795)
    r.set(&format!("{tag}: 8g Failed: the retry died too, the cross on error"), p8.ends(n, &["active:retrying", "failed:failed"], 45.0).await?);
    info.insert("retry".into(), joined(retry).await);
    pg.frames(6).await?;
    let x = p8.now("failed", info).await?;
    r.set(&format!("{tag}: 8g2 kept after the call: the cross on error, the word failed"), look(&x, "failed", "\u{d7}", "error", "accent_on", "failed"));

    // An empty answer (no text, no call) fails its pass at once, with nothing asked again
    // (#1359)
    let n = p8.seen().await?.len();
    let dead = spawn_send(port, "S_DEAD");
    r.set(
        &format!("{tag}: 8h an empty answer fails its pass at once (Working, then Failed)"),
        p8.ends(n, &["active:thinking", "failed:failed"], 30.0).await?,
    );
    info.insert("dead".into(), joined(dead).await);

    // A hands B a slow message and ends its answer there (#795): B thinks meanwhile,
    // A's own call has ended (Done); B's answer wakes A: Working, then Done
    let n = p8.seen().await?.len();
    let wait = spawn_send(port, "S_HANDOFF");
    r.set(&format!("{tag}: 8i the chat it handed work to is Working, thinking"), p8.state(B, "active", Some("thinking"), 20.0).await?);
    info.insert("handoff".into(), joined(wait).await);
    let woke = p8.ends(n, &["done:done", "active:thinking", "done:done"], 30.0).await?;
    r.set(&format!("{tag}: 8i2 A ended its answer (Done), then B's answer woke it: Working, then Done"), woke);

    // Asks you: the chat's question to the person; the answer takes the badge away
    let n = p8.seen().await?.len();
    let ask = spawn_send(port, "S_ASK");
    r.set(&format!("{tag}: 8j Asks you: the ? on warn, the word asks you"), p8.state(A, "ask", None, 30.0).await?);
    pg.frames(6).await?;
    let x = p8.now("ask", info).await?;
    r.set(&format!("{tag}: 8j2 drawn as the design: ? on warn"), look(&x, "ask", "?", "warn", "warn_on", "asks you"));
    // 8j5 (#923): the Waiting for you box's row of A's question selects A, on the page and in the list
    let wait_row = list.waiting_row(A);
    let before = ui.state().await?.selected;
    let shown = before.as_deref() != Some(A) && pg.until_fn(20.0, || async { wait_row.shown().await }).await?;
    if shown {
        wait_row.click().await?;
    }
    let picked = shown && pg.until_fn(20.0, || async { Ok(ui.state().await?.selected.as_deref() == Some(A) && list.selected().await?.as_deref() == Some(A)) }).await?;
    info.insert("waiting_pick".into(), json!({"before": before, "after": ui.state().await?.selected}));
    r.set(&format!("{tag}: 8j5 a click on the Waiting for you row of A's question selects A, on the page and in the list"), picked);
    let inq = rig.cell_call(A, json!({"type": "inquiries"})).await?["inquiries"].as_array().cloned().unwrap_or_default();
    info.insert("inquiries".into(), json!(inq));
    let mine: Vec<&Value> = inq.iter().filter(|q| q["asker"] == A).collect();
    if let Some(q) = mine.first() {
        // the person answers in the chat: a message with the question's `re` (#1260)
        info.insert("answered".into(), rig.page_call("canvas_root", A, json!({"type": "send", "text": "red", "client_id": "e158", "re": q["re"]})).await?);
    }
    r.set(&format!("{tag}: 8j3 the answer takes the ? away"), pg.until_fn(30.0, || async { Ok(list.badge_kind(A).await?.as_deref() != Some("ask")) }).await?);
    info.insert("ask".into(), joined(ask).await);
    r.set(&format!("{tag}: 8j4 the answer wakes it: Done"), p8.ends(n, &["ask:asks you", "done:done"], 30.0).await?);
    info.insert("seen".into(), json!(p8.seen().await?));
    // 8k: a click is given to no row when the one it went down on was drawn anew before it came up
    let target = list.row(B).part("row-main");
    list.wheel_to(&list.row(B)).await?;
    pg.frames(6).await?;
    let at = target.rect().await?;
    let was = list.selected().await?;
    let mut kept = false;
    if let Some(b) = at.as_ref().filter(|_| was.as_deref() != Some(B)) {
        let (x, y) = (b.x + b.w / 2.0, b.y + b.h / 2.0);
        pg.mouse("mouseMoved", x, y, 0, 0).await?;
        pg.mouse("mousePressed", x, y, 1, 0).await?;
        // a whole call of A while the button is down: its states are drawn after the release
        info.insert("pressed".into(), joined(spawn_send(port, "S_AGAIN")).await);
        pg.frames(6).await?;
        pg.mouse("mouseReleased", x, y, 1, 0).await?;
        kept = pg.until_fn(20.0, || async { Ok(list.selected().await?.as_deref() == Some(B)) }).await?;
    }
    info.insert("press".into(), json!({"was": was, "now": list.selected().await?}));
    r.set(&format!("{tag}: 8k a click on B's row selects B though A ran a call between the press and the release"), kept);
    Ok(())
}

/// Part 9 (#1002): a scripted chat starts a job on an exec agent; the exec agent's row in the list
/// shows the job while it runs and not once it has ended. #1290: the chat whose own call started it
/// shows it in its head, whose list names it, and drops it once its end message is in its rows.
async fn job_row(rig: &Rig, pg: &Page, r: &mut Pre<'_>, info: &mut Map<String, Value>, tag: &str) -> Result<()> {
    let list = Ui::new(pg).agents_list();
    let row = list.row(EXEC);
    // the compact list shows tool agents only under a chat; the exec agent sits under the canvas, so the whole tree
    list.set_full(true).await?;
    r.set(&format!("{tag}: 9a the exec agent is a row of the list, showing no job at rest"), pg.until_fn(30.0, || async { Ok(row.present().await? && !row.text().await?.unwrap_or_default().contains("job")) }).await?);
    let send = spawn_send(rig.port, "S_JOB");
    let shown = pg.until_fn(30.0, || async { Ok(row.text().await?.unwrap_or_default().contains("1 job")) }).await?;
    info.insert("job_row".into(), json!(row.text().await?));
    r.set(&format!("{tag}: 9b the chat's job shows on the exec agent's row while it runs: 1 job"), shown);
    // #1290: the chat whose own call started it shows it in its head, whose list names it; fit draws
    // the selected chat in the pane (spatial keeps its cell where the canvas put it, off screen)
    Ui::new(pg).canvas().set_view_mode("fit").await?;
    list.wheel_to(&list.row(A)).await?;
    list.click(A).await?;
    let chat = Ui::new(pg).chat_of(A);
    let head = chat.part("jobs")?;
    let head_shown = pg.until_fn(30.0, || async { Ok(head.shown().await? && head.text().await?.as_deref() == Some("1 job")) }).await?;
    let want = format!("on {EXEC} \u{b7} sleep {JOB_SECS}");
    let mut listed = Value::Null;
    if head_shown {
        head.click().await?;
        let line = chat.part("jobs-line")?;
        if pg.until_fn(15.0, || async { Ok(line.text().await?.unwrap_or_default().contains(&want)) }).await? {
            listed = json!(line.text().await?);
        }
    }
    info.insert("chat_jobs".into(), json!({"head": head.text().await?, "line": listed}));
    r.set(&format!("{tag}: 9d the chat whose call started it shows 1 job in its head, whose list names the job"), head_shown && !listed.is_null());
    info.insert("job_send".into(), joined(send).await);
    let gone = pg.until_fn(f64::from(JOB_SECS) + 30.0, || async { Ok(!row.text().await?.unwrap_or_default().contains("job")) }).await?;
    let a_gone = pg.until_fn(30.0, || async { Ok(!head.shown().await?) }).await?;
    r.set(&format!("{tag}: 9e once it ended, the chat's head shows no job"), gone && a_gone);
    info.insert("job_row_after".into(), json!(row.text().await?));
    let status = rig.cell_call(EXEC, json!({"type": "status"})).await?;
    info.insert("job_status".into(), status.clone());
    let running = status["jobs"].as_array().map_or(0, |j| j.iter().filter(|x| x["status"] == "running").count());
    r.set(&format!("{tag}: 9c the row drops the job once it ended (and the exec agent holds none running)"), gone && running == 0);
    // #1312: every sender line of A's chat has a picture before the name. B's line (its message of 8i) has the one
    // B's row has in the list. The page's link agent (what the person sent) has no row in the short list: its lines
    // show the placeholder, also here where the whole tree is on and it has a tool's row, and the same with it off
    let lines = |all: &[(String, String)], id: &str| all.iter().filter(|(who, _)| who.starts_with(&format!("{id} to "))).map(|(_, pic)| pic.clone()).collect::<Vec<_>>();
    let senders = chat.senders().await?;
    let (b_row, ws_row) = (list.face_of(B).await?.unwrap_or_default(), list.face_of(WS).await?.unwrap_or_default());
    let (b_lines, ws_lines) = (lines(&senders, B), lines(&senders, WS));
    let holder = ws_lines.first().cloned().unwrap_or_default();
    let whole = !b_row.is_empty() && !ws_row.is_empty() && !b_lines.is_empty() && b_lines.iter().all(|p| *p == b_row)
        && !holder.is_empty() && holder != b_row && holder != ws_row && ws_lines.iter().all(|p| *p == holder)
        && senders.iter().all(|(_, pic)| !pic.is_empty());
    list.set_full(false).await?;
    let short = pg.until_fn(10.0, || async { Ok(!list.row(WS).present().await?) }).await?;
    pg.frames(6).await?;
    let same = short && chat.senders().await? == senders;
    list.set_full(true).await?;
    info.insert("senders".into(), json!({"b": [b_lines.len(), b_row.len()], "ws": [ws_lines.len(), ws_row.len(), holder.len()], "lines": senders.len(), "whole": whole, "same": same}));
    r.set(&format!("{tag}: 9f every sender line has a picture beside the name: the one that sender's row has in the short list (another chat's), the placeholder for a sender with no row there (the page's link agent), the same with the whole tree on and off"), whole && same);
    Ok(())
}

/// The wide run: the list in its column, its switches, filter and rows, the chats' states and the job row.
async fn drive(rig: &mut Rig, pg: &Page, r: &mut Pre<'_>, info: &mut Map<String, Value>, tag: &str) -> Result<()> {
    let ui = Ui::new(pg);
    let list = ui.agents_list();
    let canvas = ui.canvas();
    // the list read here is the one in the agents column (the canvas's own tree cell, an agents
    // list drawn before the column, is hidden in this run), and the column (its width fixed once
    // drawn) has pushed the canvas and its view switch to their place before a click
    let in_column = ui.at(&[Q::of("agents", "slot"), Q::part("agents-list")]);
    r.set(&format!("{tag}: 1a the agents list is drawn in its column on the fresh canvas"), pg.until_fn(40.0, || async { in_column.shown().await }).await?);
    // the page opens in fit (#905): a row's view is a cell of the free canvas, which a person picks with the view switch
    canvas.set_view_mode("spatial").await?;
    r.set(&format!("{tag}: 1a2 beside the canvas: the column does not cover it"), canvas.present().await? && !canvas.full_view().await?);
    let parts = [list.has_title().await?, list.has_filter().await?, !list.files_on().await?];
    info.insert("parts".into(), json!(parts));
    r.set(&format!("{tag}: 1b title, filter, the Files switch (off)"), parts.iter().all(|p| *p));
    r.set(&format!("{tag}: 1c the Waiting for you box is hidden while nothing asks"), !list.waiting_shown().await?);

    // the list opens compact (each top-level agent heads a group with its subtree); Full shows the whole kernel tree
    r.set(&format!("{tag}: 1d the list opens compact (the Full switch off)"), !list.full_on().await?);
    list.set_full(true).await?;
    let ok = pg.until_fn(20.0, || async { Ok(list.row("files").present().await? && list.row("canvas_root").present().await?) }).await?;
    r.set(&format!("{tag}: 1e the Full switch on: the canvas and files agents are rows"), ok);
    let rows = list.rows().await?;
    info.insert("rows".into(), json!(rows));
    r.set(&format!("{tag}: 2a agent rows are drawn: the root first, then the canvas and files"), rows.len() > 2 && rows.iter().any(|x| x == "canvas_root") && rows.iter().any(|x| x == "files"));
    r.set(&format!("{tag}: 2b no file row while the switch is off"), ui.files().rows().await?.is_empty());

    list.set_files(true).await?;
    let files = ui.files();
    r.set(&format!("{tag}: 3a the Files switch on"), list.files_on().await?);
    r.set(
        &format!("{tag}: 3b the project's files are rows inside the list"),
        pg.until_fn(30.0, || async { Ok(files.row("docs").present().await? && files.row("notes.txt").present().await?) }).await?,
    );
    let pad = |p: Value| p.as_f64();
    let below = match (
        pad(list.row("files").eval("(e) => parseFloat(e.style.paddingLeft)").await?),
        pad(files.row("docs").eval("(e) => parseFloat(e.style.paddingLeft)").await?),
        list.row("files").rect().await?,
        files.row("docs").rect().await?,
    ) {
        (Some(f), Some(d), Some(fr), Some(dr)) => d > f && dr.y > fr.y,
        _ => false,
    };
    r.set(&format!("{tag}: 3c they sit one level under the files agent"), below);
    // a row below the fold is wheeled in first, as a person scrolls to it before a click
    list.wheel_to(&files.row("docs")).await?;
    files.row("docs").part("row-main").click().await?;
    r.set(&format!("{tag}: 3d a folder opens in place"), pg.until_fn(20.0, || async { files.row("docs/a.md").present().await }).await?);

    // a row click selects the agent; the view mode decides what that draws: fit shows it in the pane
    canvas.set_view_mode("fit").await?;
    list.wheel_to(&list.row(B)).await?;
    list.click(B).await?;
    r.set(
        &format!("{tag}: 4b a click on a chat row opens its view: the page selects the chat and draws its cell"),
        pg.until_fn(20.0, || async {
            let st = ui.state().await?;
            Ok(st.selected.as_deref() == Some(B) && st.frames.iter().any(|f| f == B))
        })
        .await?,
    );
    r.set(&format!("{tag}: 4b2 as a cell, not full screen"), !canvas.full_view().await?);
    r.set(&format!("{tag}: 4c and the row is selected"), pg.until_fn(10.0, || async { Ok(list.selected().await?.as_deref() == Some(B)) }).await?);
    // a file is opened by a click on its name, as an agent is; its open button and a second click show the same view
    let file = "notes.txt";
    let in_pane = || async {
        let st = ui.state().await?;
        Ok::<_, fantastic_e2e::Error>(st.open_files.into_iter().find(|f| f.path.as_deref() == Some(file) && st.frames == [f.cell.clone()]).map(|f| f.cell))
    };
    list.wheel_to(&files.row(file)).await?;
    files.row(file).part("row-main").click().await?;
    let shown = pg.until_fn(20.0, || async { Ok(in_pane().await?.is_some()) }).await?;
    let first = in_pane().await?;
    r.set(&format!("{tag}: 4d a click on a file's name opens it: fit shows a previewer of it, alone, and its row is the one selected"), shown && files.row(file).attr("aria-selected").await?.as_deref() == Some("true") && list.selected().await?.is_none());
    list.wheel_to(&list.row(B)).await?;
    list.click(B).await?;
    let away = pg.until_fn(20.0, || async { Ok(ui.state().await?.frames == [B]) }).await?;
    list.wheel_to(&files.row(file)).await?;
    files.open(file).await?;
    let back = pg.until_fn(20.0, || async { Ok(in_pane().await?.is_some()) }).await?;
    let views = ui.state().await?.cells.iter().filter(|c| c.display_name == file).count();
    r.set(&format!("{tag}: 4e opened again by its open button, the canvas shows the view it has"), away && back && in_pane().await? == first && views == 1);
    info.insert("file_in_fit".into(), json!({"first": first, "again": in_pane().await?, "views": views}));
    canvas.set_view_mode("spatial").await?;

    list.wheel_to(&files.row("docs/a.md")).await?;
    files.open("docs/a.md").await?;
    r.set(
        &format!("{tag}: 5e a file's open button opens it on the canvas: a previewer of the file is a cell, drawn"),
        pg.until_fn(20.0, || async {
            let st = ui.state().await?;
            Ok(st.open_files.iter().any(|f| f.path.as_deref().is_some_and(|p| p.ends_with("docs/a.md")) && st.frames.contains(&f.cell)))
        })
        .await?,
    );
    // 5f (#923): a folder's open button: the canvas makes a folder view of it, a new cell
    let had: Vec<String> = ui.state().await?.cells.into_iter().map(|c| c.id).collect();
    list.wheel_to(&files.row("docs")).await?;
    files.open("docs").await?;
    r.set(
        &format!("{tag}: 5f a folder's open button opens it on the canvas: a folder view of it is a new cell, drawn"),
        pg.until_fn(20.0, || async { Ok(ui.state().await?.cells.iter().any(|c| !had.contains(&c.id) && c.display_name == "docs" && c.drawn)) }).await?,
    );
    info.insert("opened_folder".into(), json!(ui.state().await?.cells.iter().filter(|c| !had.contains(&c.id)).map(|c| json!({"id": c.id, "handler": c.handler_module, "name": c.display_name, "drawn": c.drawn})).collect::<Vec<_>>()));

    // the open state of the list (its switches, the folders) is the page's own and is not kept: after a reload the list draws again
    pg.open(&rig.url).await?;
    r.set(&format!("{tag}: 5a after a reload the list draws again"), pg.until_fn(40.0, || async { in_column.shown().await }).await?);
    canvas.set_view_mode("spatial").await?;
    // the list draws its agents first; its switches are set on the drawn list, and the folders opened again
    pg.until_fn(30.0, || async { list.row("files").present().await }).await?;
    list.set_full(true).await?;
    list.set_files(true).await?;
    pg.until_fn(30.0, || async { files.row("docs").present().await }).await?;
    list.wheel_to(&files.row("docs")).await?;
    files.row("docs").part("row-main").click().await?;
    let opened = pg.until_fn(30.0, || async { files.row("docs/a.md").present().await }).await?;
    info.insert("after_reload".into(), json!({"opened": opened, "files": files.rows().await?, "files_on": list.files_on().await?, "full_on": list.full_on().await?}));

    list.set_filter("a.md").await?;
    r.set(
        &format!("{tag}: 6a the filter narrows the list to the match and the rows above it"),
        pg.until_fn(10.0, || async { Ok(files.row("docs/a.md").present().await? && !files.row("notes.txt").present().await? && files.rows().await?.len() < 12) }).await?,
    );

    states(rig, pg, r, info, tag).await?;
    job_row(rig, pg, r, info, tag).await?;
    served(rig, pg, r, info, tag).await?;
    cut_names(rig, pg, r, info, tag).await?;
    resized(rig, pg, r, info, tag).await?;
    by_key(pg, r, info, tag).await
}

/// A file's name the list cuts at its default width.
const LONG_NAME: &str = "a_file_whose_name_is_far_too_long_for_the_list_of_the_sidebar_to_show_whole_at_its_width.md";

/// Part 11 (#1364): the pointer resting on a file's name that the list cuts shows it whole, and on
/// one that fits shows nothing; a file in a folder shows its path.
async fn cut_names(rig: &Rig, pg: &Page, r: &mut Pre<'_>, info: &mut Map<String, Value>, tag: &str) -> Result<()> {
    let ui = Ui::new(pg);
    let (list, files, whole) = (ui.agents_list(), ui.files(), ui.cut_text());
    std::fs::write(rig.proj.join(LONG_NAME), "long\n")?;
    let long = files.row(LONG_NAME);
    pg.until_fn(20.0, || async { long.present().await }).await?;
    list.wheel_to(&long).await?;
    long.hover().await?;
    let read = pg.until_fn(10.0, || async { Ok(whole.shown().await? && whole.text().await?.as_deref() == Some(LONG_NAME)) }).await?;
    let fits = "(e) => { const b = e.getBoundingClientRect(); return b.left >= 0 && b.right <= innerWidth && e.scrollHeight <= e.clientHeight; }";
    let inside = whole.eval(fits).await?;
    info.insert("cut_name".into(), json!({"text": whole.text().await?, "inside": inside}));
    r.set(&format!("{tag}: 11a the pointer on a file's cut name shows it whole, inside the page"), read && inside == json!(true));
    let short = files.row("notes.txt").part("row-main");
    list.wheel_to(&files.row("notes.txt")).await?;
    let at = short.rect().await?.ok_or("notes.txt has no box")?;
    // on the first letters of the name, right of the row's glyph
    pg.cdp("Input.dispatchMouseEvent", json!({"type": "mouseMoved", "x": at.x + 40.0, "y": at.y + at.h / 2.0})).await?;
    let gone = pg.until_fn(10.0, || async { Ok(!whole.shown().await?) }).await?;
    // NO EVENT: a box that never comes says nothing; this is twice the rest it would come after
    tokio::time::sleep(std::time::Duration::from_millis(700)).await;
    r.set(&format!("{tag}: 11b on a name that fits it shows nothing"), gone && !whole.shown().await?);
    let deep = files.row("docs/a.md");
    if !deep.present().await? {
        list.wheel_to(&files.row("docs")).await?;
        files.row("docs").part("row-main").click().await?;
    }
    pg.until_fn(20.0, || async { deep.present().await }).await?;
    list.wheel_to(&deep).await?;
    deep.hover().await?;
    let path = pg.until_fn(10.0, || async { Ok(whole.shown().await? && whole.text().await?.as_deref() == Some("docs/a.md")) }).await?;
    r.set(&format!("{tag}: 11c resting on a file in a folder shows its path"), path);
    std::fs::remove_file(rig.proj.join(LONG_NAME))?;
    Ok(())
}

/// Part 12 (#1364): the sidebar's edge dragged makes the column wider and narrower, the canvas takes
/// the rest of the page, and the browser keeps the width over a reload.
async fn resized(rig: &Rig, pg: &Page, r: &mut Pre<'_>, info: &mut Map<String, Value>, tag: &str) -> Result<()> {
    let ui = Ui::new(pg);
    let slot = ui.at(&[Q::of("agents", "slot")]);
    let pane = ui.canvas().pane();
    // the list's width, where the canvas starts and where it ends
    let now = || async {
        let (s, c) = (slot.rect().await?, pane.rect().await?);
        Ok::<_, fantastic_e2e::Error>(match (s, c) {
            (Some(s), Some(c)) => [s.w.round(), c.x.round(), (c.x + c.w).round()],
            _ => [0.0; 3],
        })
    };
    let first = now().await?;
    let moved = |dx: f64| [first[0] + dx, first[1] + dx, first[2]];
    ui.sidebar().edge().drag_by(140.0, 0.0).await?;
    let wider = pg.until_fn(10.0, || async { Ok(now().await? == moved(140.0)) }).await?;
    info.insert("resized: wider".into(), json!([first, now().await?]));
    r.set(&format!("{tag}: 12a the sidebar's edge dragged right: the list is wider by as much, the canvas takes the rest"), first[0] > 0.0 && wider);
    pg.open(&rig.url).await?;
    let kept = pg.until_fn(40.0, || async { Ok(now().await? == moved(140.0)) }).await?;
    info.insert("resized: after a reload".into(), json!(now().await?));
    r.set(&format!("{tag}: 12b a reload keeps the width"), kept);
    ui.sidebar().edge().drag_by(-200.0, 0.0).await?;
    let narrower = pg.until_fn(10.0, || async { Ok(now().await? == moved(-60.0)) }).await?;
    info.insert("resized: narrower".into(), json!(now().await?));
    r.set(&format!("{tag}: 12c dragged left it is narrower"), narrower);
    ui.sidebar().edge().drag_by(60.0, 0.0).await?;
    pg.until_fn(10.0, || async { Ok(now().await? == first) }).await?;
    Ok(())
}

/// Part 13 (#1366): the keyboard hides the kernels part and shows it again. Its control keeps the focus where it then
/// stands, at the left of the agents' title row, so the same key does both; hidden, the part takes no width.
async fn by_key(pg: &Page, r: &mut Pre<'_>, info: &mut Map<String, Value>, tag: &str) -> Result<()> {
    let ui = Ui::new(pg);
    let sidebar = ui.sidebar();
    let (kernels, agents) = (sidebar.toggle("kernels"), sidebar.toggle("agents"));
    let (slot, pane) = (ui.at(&[Q::of("kernels", "slot")]), ui.canvas().pane());
    // the kernels part is shown or not, with the focus on its control
    let turned = |on: bool| {
        let (sidebar, kernels) = (&sidebar, &kernels);
        async move { Ok::<_, fantastic_e2e::Error>(sidebar.shown("kernels").await? == Some(on) && kernels.eval("(e) => e === focused()").await?.as_bool() == Some(true)) }
    };
    let wide = || async { Ok::<_, fantastic_e2e::Error>([slot.rect().await?.map_or(-1.0, |b| b.w.round()), pane.rect().await?.map_or(-1.0, |b| b.w.round())]) };
    let first = wide().await?;
    kernels.focus().await?;
    pg.enter().await?;
    let hid = pg.until_fn(10.0, || async { Ok(turned(false).await? && wide().await?[0] == 0.0) }).await?;
    let hidden = wide().await?;
    let (k, a, name) = (kernels.rect().await?, agents.rect().await?, kernels.attr("aria-label").await?);
    info.insert("by_key: hidden".into(), json!({"first": first, "hidden": hidden, "control": name}));
    let beside = matches!((k, a), (Some(k), Some(a)) if k.x.round() == 0.0 && k.w > 0.0 && (k.x + k.w - a.x).abs() <= 1.0 && k.y == a.y);
    // the part's width and the line after it
    let freed = first[0] > 0.0 && (hidden[1] - first[1] - first[0] - 1.0).abs() <= 1.0;
    r.set(&format!("{tag}: 13a Enter on the kernels' control hides the part: it takes no width, and the control stands at the left of the agents' title row with the focus"), hid && freed && beside && name.as_deref() == Some("Show kernels"));
    pg.enter().await?;
    let back = pg.until_fn(10.0, || async { Ok(turned(true).await? && wide().await? == first) }).await?;
    r.set(&format!("{tag}: 13b Enter again shows it as it was"), back);
    Ok(())
}

/// What the files agent itself lists at its root now, its paths: read beside the page's rows, it says whether a row
/// the page lacks is one the agent lacks too. A refusal or an error is told, never a failure of the check.
async fn listed(rig: &Rig) -> Value {
    match rig.cell_call("files", json!({"type": "list"})).await {
        Ok(v) => match v["files"].as_array() {
            Some(all) => all.iter().map(|f| f["path"].clone()).collect(),
            None => v,
        },
        Err(e) => json!({"error": e.to_string()}),
    }
}

/// The files agent's `changed` events for `path` that `watch` holds unread, in their order (`{path, kind}`); why there
/// are none to read when the watch never came up.
async fn told_of(watch: Result<WsWatcher>, path: &str) -> Value {
    let mut w = match watch {
        Ok(w) => w,
        Err(e) => return json!({"error": e.to_string()}),
    };
    let mut got = Vec::new();
    // they came while the checks waited: a quiet moment is the end of them (the bound is for an agent that never is)
    let end = Instant::now() + Duration::from_secs(2);
    while Instant::now() < end {
        match w.next_event(Duration::from_millis(200)).await {
            Next::Event(ev) if ev["type"] == "changed" && ev["path"] == path => got.push(json!({"path": ev["path"], "kind": ev["kind"]})),
            Next::Event(_) => {}
            Next::Quiet => break,
            Next::Closed => {
                got.push(json!("the watch's socket closed"));
                break;
            }
        }
    }
    w.close().await;
    json!(got)
}

/// Part 10: a chat that holds `update` of the files agent's `root` and `allow` changes what it
/// serves (`update_agent`), as a lead does, while the page is open, the Files switch on and `docs`
/// open: the list shows the new folder and follows it, with no reload; a folder outside the work
/// folder is refused with the way to serve it, and changes nothing. Ends with the files agent as
/// it was.
async fn served(rig: &Rig, pg: &Page, r: &mut Pre<'_>, info: &mut Map<String, Value>, tag: &str) -> Result<()> {
    let ui = Ui::new(pg);
    let (list, files) = (ui.agents_list(), ui.files());
    // the scripted chat reads the last message: each change is sent to a chat at rest
    let set = |fields: Value| async move {
        let rests = || async { Ok(rig.cell_call(A, json!({"type": "status"})).await?["generating"] == json!(false)) };
        let _ = pg.until_fn(30.0, rests).await;
        joined(spawn_send(rig.port, &format!("{SET_FILES}{fields}"))).await
    };
    let has = |there: &'static [&'static str], gone: &'static [&'static str]| {
        let files = &files;
        async move {
            for p in there {
                if !files.row(p).present().await? {
                    return Ok(false);
                }
            }
            for p in gone {
                if files.row(p).present().await? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
    };
    list.set_files(true).await?;
    pg.until_fn(20.0, || has(&["docs"], &[])).await?;
    if !files.row("docs/a.md").present().await? {
        list.wheel_to(&files.row("docs")).await?;
        files.row("docs").part("row-main").click().await?;
    }
    let before = pg.until_fn(20.0, || has(&["docs/a.md", "notes.txt"], &[])).await?;
    // #1424: 10b fails now and then, cause unknown. The files agent's own events are heard beside the page, from before
    // the change on, so that nothing is added between 10a and the new file
    let watch = WsWatcher::connect(rig.port, "files", true).await;
    info.insert("served: moved".into(), set(json!({"root": "docs"})).await);
    let shown = pg.until_fn(20.0, || has(&["a.md"], &["docs", "notes.txt"])).await?;
    info.insert("served: rows of docs".into(), json!(files.rows().await?));
    r.set(&format!("{tag}: 10a a chat has the files agent serve another folder: the list shows that one, with no reload"), before && shown);
    std::fs::write(rig.proj.join("docs").join("late.md"), "x")?;
    let came = pg.until_fn(20.0, || has(&["a.md", "late.md"], &[])).await?;
    let made = json!({"shown": came, "rows": files.rows().await?, "listed": listed(rig).await});
    std::fs::remove_file(rig.proj.join("docs").join("late.md"))?;
    let went = pg.until_fn(20.0, || has(&["a.md"], &["late.md"])).await?;
    let removed = json!({"gone": went, "rows": files.rows().await?, "listed": listed(rig).await});
    let late = json!({"made": made, "removed": removed, "changed": told_of(watch, "late.md").await});
    if !(came && went) {
        // the info's print is cut at a length: what tells the page from the files agent is shown whole
        println!("{tag}: 10b: {late}");
    }
    info.insert("served: late.md".into(), late);
    r.set(&format!("{tag}: 10b and follows it: a file made there comes, one removed goes"), came && went);
    info.insert("served: outside".into(), set(json!({"root": "/"})).await);
    let told = pg.until_fn(20.0, || async { Ok(rig.cell_call(A, json!({"type": "grep", "query": "root '/' is outside"})).await?["matches"].as_array().is_some_and(|m| !m.is_empty())) }).await?;
    r.set(&format!("{tag}: 10c a folder outside the work folder is refused, the chat told, and the list stays as it is"), told && has(&["a.md"], &["docs"]).await?);
    info.insert("served: one folder".into(), set(json!({"root": ".", "allow": ["docs"]})).await);
    let one = pg.until_fn(20.0, || has(&["docs", "docs/a.md"], &["a.md", "notes.txt"])).await?;
    r.set(&format!("{tag}: 10d back on the project, showing one folder of it: that folder alone, open as it was"), one);
    info.insert("served: all".into(), set(json!({"allow": ["."]})).await);
    let all = pg.until_fn(20.0, || has(&["docs", "docs/a.md", "notes.txt"], &[])).await?;
    info.insert("served: rows".into(), json!(files.rows().await?));
    r.set(&format!("{tag}: 10e its `allow` widened: what it shows now comes, with no reload"), all);
    let (docs, aside) = (rig.proj.join("docs"), rig.proj.with_extension("aside"));
    std::fs::rename(&docs, &aside)?;
    let went = pg.until_fn(20.0, || has(&["notes.txt"], &["docs", "docs/a.md"])).await?;
    std::fs::write(aside.join("late.md"), "x")?;
    std::fs::rename(&aside, &docs)?;
    let back = pg.until_fn(20.0, || has(&["docs", "docs/a.md", "docs/late.md"], &[])).await?;
    info.insert("served: back".into(), json!(files.rows().await?));
    r.set(&format!("{tag}: 10f an open folder that went and came back with one file more shows what it holds now, with no reload"), went && back);
    std::fs::remove_file(docs.join("late.md"))?;
    pg.until_fn(20.0, || has(&["docs/a.md"], &["docs/late.md"])).await?;
    Ok(())
}

/// The narrow run (#904): under 768px the page draws the column view and no sidebar
/// (`sideHidden`, `canvas_state.js`); the agents list there is the canvas's tree cell, a column
/// of the view, drawn by the same renderer.
async fn narrow(pg: &Page, r: &mut Pre<'_>, info: &mut Map<String, Value>, tag: &str) -> Result<()> {
    let ui = Ui::new(pg);
    ui.until(30.0, || async { ui.canvas().present().await }).await?;
    ui.hooked(30.0).await?;
    let col = ui.until(30.0, || async { Ok(ui.state().await?.view_mode.shown == "col") }).await?;
    let in_column = ui.at(&[Q::of("agents", "slot"), Q::part("agents-list")]);
    r.set(
        &format!("{tag}: 1a the agents column is not drawn under 768px: the page draws col, no sidebar"),
        col && !in_column.shown().await? && !ui.sidebar().toggle("agents").shown().await?,
    );
    let tree = TREE_CELL.0;
    let tree_list = ui.at(&[Q::of(tree, "leaf"), Q::part("agents-list")]);
    let row = |id: &str| ui.at(&[Q::of(tree, "leaf"), Q::part("agents-list"), Q::of(id, "agent-row:chat")]);
    let listed = ui.until(30.0, || async { Ok(tree_list.shown().await? && row(A).shown().await? && row(B).shown().await?) }).await?;
    let box_of = |r: Option<fantastic_e2e::cdp::Rect>| r.map(|b| json!([b.x.round(), b.y.round(), b.w.round(), b.h.round()]));
    info.insert(
        format!("{tag} tree_list"),
        json!({"present": tree_list.present().await?, "shown": tree_list.shown().await?, "box": box_of(tree_list.rect().await?),
               "rows": {A: [row(A).present().await?, row(A).shown().await?], B: [row(B).present().await?, row(B).shown().await?]},
               "leaf_box": box_of(ui.leaf(tree).rect().await?), "text": tree_list.text().await?.map(|t| t.chars().take(600).collect::<String>())}),
    );
    r.set(&format!("{tag}: 1b the column view draws the tree cell's agents list, the two chats rows of it"), listed);
    // a click on a chat row of that list selects the chat on the page (one it did not select)
    let before = ui.state().await?.selected;
    let pick = if before.as_deref() == Some(B) { A } else { B };
    let main = row(pick).part("row-main");
    let mut ok = main.shown().await?;
    if ok {
        main.click().await?;
        ok = ui.until(20.0, || async { Ok(ui.state().await?.selected.as_deref() == Some(pick)) }).await?;
    }
    info.insert(format!("{tag} pick"), json!({"before": before, "picked": pick, "after": ui.state().await?.selected, "leaves": ui.leaves().await?}));
    r.set(&format!("{tag}: 4b a click on a chat row of that list selects the chat on the page"), ok);
    info.insert(
        format!("{tag} not here"),
        json!("checks 1b-6 of the column's list (its switches, filter and file rows), 8 and 9 are the wide run's: under 768px no sidebar is drawn (sideHidden, canvas_state.js); the list the column view draws is the same renderer, and the chats' states and the job row it draws do not depend on the page's width"),
    );
    Ok(())
}

/// The two chats, SEEDED as record files under the canvas, as products declare agents: each chat
/// (`ai_chat.tools`), its provider beneath it, every line declared in the record itself (the peer's
/// `send`, the chat's memory, prompt file and provider; its question to the person is its own). The
/// host is down while they are written and boots on them.
async fn make_chats(rig: &mut Rig, stub_url: &str, info: &mut Map<String, Value>) -> Result<()> {
    let mem = json!({"call": ["append", "read", "copy", "search"]});
    rig.stop().await;
    for (id, peer) in [(B, A), (A, B)] {
        let provider = format!("{id}_provider");
        let chat = json!({"id": id, "handler_module": "ai_chat.tools", "model": "stub", "context_window": 32768,
            "transport_retries": 1, "memory_store_id": "memory", "file_bridge_id": "prompt_file", "system_prompt_file": "prompt.md",
            "provider_id": provider,
            "can": {"memory": mem, "prompt_file": {"call": ["read", "watch"]}, provider.as_str(): {"call": ["complete", "watch", "capabilities"]}, peer: {"call": ["send"]}, EXEC: {"call": ["start"]}, "files": {"update": ["root", "allow"]}}});
        let backend = json!({"id": provider, "handler_module": "vllm_backend.tools", "endpoint": stub_url, "model": "stub", "context_window": 32768, "max_tokens": 4096,
            "kv_slots": 4, "kv_overflow": "evict", "memory_store_id": "memory", "can": {"memory": mem}});
        rig.seed_host_agent(FOLDER, &chat)?;
        rig.seed_host_agent(&format!("{FOLDER}/agents/{id}"), &backend)?;
    }
    let exec = json!({"id": EXEC, "handler_module": "exec_bridge.tools", "cwd": ".", "inherit_env": ["*"], "allowed": [format!("^sleep {JOB_SECS}$")]});
    rig.seed_host_agent(FOLDER, &exec)?;
    info.insert("seeded".into(), json!([A, B, EXEC]));
    rig.start().await
}

/// THE GROUP'S LAUNCH (#925), what this case needs at boot and no page call can make: the tree
/// cell, seeded as the blueprint grants the sidebar's agent list (`agents`): the files agent it
/// shows, and its own lines on the kernel tree (its `tree` and `chats` reads) and on the files (the
/// canvas it sits in holds both: the cap); the project's `files` agent placed in the canvas; the
/// two chats with their lines on the stub at `stub_url`, and the exec agent ([`make_chats`]).
///
/// # Errors
/// The host did not come up on them.
pub async fn launch(rig: &mut Rig, stub_url: &str, info: &mut Map<String, Value>) -> Result<()> {
    let (x, y, w, h) = TREE_CELL.1;
    let tree = json!({"id": TREE_CELL.0, "handler_module": TREE_MODULE, "files_id": "files", "x": x, "y": y, "w": w, "h": h,
                      "can": {ROOT: call(&["reflect"]), "files": call(&["list", "watch_path", "unwatch_path"])}});
    // its cases draw the lists beside the canvas, the view switch and fit
    rig.lists = true;
    rig.init(&[tree], &[], false).await?;
    // the list sees only the canvas: the project's `files` agent is placed inside it
    rig.adopt(&["files"]).await?;
    make_chats(rig, stub_url, info).await
}

/// #1327, THE START: the page opens on a cell the compact list has no row for (the exec agent, a tool under
/// the canvas: the files and the two chats are hidden for this page), so the list picks its first chat, as a
/// click would: the page selects it, and wide fit draws it, its text box there. A reload starts the same
/// way; a row the person clicks then stays the one selected. The cells are shown again after it.
async fn start(rig: &mut Rig, cfg: &ui_registry::Config, run: Run, r: &mut Pre<'_>, info: &mut Map<String, Value>, tag: &str) -> Result<()> {
    let hidden = ["files", A, B];
    for id in hidden {
        rig.page_call(CANVAS, CANVAS, json!({"type": "hide", "id": id})).await?;
    }
    let rp = rig.run_page(cfg, run, &[]).await?;
    let res = started(rig, &rp, r, info, tag, run == Run::Narrow).await;
    rig.close_page(rp).await?;
    for id in hidden {
        rig.page_call(CANVAS, CANVAS, json!({"type": "show", "id": id})).await?;
    }
    res
}

async fn started(rig: &Rig, pg: &Page, r: &mut Pre<'_>, info: &mut Map<String, Value>, tag: &str, narrow: bool) -> Result<()> {
    let ui = Ui::new(pg);
    ui.until(30.0, || async { ui.canvas().present().await }).await?;
    ui.hooked(30.0).await?;
    // the start is fit's (a view this browser chose before stands): fit chosen, then the page opened again
    if !narrow && ui.state().await?.view_mode.chosen != "fit" {
        ui.canvas().set_view_mode("fit").await?;
        pg.open(&rig.url).await?;
        ui.until(30.0, || async { ui.canvas().present().await }).await?;
        ui.hooked(30.0).await?;
    }
    let chat = |id: &str| id == A || id == B;
    let on_chat = || async { Ok(ui.state().await?.selected.as_deref().is_some_and(chat)) };
    let first = if ui.until(30.0, on_chat).await? { ui.state().await?.selected.unwrap_or_default() } else { String::new() };
    let other = if first == A { B } else { A };
    info.insert(format!("{tag} start"), json!({"selected": ui.state().await?.selected, "frames": ui.state().await?.frames, "mode": ui.state().await?.view_mode.shown}));
    if narrow {
        r.set(&format!("{tag}: 0a under 768px the page starts on the list's first chat when the list has no row for its first column"), !first.is_empty());
        return Ok(());
    }
    let list = ui.agents_list();
    let marked = !first.is_empty() && ui.until(20.0, || async { Ok(list.selected().await?.as_deref() == Some(first.as_str())) }).await?;
    let text = ui.chat_of(&first).part("text")?;
    let drawn = marked && ui.until(20.0, || async { Ok(ui.state().await?.frames == [first.clone()] && text.shown().await?) }).await?;
    r.set(&format!("{tag}: 0a the page starts on the list's first chat when the list has no row for the cell fit would show: its row marked, its chat drawn with its text box"), marked && drawn);
    // a reload starts the same way
    pg.open(&rig.url).await?;
    ui.hooked(30.0).await?;
    let again = !first.is_empty() && ui.until(30.0, || async { Ok(ui.state().await?.selected.as_deref() == Some(first.as_str()) && list.selected().await?.as_deref() == Some(first.as_str())) }).await?;
    // the person's click wins and stays
    let mut kept = again && ui.until(20.0, || async { list.row(other).shown().await }).await?;
    if kept {
        list.click(other).await?;
        kept = ui.until(20.0, || async { Ok(ui.state().await?.selected.as_deref() == Some(other)) }).await?;
        pg.frames(12).await?;
        kept &= ui.state().await?.selected.as_deref() == Some(other) && list.selected().await?.as_deref() == Some(other);
    }
    info.insert(format!("{tag} start_after"), json!({"selected": ui.state().await?.selected, "list": list.selected().await?}));
    r.set(&format!("{tag}: 0b a reload starts the same way, and a row the person clicks then stays the one selected"), again && kept);
    Ok(())
}

/// THE CASE (#925): the project's files written (`docs/a.md` is this case's own), then the list in
/// each Chrome run on the launch [`launch`] made. Its last page (a failed run's too) clears the
/// page's storage as it closes: the next case opens a fresh page.
///
/// # Errors
/// A page or a call failed.
pub async fn case(on: On<'_>) -> Result<()> {
    let On { rig, mut r, info, .. } = on;
    let r = &mut r;
    std::fs::create_dir_all(rig.proj.join("docs"))?;
    std::fs::write(rig.proj.join("docs").join("a.md"), "# a\n")?;
    std::fs::write(rig.proj.join("notes.txt"), "notes\n")?;
    let (cfg, all) = ui_registry::load(&fantastic_e2e::repo_root())?;
    let runs = ui_registry::runs_of(&cfg, &all, TEST)?;
    let last = runs.len().checked_sub(1);
    let mut started = false;
    if let Some(why) = ui_registry::no_webkit(&all, TEST) {
        info.insert("webkit run".into(), json!(why));
    }
    for (i, run) in runs.into_iter().enumerate() {
        let tag = run.name();
        // the tree cell is the narrow page's only agents list; on the wide page the list read is the
        // column's, and the tree cell's (drawn first, with the same rows) stays hidden
        let shown = if run == Run::Narrow { "show" } else { "hide" };
        rig.page_call(CANVAS, CANVAS, json!({"type": shown, "id": TREE_CELL.0})).await?;
        // #1327: the start, on a page of its own (the first wide run, where no view was chosen yet, and the narrow one)
        if run == Run::Narrow || !std::mem::replace(&mut started, true) {
            start(rig, &cfg, run, r, info, tag).await?;
        }
        let rp = rig.run_page(&cfg, run, &[]).await?;
        let res = if run == Run::Narrow { narrow(&rp, r, info, tag).await } else { drive(rig, &rp, r, info, tag).await };
        let errs = page_errors(&rp.logs());
        info.insert(format!("{tag} page_errors"), json!(errs));
        if Some(i) == last || res.is_err() {
            reset::clear_page(rig, rp).await?;
        } else {
            rig.close_page(rp).await?;
        }
        res?;
        r.set(&format!("{tag}: 7 no page error"), errs.is_empty());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pick(text: &str) -> (String, Plan) {
        responder(&json!({"messages": [{"content": text}]}))
    }

    #[test]
    fn the_marker_picks_the_answer() {
        assert_eq!(pick("S_SLOW").1, Plan::stalled(6.0));
        assert_eq!(pick("S_SLOWB").1, Plan::stalled(8.0));
        assert!(pick("S_SLOWB").0.contains(A) && pick("S_SLOWB").0.contains("S_BACK"));
        assert_eq!(pick("S_WRITE").1, Plan::stalled_mid(6.0));
        assert!(pick("S_RETRY").1.cut);
        assert!(pick("[retry 1/1] the link dropped").1.cut);
        assert_eq!(pick("S_DEAD").0, "");
        assert_eq!(pick("[reply to 1]").0, "noted".to_string());
        assert!(pick("S_HANDOFF").0.contains(B) && pick("S_HANDOFF").0.contains("S_SLOWB"));
        assert_eq!(pick("S_ASK").0, ASK);
        assert!(pick("S_JOB").0.contains(EXEC) && pick("S_JOB").0.contains(r#""start""#));
        assert!(pick(r#"S_FILES {"root":"docs"}"#).0.contains(r#""id":"files","root":"docs"}}"#));
        assert_eq!(pick("anything").0, "ok".to_string());
    }

    #[test]
    fn states_are_a_subsequence() {
        let got: Vec<String> = ["active:thinking", "done:done", "active:thinking", "done:done"].iter().map(|s| (*s).to_string()).collect();
        assert!(in_order(&got, &["done:done", "active:thinking", "done:done"]));
        assert!(!in_order(&got, &["done:done", "failed:failed"]));
    }

    #[test]
    fn a_look_wants_every_part_of_the_design() {
        let x = json!({"kind": "done", "glyph": "\u{2713}", "shown": true, "bg": "rgb(1)", "fg": "rgb(2)", "sub": "done",
            "ring": "rgb(9) 0px 0px 0px 2px", "face": "none", "gl": "gl ol", "ol_bg": "rgb(1)", "ol_img": "none", "ol_inset": "-3px -3px", "ol_pad": "1.5px",
            "tok": {"ok": "rgb(1)", "ok_on": "rgb(2)", "raised": "rgb(9)"}});
        assert!(look(&x, "done", "\u{2713}", "ok", "ok_on", "done"));
        assert!(!look(&x, "failed", "\u{2713}", "ok", "ok_on", "done"));
        assert!(!ringed(&json!({"gl": "gl ol ray"}), "ok"));
    }
}
