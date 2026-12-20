//! E158 sidebar_render — the agents list as drawn in the canvas's left column, beside the kernels list and the canvas (#608, #698, #714, #904).
//!
//! Why whole product: the agents list is drawn by its renderer in the real page and read through the semantic driver, with two AI chats on a scripted model.
//!
//! The page opens in the fit layout `kernels | agents | canvas`; the agents list is the middle
//! column. Parts 1 to 6 drive the list (its switches, filter, the agent and file rows, a row
//! click that opens its view on the canvas); part 8 (#714) drives two AI chats over a scripted
//! model (the parity OpenAI chat stub, no GPU) through the design's agent states on their real
//! paths, and checks each chat row's badge in the list.

use fantastic_e2e::browser::canvas::page_call;
use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::rig::{Rig, FOLDER};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::mocks::{newest_message, Mock, Plan, DONE};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::{Ui, Q};
use fantastic_e2e::value::truthy;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "sidebar_render", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// A's question to the person: its own `inquiry`, sent to itself (#1260).
const ASK: &str = r#"{"name":"send","arguments":{"routing":{"target_id":"c714a"},"payload":{"type":"inquiry","text":"Which colour?","kind":"single","options":["red","blue"]}}}"#;
/// The two chats: A drives the states, B is the work A waits on.
const A: &str = "c714a";
const B: &str = "c714b";
/// The exec agent A may start one job on (#1002): its row shows the live job, then drops it.
const EXEC: &str = "c1002_exec";
/// The one line it allows, and the seconds that job runs.
const JOB_SECS: u32 = 8;
/// A hands B a slow message and ends its answer (#795: `done`); B's answer to it is a message to A,
/// which wakes A (an ack of a message to another AI wakes nothing, so B hands its answer back).
fn handoff() -> String {
    format!(r#"{{"name":"send","arguments":{{"routing":{{"target_id":"{B}"}},"payload":{{"type":"send","text":"S_SLOWB"}}}}}}{{"name":"done","arguments":{{}}}}"#)
}

/// The scripted model: the newest message's marker picks the answer.
fn responder(req: &Value) -> (String, Plan) {
    let last = newest_message(req);
    if last.starts_with("[reply to") {
        return (format!("noted {DONE}"), Plan::default());
    }
    if last.contains("S_SLOWB") {
        return (format!(r#"slow b {{"name":"send","arguments":{{"routing":{{"target_id":"{A}"}},"payload":{{"type":"send","text":"S_BACK"}}}}}}{DONE}"#), Plan::stalled(8.0));
    }
    if last.contains("S_SLOW") {
        return (format!("slow {DONE}"), Plan::stalled(6.0));
    }
    if last.contains("S_WRITE") {
        return (format!("line one\nthe rest {DONE}"), Plan::stalled_mid(6.0));
    }
    // the link retry asks again with the harness's own `[retry n/m]` note after the message: it dies again
    if last.contains("S_RETRY") || last.starts_with("[retry ") {
        return ("a stream that dies".to_string(), Plan::cut());
    }
    // an empty answer is re-asked inside its pass (#795): it stays empty
    if last.contains("S_DEAD") || last.starts_with("[no call was dispatched]") {
        return ("".to_string(), Plan::default());
    }
    if last.contains("S_JOB") {
        return (format!(r#"{{"name":"send","arguments":{{"routing":{{"target_id":"{EXEC}"}},"payload":{{"type":"start","command":"sleep","args":["{JOB_SECS}"]}}}}}}{DONE}"#), Plan::default());
    }
    if last.contains("S_HANDOFF") {
        return (handoff().to_string(), Plan::default());
    }
    if last.contains("S_ASK") {
        return (ASK.to_string(), Plan::default());
    }
    (format!("ok {DONE}"), Plan::default())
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
async fn states(rig: &mut Rig, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let port = rig.port;
    let ui = Ui::new(pg);
    let list = ui.agents_list();
    let p8 = Part8 { pg };
    list.set_filter("").await?;
    list.set_files(false).await?;
    list.set_full(false).await?;
    r.set(
        "8a the two chats are rows of the list, at rest: no badge, no word",
        pg.until_fn(30.0, || async {
            Ok(list.row(A).present().await? && list.row(B).present().await? && !list.badge_shown(A).await? && list.word_of(A).await?.is_none() && list.word_of(B).await?.is_none())
        })
        .await?,
    );
    list.watch_states(&[A, B]).await?;

    // Working: thinking while the model has not answered; a second message meanwhile is stored
    // and read by the next pass
    let slow = spawn_send(port, "S_SLOW");
    r.set("8b Working: the spinner, the word thinking", p8.state(A, "active", Some("thinking"), 20.0).await?);
    let x = p8.now("thinking", info).await?;
    r.set(
        "8b2 the spinner is the accent ring that spins (no glyph)",
        truthy(&x)
            && x["glyph"] == ""
            && x["anim"] == "spin"
            && x["border"].as_str().zip(x["tok"]["accent"].as_str()).is_some_and(|(b, a)| b.ends_with(a))
            && x["ring"].as_str().zip(x["tok"]["raised"].as_str()).is_some_and(|(b, a)| b.starts_with(a)),
    );
    let gl = words(&x["gl"]);
    r.set(
        "8b3 Working's outline: a ray running round the tile (accent over the faint line)",
        truthy(&x)
            && gl.len() >= 2
            && gl[gl.len() - 2..] == ["ol", "ray"]
            && x["ol_anim"] == "ray"
            && starts(&x["ol_img"], "conic-gradient")
            && x["ol_img"].as_str().zip(x["tok"]["accent"].as_str()).is_some_and(|(i, a)| i.contains(a)),
    );
    let second = spawn_send(port, "S_AGAIN");
    r.set("8c Working: a message sent while a pass runs leaves the tile Working (read by the next pass)", p8.state(A, "active", None, 20.0).await?);
    info.insert("slow".into(), joined(slow).await);
    info.insert("again".into(), joined(second).await);

    // Done: a call that completed keeps the check until the next call
    r.set("8d Done: a call that completed, the check on ok", p8.ends(0, &["active:thinking", "done:done"], 30.0).await?);
    pg.frames(6).await?;
    let x = p8.now("done", info).await?;
    r.set("8d2 kept after the call: the check on ok, the word done", look(&x, "done", "\u{2713}", "ok", "ok_on", "done"));

    // Working: writing while the answer streams
    let n = p8.seen().await?.len();
    let write = spawn_send(port, "S_WRITE");
    r.set("8e Working: the spinner, the word writing (the answer streams)", p8.state(A, "active", Some("writing"), 20.0).await?);
    info.insert("write".into(), joined(write).await);
    p8.ends(n, &["active:writing", "done:done"], 30.0).await?;

    // Working: retrying after a stream that died; then Failed when the retry dies too
    let n = p8.seen().await?.len();
    let retry = spawn_send(port, "S_RETRY");
    r.set("8f Working: the spinner, the word retrying (a dropped stream)", p8.state(A, "active", Some("retrying"), 20.0).await?);
    // the link retry dies too: the call fails, and nothing re-runs it (#795)
    r.set("8g Failed: the retry died too, the cross on error", p8.ends(n, &["active:retrying", "failed:failed"], 45.0).await?);
    info.insert("retry".into(), joined(retry).await);
    pg.frames(6).await?;
    let x = p8.now("failed", info).await?;
    r.set("8g2 kept after the call: the cross on error, the word failed", look(&x, "failed", "\u{d7}", "error", "accent_on", "failed"));

    // An empty answer is no call: re-asked inside its pass (Working, retrying), then the
    // harness stops the pass (Failed, #795)
    let n = p8.seen().await?.len();
    let dead = spawn_send(port, "S_DEAD");
    r.set(
        "8h an empty answer is re-asked (Working, retrying), then the pass is stopped (Failed)",
        p8.ends(n, &["active:thinking", "active:retrying", "failed:failed"], 30.0).await?,
    );
    info.insert("dead".into(), joined(dead).await);

    // A hands B a slow message and ends its answer with `done` (#795): B thinks meanwhile,
    // A's own call has ended (Done); B's answer wakes A: Working, then Done
    let n = p8.seen().await?.len();
    let wait = spawn_send(port, "S_HANDOFF");
    r.set("8i the chat it handed work to is Working, thinking", p8.state(B, "active", Some("thinking"), 20.0).await?);
    info.insert("handoff".into(), joined(wait).await);
    let woke = p8.ends(n, &["done:done", "active:thinking", "done:done"], 30.0).await?;
    r.set("8i2 A ended its answer (Done), then B's answer woke it: Working, then Done", woke);

    // Asks you: the chat's question to the person; the answer takes the badge away
    let n = p8.seen().await?.len();
    let ask = spawn_send(port, "S_ASK");
    r.set("8j Asks you: the ? on warn, the word asks you", p8.state(A, "ask", None, 30.0).await?);
    pg.frames(6).await?;
    let x = p8.now("ask", info).await?;
    r.set("8j2 drawn as the design: ? on warn", look(&x, "ask", "?", "warn", "warn_on", "asks you"));
    let inq = rig.cell_call(A, json!({"type": "inquiries"})).await?["inquiries"].as_array().cloned().unwrap_or_default();
    info.insert("inquiries".into(), json!(inq));
    let mine: Vec<&Value> = inq.iter().filter(|q| q["asker"] == A).collect();
    if let Some(q) = mine.first() {
        // the person answers in the chat: a message with the question's `re` (#1260)
        info.insert("answered".into(), rig.page_call("canvas_root", A, json!({"type": "send", "text": "red", "client_id": "e158", "re": q["re"]})).await?);
    }
    r.set("8j3 the answer takes the ? away", pg.until_fn(30.0, || async { Ok(list.badge_kind(A).await?.as_deref() != Some("ask")) }).await?);
    info.insert("ask".into(), joined(ask).await);
    r.set("8j4 the answer wakes it: Done", p8.ends(n, &["ask:asks you", "done:done"], 30.0).await?);
    info.insert("seen".into(), json!(p8.seen().await?));
    Ok(())
}

/// Part 9 (#1002): a scripted chat starts a job on an exec agent; the exec agent's row in the list
/// shows the job while it runs and not once it has ended.
async fn job_row(rig: &Rig, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let list = Ui::new(pg).agents_list();
    let row = list.row(EXEC);
    // the compact list shows tool agents only under a chat; the exec agent sits under the canvas, so the whole tree
    list.set_full(true).await?;
    r.set("9a the exec agent is a row of the list, showing no job at rest", pg.until_fn(30.0, || async { Ok(row.present().await? && !row.text().await?.unwrap_or_default().contains("job")) }).await?);
    let send = spawn_send(rig.port, "S_JOB");
    let shown = pg.until_fn(30.0, || async { Ok(row.text().await?.unwrap_or_default().contains("1 job")) }).await?;
    info.insert("job_row".into(), json!(row.text().await?));
    r.set("9b the chat's job shows on the exec agent's row while it runs: 1 job", shown);
    info.insert("job_send".into(), joined(send).await);
    let gone = pg.until_fn(f64::from(JOB_SECS) + 30.0, || async { Ok(!row.text().await?.unwrap_or_default().contains("job")) }).await?;
    info.insert("job_row_after".into(), json!(row.text().await?));
    let status = rig.cell_call(EXEC, json!({"type": "status"})).await?;
    info.insert("job_status".into(), status.clone());
    let running = status["jobs"].as_array().map_or(0, |j| j.iter().filter(|x| x["status"] == "running").count());
    r.set("9c the row drops the job once it ended (and the exec agent holds none running)", gone && running == 0);
    Ok(())
}

async fn drive(rig: &mut Rig, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let ui = Ui::new(pg);
    let list = ui.agents_list();
    let canvas = ui.canvas();
    // the page draws the canvas's cells before its column, and the canvas's own tree cell is an
    // agents list too: the list read here is the one in the agents column, and the column (its
    // width fixed once drawn) has pushed the canvas and its view switch to their place before a click
    let in_column = ui.at(&[Q::of("agents", "slot"), Q::part("agents-list")]);
    r.set("1a the agents list is drawn in its column on the fresh canvas", pg.until_fn(40.0, || async { in_column.shown().await }).await?);
    // the page opens in fit (#905): a row's view is a cell of the free canvas, which a person picks with the view switch
    canvas.set_view_mode("spatial").await?;
    r.set("1a2 beside the canvas: the column does not cover it", canvas.present().await? && !canvas.full_view().await?);
    let parts = [list.has_title().await?, list.has_filter().await?, !list.files_on().await?];
    info.insert("parts".into(), json!(parts));
    r.set("1b title, filter, the Files switch (off)", parts.iter().all(|p| *p));
    r.set("1c the Waiting for you box is hidden while nothing asks", !list.waiting_shown().await?);

    // the list opens compact (each top-level agent heads a group with its subtree); Full shows the whole kernel tree
    r.set("1d the list opens compact (the Full switch off)", !list.full_on().await?);
    list.set_full(true).await?;
    let ok = pg.until_fn(20.0, || async { Ok(list.row("files").present().await? && list.row("canvas_root").present().await?) }).await?;
    r.set("1e the Full switch on: the canvas and files agents are rows", ok);
    let rows = list.rows().await?;
    info.insert("rows".into(), json!(rows));
    r.set("2a agent rows are drawn: the root first, then the canvas and files", rows.len() > 2 && rows.iter().any(|x| x == "canvas_root") && rows.iter().any(|x| x == "files"));
    r.set("2b no file row while the switch is off", ui.files().rows().await?.is_empty());

    list.set_files(true).await?;
    let files = ui.files();
    r.set("3a the Files switch on", list.files_on().await?);
    r.set(
        "3b the project's files are rows inside the list",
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
    r.set("3c they sit one level under the files agent", below);
    // a row below the fold is wheeled in first, as a person scrolls to it before a click
    list.wheel_to(&files.row("docs")).await?;
    files.row("docs").part("row-main").click().await?;
    r.set("3d a folder opens in place", pg.until_fn(20.0, || async { files.row("docs/a.md").present().await }).await?);

    // a row click selects the agent; the view mode decides what that draws: fit shows it in the pane
    canvas.set_view_mode("fit").await?;
    list.wheel_to(&list.row(B)).await?;
    list.click(B).await?;
    r.set(
        "4b a click on a chat row opens its view: the page selects the chat and draws its cell",
        pg.until_fn(20.0, || async {
            let st = ui.state().await?;
            Ok(st.selected.as_deref() == Some(B) && st.frames.iter().any(|f| f == B))
        })
        .await?,
    );
    r.set("4b2 as a cell, not full screen", !canvas.full_view().await?);
    r.set("4c and the row is selected", pg.until_fn(10.0, || async { Ok(list.selected().await?.as_deref() == Some(B)) }).await?);
    canvas.set_view_mode("spatial").await?;

    list.wheel_to(&files.row("docs/a.md")).await?;
    files.open("docs/a.md").await?;
    r.set(
        "5e a file's open button opens it on the canvas: a previewer of the file is a cell, drawn",
        pg.until_fn(20.0, || async {
            let st = ui.state().await?;
            Ok(st.open_files.iter().any(|f| f.path.as_deref().is_some_and(|p| p.ends_with("docs/a.md")) && st.frames.contains(&f.cell)))
        })
        .await?,
    );

    // the open state of the list (its switches, the folders) is the page's own and is not kept: after a reload the list draws again
    pg.open(&rig.url).await?;
    r.set("5a after a reload the list draws again", pg.until_fn(40.0, || async { in_column.shown().await }).await?);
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
        "6a the filter narrows the list to the match and the rows above it",
        pg.until_fn(10.0, || async { Ok(files.row("docs/a.md").present().await? && !files.row("notes.txt").present().await? && files.rows().await?.len() < 12) }).await?,
    );

    states(rig, pg, r, info).await?;
    job_row(rig, pg, r, info).await?;

    let errs = page_errors(&pg.logs());
    r.set("7 no page error", errs.is_empty());
    info.insert("page_errors".into(), json!(errs));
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
            "can": {"memory": mem, "prompt_file": {"call": ["read", "watch"]}, provider.as_str(): {"call": ["complete", "watch", "capabilities"]}, peer: {"call": ["send"]}, EXEC: {"call": ["start"]}}});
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

async fn run(rig: &mut Rig, stub_url: &str, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    std::fs::create_dir(rig.proj.join("docs"))?;
    std::fs::write(rig.proj.join("docs").join("a.md"), "# a\n")?;
    std::fs::write(rig.proj.join("notes.txt"), "notes\n")?;
    rig.init(&[], &[], true).await?;
    // the list sees only the canvas: the project's `files` agent is placed inside it
    rig.adopt(&["files"]).await?;
    make_chats(rig, stub_url, info).await?;
    let rp = rig.page(1600, 900, &[]).await?;
    let res = drive(rig, &rp, r, info).await;
    rig.close_page(rp).await?;
    res
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.page_hook = true;
    rig.build(&["vllm"], None).await?;
    let stub = Mock::vllm("stub").await?;
    stub.set_script(responder);
    let stub_url = stub.url();
    rig.make_home()?;
    let (mut r, mut info) = (Checks::default(), Map::new());
    let res = run(&mut rig, &stub_url, &mut r, &mut info).await;
    rig.stop().await;
    stub.write_requests(&rig.art.join("stub").join("stub"))?;
    stub.stop();
    res?;
    Ok(r.finish(&mut rig, info, 12000))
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
        assert_eq!(pick("[no call was dispatched]\nx").0, "");
        assert_eq!(pick("[reply to 1]").0, format!("noted {DONE}"));
        assert!(pick("S_HANDOFF").0.contains(B) && pick("S_HANDOFF").0.contains("S_SLOWB"));
        assert_eq!(pick("S_ASK").0, ASK);
        assert!(pick("S_JOB").0.contains(EXEC) && pick("S_JOB").0.contains(r#""start""#));
        assert_eq!(pick("anything").0, format!("ok {DONE}"));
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
