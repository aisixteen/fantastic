//! E353 page_details — the cases of the group `probe.rs` runs (#351). Each reads one small promise of the
//! canvas page from what the page drew, and names its checks `<case id>: <check>`.
//!
//! E353_newest (#217): a chat whose rows fill several pages of its history is opened: the view stands at its
//! newest message. The rows are messages sent to the chat before any page is open.
//!
//! E353_finished (#983): a chat runs a command through an exec agent; the message the exec agent sends it when the
//! command has ended is a muted row with its result laid out, beside the person's own bubble.
//!
//! E353_steady (#989): a chat is held in the middle of its answer, and the agent list says the phase the chat has once more;
//! then the model stops while a call of it is out.
//! That reaches the page, and the chat's row in the list stays the very element it was, so its animation runs on.
//!
//! E353_goes_on (#1519): a chat makes two calls, goes on from the first reply with a command of a minute, and the second
//! reply comes: it is read and answered while that command runs. The command's own end is read too.
//!
//! E353_icon (#984): the page's head links an icon, and the link answers with an image the browser decodes.
//!
//! E353_hidden (#1251): the person hides a part of the sidebar, then the canvas says its `redraw` of the sidebar, as it does
//! when a renderer came again: the page draws the sidebar anew, without a reload, and the part is still hidden.
//!
//! E353_folders (#222): two folders are open in a file tree when the page is reloaded: the same two are open. One of them
//! is deleted while the page is away: the other is open, the deleted one is not there, and the page logs no error.
//!
//! E353_opens (#1469): the person opens any agent. Every agent of the shipped tree answers the page's `reflect`, and its
//! view, when its bundle ships one, comes to the page; then each row of the agents list is clicked, and what opens is the
//! agent, never a refusal. No key comes to the page: `get` on a key store is refused. A terminal it opened and left runs
//! on to its end (#1522).

use fantastic_e2e::browser::canvas::{emit_on, CANVAS};
use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::{chat_pair, with, Rig, FOLDER};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::kernel_fx;
use fantastic_e2e::mocks::{newest_message, Mock, Plan};
use fantastic_e2e::ui::{files, js, Ui};
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::time::Duration;

/// The chat of [`newest`].
const LONG: &str = "chat_e353_long";
/// The chat of [`finished`], and the exec agent it may run one command through.
const RUNS: &str = "chat_e353_runs";
const EXEC: &str = "e353_exec";
/// What that command prints.
const PRINTS: &str = "e353-the-job-ran";
/// The person's message that has [`RUNS`] start it.
const RUN_IT: &str = "e353 run the command";
/// The chat of [`steady`], the answer it is held in after the first line, the phase it has meanwhile, and that phase's word
/// on its row.
const HELD: &str = "chat_e353_held";
const TWO_LINES: &str = "the first line of it\nthe rest";
const PHASE: &str = "streaming";
const WORD: &str = "writing";
/// The person's message that has [`HELD`] run [`SLOW`], so its reply is out for a while.
const WAIT_FOR_IT: &str = "e353 run the slow one";
const SLOW: [&str; 2] = ["sleep", "4"];
/// The chat of [`goes_on`], the person's message that has it make its two calls, and what it says to each reply.
const GOES_ON: &str = "chat_e353_goes_on";
const BOTH: &str = "e353 run both";
const SAID: [&str; 3] = [
    "the quick one is in, now the long one",
    "the second one is in",
    "the long one is in",
];
/// What runs in [`EXEC`] until the test stops it.
const LASTS: [&str; 2] = ["sleep", "60"];
/// A terminal's program in [`EXEC`]: it waits for a line, then prints four times what a viewer may leave unread.
const FLOODS: &str = "read go; head -c 400000 /dev/zero | tr '\\0' x";
/// The sidebar, whose lists [`hidden`] hides, and the agents list in it.
const SIDEBAR: &str = "sidebar";
const LIST: &str = "agents";
/// The file tree of [`folders`], and the folders of the project it shows: two are opened, the second of them is deleted
/// later, and the third stays closed.
const TREE: &str = "e353_tree";
const STAYS: &str = "e353_alpha";
const GOES: &str = "e353_beta";
const CLOSED: &str = "e353_gamma";
/// Where every chat stands: one is shown at a time.
const AT: [i64; 4] = [300, 200, 440, 520];
/// How many rows the view asks its chat's history for (`historyTail`'s `keep`, `chat_renderer.js`).
const KEEP: i64 = 300;
/// How many pages of the history the old rows fill at least.
const PAGES: usize = 3;
/// The newest message, and what the model answers it.
const LAST: &str = "e353 the last question";
const ANSWER: &str = "e353 the last answer";

/// The cells of case `id`, the only ones its page shows.
pub fn shown(id: &str) -> &'static [&'static str] {
    match id {
        "E353_newest" => &[LONG],
        "E353_finished" => &[RUNS],
        "E353_steady" => &[HELD],
        "E353_goes_on" => &[GOES_ON],
        _ => &[],
    }
}

/// Chat `id` on the stub at `url`, with `lines` of its own and `fields` over its record: its
/// cell, and its provider beneath it.
fn chat(url: &str, id: &str, lines: Value, fields: Value) -> (Value, (String, Value)) {
    let plug = json!({"handler_module": "vllm_backend.tools", "endpoint": url, "model": "stub", "context_window": 32768, "max_tokens": 4096, "kv_slots": 4, "kv_overflow": "evict"});
    let map = |v: Value| v.as_object().cloned().unwrap_or_default();
    let (cell, provider) = chat_pair(&map(plug), id, &map(lines), None);
    let at = json!({"x": AT[0], "y": AT[1], "w": AT[2], "h": AT[3]});
    (
        with(with(cell, fields), at),
        (format!("{FOLDER}/agents/{id}"), provider),
    )
}

/// What the launch seeds: the chats' cells, and the agents beneath them.
pub fn seeds(url: &str) -> (Vec<Value>, Vec<(String, Value)>) {
    let chats = [
        chat(url, LONG, json!({}), json!({})),
        chat(url, RUNS, json!({EXEC: {"call": ["start"]}}), json!({})),
        chat(url, HELD, json!({EXEC: {"call": ["run"]}}), json!({})),
        chat(url, GOES_ON, json!({EXEC: {"call": ["run"]}}), json!({})),
    ];
    let (mut cells, agents): (Vec<_>, Vec<_>) = chats.into_iter().unzip();
    cells.push(json!({"id": EXEC, "handler_module": "exec_bridge.tools", "cwd": ".", "inherit_env": ["*"], "allowed": [format!("^echo {PRINTS}$"), format!("^{}$", SLOW.join(" ")), format!("^{}$", LASTS.join(" ")), "^sh -c .*$"]}));
    (cells, agents)
}

/// The case `id` on the group's host: its page is closed with the origin's storage cleared.
///
/// # Errors
/// A page or a call failed, or a state the case starts from never came.
pub async fn case(
    id: &str,
    rig: &mut Rig,
    stub: &Mock,
    r: &mut Checks,
    info: &mut Map<String, Value>,
) -> Result<()> {
    let mut page = 0;
    match id {
        "E353_newest" => page = fill(rig, stub, info).await?,
        "E353_folders" => tree(rig).await?,
        _ => {}
    }
    let url = rig.url.clone();
    let rp = rig.page(1600, 1000, &[]).await?;
    let res = match id {
        "E353_newest" => newest(&rp, page, r, info).await,
        "E353_finished" => finished(stub, &rp, r, info).await,
        "E353_steady" => steady(stub, rig.port, &url, &rp, r, info).await,
        "E353_goes_on" => goes_on(rig, stub, &rp, r, info).await,
        "E353_icon" => icon(&rp, r, info).await,
        "E353_hidden" => hidden(rig.port, &rp, r, info).await,
        "E353_folders" => folders(rig, &rp, r, info).await,
        "E353_opens" => opens(rig, &rp, r, info).await,
        other => Err(format!("{other}: no such case in this group").into()),
    };
    reset::clear_page(rig, rp).await?;
    res
}

/// Whether chat `id` has no pass under way, within 60 s.
async fn rests(rig: &Rig, id: &str) -> Result<bool> {
    kernel_fx::until(Duration::from_secs(60), || async {
        let st = rig.cell_call(id, json!({"type": "status"})).await?;
        Ok(st["generating"] == json!(false))
    })
    .await
}

/// The history of [`LONG`], page by page as its view reads it, the newest page first: each page's rows.
async fn pages(rig: &Rig) -> Result<Vec<Vec<Value>>> {
    let mut out: Vec<Vec<Value>> = Vec::new();
    let mut ask = json!({"type": "history", "limit": KEEP});
    loop {
        let got = rig.cell_call(LONG, ask).await?;
        let rows = got["rows"]
            .as_array()
            .ok_or_else(|| format!("{LONG} history: {got}"))?;
        out.push(rows.clone());
        match got["next"].as_i64() {
            Some(before) => ask = json!({"type": "history", "before": before, "limit": KEEP}),
            None => return Ok(out),
        }
    }
}

/// The old rows, sent until they fill [`PAGES`] pages; then, with the chat at rest, the last question and its answer.
/// How many rows the newest page holds.
async fn fill(rig: &Rig, stub: &Mock, info: &mut Map<String, Value>) -> Result<usize> {
    stub.set_script(|req| {
        let said = if newest_message(req).contains(LAST) {
            ANSWER
        } else {
            "ok"
        };
        (said.to_string(), Plan::default())
    });
    let mut sent = 0;
    while pages(rig).await?.len() < PAGES {
        for _ in 0..20 {
            let text = format!("old note {sent}: {}", "a line of an older talk, ".repeat(6));
            rig.cell_call(
                LONG,
                json!({"type": "send", "text": text, "client_id": "outside"}),
            )
            .await?;
            sent += 1;
        }
    }
    if !rests(rig, LONG).await? {
        return Err(format!("{LONG} never came to rest after its old messages").into());
    }
    rig.cell_call(
        LONG,
        json!({"type": "send", "text": LAST, "client_id": "outside"}),
    )
    .await?;
    let answered = kernel_fx::until(Duration::from_secs(60), || async {
        let newest = pages(rig).await?.swap_remove(0);
        Ok(newest.last().is_some_and(|m| {
            m["role"] == "assistant" && m["head"].as_str().is_some_and(|t| t.contains(ANSWER))
        }))
    })
    .await?;
    if !answered {
        return Err(format!("{LONG} never stored the answer to its last message").into());
    }
    let sizes: Vec<usize> = pages(rig).await?.iter().map(Vec::len).collect();
    info.insert(
        "E353_newest: rows per page, newest first".into(),
        json!(sizes),
    );
    Ok(sizes[0])
}

/// #217: the page was opened on a chat with several pages of old rows, `page` of them on the newest one, and
/// nobody scrolled it.
async fn newest(
    pg: &Page,
    page: usize,
    r: &mut Checks,
    info: &mut Map<String, Value>,
) -> Result<()> {
    let ui = Ui::new(pg);
    let chat = ui.chat_of(LONG);
    if !chat.wait_drawn(30.0).await? {
        return Err(format!("the chat view {LONG} never drew").into());
    }
    let down = chat.part("down")?;
    let stands = || async {
        let seq = chat.sequence().await?;
        let n = seq.len();
        let last = n >= 2
            && seq[n - 1].0 == "assistant"
            && seq[n - 1].1.contains(ANSWER)
            && seq[n - 2].0 == "user"
            && seq[n - 2].1.contains(LAST);
        Ok(last && chat.at_end().await? && !down.shown().await?)
    };
    let opened = ui.until(30.0, stands).await?;
    chat.watch_way().await?;
    // it is there once the page has settled: the older pages drawn above it move its end, and the view glides there (#1518)
    pg.settled().await?;
    let stays = ui.until(5.0, stands).await?;
    let way = chat.way().await?;
    r.set(
        "E353_newest: 1 the chat opens at its newest message: its last two bubbles are the last question and its answer, and the view stands at its end",
        opened && stays,
    );
    // the rows of the older pages are drawn too, further up than the view reaches
    let seq = chat.sequence().await?;
    let older = seq.len() > page
        && seq
            .first()
            .is_some_and(|(role, text)| role == "user" && text.contains("old note "));
    let scrolled = chat
        .part("dialog")?
        .eval("(d) => ({top: d.scrollTop, height: d.clientHeight})")
        .await?;
    let above = scrolled["top"].as_f64() > scrolled["height"].as_f64();
    info.insert(
        "E353_newest: drawn".into(),
        json!({"bubbles": seq.len(), "first": seq.first(), "last": seq.last(), "scrolled": scrolled, "opened": opened, "stays": stays, "way": way}),
    );
    r.set(
        "E353_newest: 2 the older pages are drawn above it, out of the view",
        older && above,
    );
    Ok(())
}

/// #983: the person has the chat run a command; its end message reaches the chat as the exec agent sends it.
async fn finished(
    stub: &Mock,
    pg: &Page,
    r: &mut Checks,
    info: &mut Map<String, Value>,
) -> Result<()> {
    stub.set_script(|req| {
        let said = if newest_message(req).contains(RUN_IT) {
            format!(
                r#"{{"name":"send","arguments":{{"routing":{{"target_id":"{EXEC}"}},"type":"start","command":"echo","args":["{PRINTS}"]}}}}"#
            )
        } else {
            "noted".to_string()
        };
        (said, Plan::default())
    });
    let ui = Ui::new(pg);
    let chat = ui.chat_of(RUNS);
    if !chat.wait_drawn(30.0).await? {
        return Err(format!("the chat view {RUNS} never drew").into());
    }
    chat.say(RUN_IT).await?;
    let ended = |m: &Value| {
        m["text"]
            .as_str()
            .is_some_and(|t| t.starts_with("[exec job ") && t.contains(PRINTS))
    };
    let came = ui
        .until(45.0, || async {
            Ok(chat.user_looks().await?.iter().any(ended))
        })
        .await?;
    pg.settled().await?;
    let rows = chat.user_looks().await?;
    info.insert("E353_finished: rows".into(), json!(rows));
    let ends: Vec<&Value> = rows.iter().filter(|m| ended(m)).collect();
    let person = rows
        .iter()
        .find(|m| m["text"].as_str().is_some_and(|t| t.trim() == RUN_IT));
    let (Some(end), Some(person)) = (ends.first(), person) else {
        r.set(
            "E353_finished: 1 the end message of the command is one muted row, not the person's bubble",
            false,
        );
        return Ok(());
    };
    r.set(
        "E353_finished: 1 the end message of the command is one muted row, not the person's bubble",
        came && ends.len() == 1
            && end["muted"] == json!(true)
            && end["side"] == "left"
            && person["muted"] == json!(false)
            && person["side"] == "right"
            && end["back"] != person["back"],
    );
    // its head on a line of its own, then the result, one field a line
    let text = end["text"].as_str().unwrap_or_default();
    let (head, result) = text.split_once('\n').unwrap_or((text, ""));
    let fields: Value = serde_json::from_str(result).unwrap_or_default();
    let laid_out = fields.as_object().is_some_and(|o| {
        o.keys()
            .all(|k| result.lines().any(|l| l.starts_with(&format!("  {k:?}: "))))
    });
    r.set(
        "E353_finished: 2 its result is laid out under its head, a field a line",
        head.ends_with(" ended]") && laid_out && fields["exit_code"] == json!(0),
    );
    Ok(())
}

/// How many times the page was told that chat `id` is in `phase` (the agent list's `status_changed`).
fn told(pg: &Page, id: &str, phase: &str) -> usize {
    pg.ws_received()
        .iter()
        .filter_map(|f| serde_json::from_str::<Value>(f).ok())
        .filter(|f| {
            let p = &f["payload"];
            p["type"] == "status_changed" && p["agent"] == id && p["phase"] == phase
        })
        .count()
}

/// #989: the phase the chat already has is said again while its row's badge spins.
async fn steady(
    stub: &Mock,
    port: u16,
    url: &str,
    pg: &Page,
    r: &mut Checks,
    info: &mut Map<String, Value>,
) -> Result<()> {
    stub.set_script(|_| (TWO_LINES.to_string(), Plan::default()));
    let rest = stub.hold_rest(TWO_LINES);
    // the page's frames are kept from its first one on
    pg.cdp("Network.enable", json!({})).await?;
    pg.keep_ws_received();
    pg.open(url).await?;
    let ui = Ui::new(pg);
    let (chat, list) = (ui.chat_of(HELD), ui.agents_list());
    let (row, badge) = (list.row(HELD), list.row(HELD).part("row-badge"));
    let up = chat.wait_drawn(30.0).await? && ui.until(30.0, || async { row.shown().await }).await?;
    if !up {
        return Err(format!("the chat view {HELD} or its row in the agent list never drew").into());
    }
    chat.say("go").await?;
    // the sign on the picture (done has none, #1523) and the word under the name
    let says = |word: &'static str, kind: Option<&'static str>| async move {
        Ok(list.badge_kind(HELD).await?.as_deref() == kind
            && list.word_of(HELD).await?.as_deref() == Some(word))
    };
    if !ui.until(30.0, || says(WORD, Some("active"))).await? {
        rest.notify_one();
        return Err(format!("the row of {HELD} never said {WORD}").into());
    }
    // the list's own reads after the send have landed: each draws the rows anew
    pg.settled().await?;
    let marked = row.mark().await? && badge.mark().await?;
    let before = told(pg, HELD, PHASE);
    let once_more = json!({"type": "status_changed", "agent": HELD, "phase": PHASE});
    emit_on(port, &format!("/{CANVAS}/ws"), LIST, &once_more).await?;
    let again = ui
        .until(30.0, || async { Ok(told(pg, HELD, PHASE) > before) })
        .await?;
    pg.settled().await?;
    let same = row.marked().await? && badge.marked().await?;
    let still = says(WORD, Some("active")).await?;
    info.insert(
        "E353_steady: told".into(),
        json!({"at the mark": before, "after": told(pg, HELD, PHASE), "marked": marked, "same": same, "still": still}),
    );
    r.set(
        "E353_steady: 1 a chat at work says the phase it already has: its row and its spinning badge are the same elements",
        marked && again && same && still,
    );
    // the next phase is drawn: the list still follows the chat
    rest.notify_one();
    let done = ui.until(45.0, || says("done", None)).await?;
    r.set(
        "E353_steady: 2 the phase after it is drawn: the row says done",
        done,
    );
    // the model stops with a call out: the chat is not done before the reply came
    stub.set_script(|req| {
        let said = if newest_message(req).contains(WAIT_FOR_IT) {
            let [command, arg] = SLOW;
            format!(
                r#"{{"name":"send","arguments":{{"routing":{{"target_id":"{EXEC}"}},"type":"run","command":"{command}","args":["{arg}"]}}}}"#
            )
        } else {
            "it ran".to_string()
        };
        (said, Plan::default())
    });
    // another chat's row, which none of this is about (#1522)
    let other = list.row(RUNS);
    let other_marked = other.mark().await?;
    let dones = told(pg, HELD, "done");
    pg.js(&js::wrap(files::NOTE_SWEEPS)).await?;
    chat.say(WAIT_FOR_IT).await?;
    let waits = ui.until(30.0, || says("waiting", Some("active"))).await?;
    let early = told(pg, HELD, "done") - dones;
    // the chat reads which call is out from its stored rows, so its head may follow the list
    let state = chat.part("state")?;
    let head = ui
        .until(3.0, || async {
            Ok(state.text().await?.as_deref() == Some("waiting"))
        })
        .await?;
    let over = ui.until(45.0, || says("done", None)).await?;
    info.insert(
        "E353_steady: a call out".into(),
        json!({"waits": waits, "done told meanwhile": early, "head": head, "over": over}),
    );
    r.set(
        "E353_steady: 3 the model stopped and its call is still out: the row and the chat say waiting, and done only after the reply",
        waits && early == 0 && head && over,
    );
    r.set(
        "E353_steady: 5 the row of another chat is the same element through all of it",
        other_marked && other.marked().await?,
    );
    // the list says done as the reply is drawn: the light starts with the next frame
    let noted = || async { js::answer("the page", pg.js(&js::wrap(files::SWEEPS)).await?) };
    ui.until(5.0, || async {
        Ok(noted().await?.as_array().is_some_and(|a| !a.is_empty()))
    })
    .await?;
    let lights = noted().await?;
    info.insert("E353_steady: lights".into(), lights.clone());
    r.set(
        "E353_steady: 4 a light runs over the call when its late reply lands: seen from its start, moving, a second long (#1507)",
        lights.as_array().is_some_and(|a| {
            a.iter().any(|l| {
                l["name"] == "m-done"
                    && l["moves"] == json!(true)
                    && l["shown"] == json!(true)
                    && l["ms"].as_f64() >= Some(1000.0)
            })
        }),
    );
    Ok(())
}

/// A call of [`EXEC`]'s `run` with `line`, as a model writes it.
fn run_call(line: [&str; 2]) -> String {
    let [command, arg] = line;
    format!(
        r#"{{"name":"send","arguments":{{"routing":{{"target_id":"{EXEC}"}},"type":"run","command":"{command}","args":["{arg}"]}}}}"#
    )
}

/// #1519: what the chat has is read while a long call runs. The model's answer follows what its newest message says: the
/// person's two calls, then the quick one's reply, then the second one's, then the long one's.
async fn goes_on(
    rig: &Rig,
    stub: &Mock,
    pg: &Page,
    r: &mut Checks,
    info: &mut Map<String, Value>,
) -> Result<()> {
    let step = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let at = std::sync::Arc::clone(&step);
    stub.set_script(move |_| {
        let said = match at.fetch_add(1, std::sync::atomic::Ordering::SeqCst) {
            0 => format!("{}\n{}", run_call(["echo", PRINTS]), run_call(SLOW)),
            1 => format!("{}\n{}", SAID[0], run_call(LASTS)),
            2 => SAID[1].to_string(),
            _ => SAID[2].to_string(),
        };
        (said, Plan::default())
    });
    let ui = Ui::new(pg);
    let chat = ui.chat_of(GOES_ON);
    if !chat.wait_drawn(30.0).await? {
        return Err(format!("the chat view {GOES_ON} never drew").into());
    }
    let long = || async {
        let st = rig.cell_call(EXEC, json!({"type": "status"})).await?;
        let jobs = st["jobs"].as_array().cloned().unwrap_or_default();
        Ok::<Option<Value>, fantastic_e2e::Error>(
            jobs.iter()
                .find(|j| j["status"] == "running")
                .map(|j| j["job_id"].clone()),
        )
    };
    let drawn = &chat;
    let says = move |text: &'static str| async move {
        let rows = drawn.rows().await?;
        Ok(rows["agent"].as_array().is_some_and(|a| {
            a.iter()
                .any(|m| m.as_str().is_some_and(|m| m.contains(text)))
        }))
    };
    chat.say(BOTH).await?;
    let first = ui.until(30.0, || says(SAID[0])).await?;
    // the second command runs 4 s, the long one 60 s: what is said before the long one ends was not held by it
    let second = ui.until(20.0, || says(SAID[1])).await?;
    let runs = long().await?;
    let state = chat.part("state")?;
    let waits = ui
        .until(5.0, || async {
            Ok(state.text().await?.as_deref() == Some("waiting"))
        })
        .await?;
    info.insert(
        "E353_goes_on".into(),
        json!({"first": first, "second": second, "the long one runs": runs, "waits": waits, "requests": step.load(std::sync::atomic::Ordering::SeqCst)}),
    );
    r.set(
        "E353_goes_on: 1 a reply that comes while a newer long command runs is read and answered at once; the chat says it still waits",
        first && second && runs.is_some() && waits,
    );
    if let Some(job) = runs {
        rig.cell_call(EXEC, json!({"type": "stop", "job_id": job}))
            .await?;
    }
    let end = ui.until(30.0, || says(SAID[2])).await?;
    let requests = step.load(std::sync::atomic::Ordering::SeqCst);
    r.set(
        "E353_goes_on: 2 the long command's end is read too, in four requests all in all",
        end && requests == 4,
    );
    Ok(())
}

/// #984: the icon as the page links it and the host serves it.
async fn icon(pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let icon = Ui::new(pg).page_icon().await?;
    info.insert("E353_icon: linked".into(), icon.clone());
    r.set(
        "E353_icon: 1 the page's head links an icon",
        icon["href"].as_str().is_some_and(|h| !h.is_empty()),
    );
    r.set(
        "E353_icon: 2 the link answers with an image: 200, an image type, and a picture the browser decodes",
        icon["status"] == json!(200)
            && icon["type"]
                .as_str()
                .is_some_and(|t| t.starts_with("image/"))
            && icon["width"].as_u64() > Some(0)
            && icon["height"].as_u64() > Some(0),
    );
    Ok(())
}

/// #1251: the sidebar's lists are hidden, then the page draws the sidebar again without a reload.
async fn hidden(port: u16, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let ui = Ui::new(pg);
    let bar = ui.sidebar();
    let up = ui
        .until(30.0, || async { Ok(bar.shown().await? == Some(true)) })
        .await?;
    if !up {
        return Err("the sidebar never drew its lists".into());
    }
    bar.set_shown(false).await?;
    // the page itself is marked as well as the sidebar's control: a reload would take both marks
    pg.js("window.__e353 = true").await?;
    let marked = bar.toggle().mark().await?;
    let redraw = json!({"type": "redraw", "id": SIDEBAR});
    emit_on(port, &format!("/{CANVAS}/ws"), CANVAS, &redraw).await?;
    let anew = marked
        && ui
            .until(30.0, || async {
                let now = bar.toggle();
                // the mark first: once the old control is gone, one that is there is the new one
                Ok(!now.marked().await? && now.present().await?)
            })
            .await?;
    pg.settled().await?;
    let same_page = pg.js_true("window.__e353 === true").await?;
    r.set(
        "E353_hidden: 1 the page draws the sidebar again without a reload",
        anew && same_page,
    );
    let now = bar.shown().await?;
    info.insert("E353_hidden: shown".into(), json!(now));
    r.set(
        "E353_hidden: 2 the lists hidden before are still hidden",
        anew && now == Some(false) && !bar.slot(LIST).shown().await?,
    );
    Ok(())
}

async fn opens(rig: &Rig, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    // for the last check, which reads what comes over the page's socket
    pg.cdp("Network.enable", json!({})).await?;
    // every agent on the disk, the root's own folder aside
    let agents: Vec<String> = rig.host_ids();
    let mut refused = Vec::new();
    for id in &agents {
        let own = rig
            .page_call(CANVAS, id, json!({"type": "reflect", "tree": "none"}))
            .await?;
        let view = rig
            .page_call(CANVAS, "kernel", json!({"type": "renderer", "id": id}))
            .await?;
        if !own["error"].is_null() || !view["error"].is_null() {
            refused.push(json!([id, own["error"], view["error"]]));
        }
    }
    info.insert("E353_opens: agents".into(), json!(agents));
    info.insert("E353_opens: refused".into(), json!(refused));
    r.set(
        "E353_opens: 1 every agent of the tree tells the page what it is, and its view",
        agents.len() > 20 && refused.is_empty(),
    );
    let mut keys = Vec::new();
    for store in [
        "page_credentials",
        "cli_credentials",
        "keychain_credentials",
    ] {
        let got = rig
            .page_call(CANVAS, store, json!({"type": "get", "ref": "x"}))
            .await?;
        keys.push(got["error"].clone());
    }
    info.insert("E353_opens: get on a key store".into(), json!(keys));
    r.set(
        "E353_opens: 2 no key store gives the page a key",
        keys.iter()
            .all(|e| e.as_str().is_some_and(|e| e.contains("get"))),
    );
    // the person's clicks, row by row, on the whole tree
    let ask = |body: String| async move { js::answer("the page", pg.js(&js::wrap(&body)).await?) };
    ask(format!("(window.__before = true, localStorage.setItem('fantastic:canvas:{CANVAS}:view', 'fit'), location.reload(), true)")).await?;
    kernel_fx::until(Duration::from_secs(30), || async {
        Ok(ask(files::PAGE_AGAIN.into())
            .await
            .is_ok_and(|v| v == json!(true)))
    })
    .await?;
    let listed = kernel_fx::until(Duration::from_secs(30), || async {
        Ok(ask(files::AGENT_ROWS.into())
            .await?
            .as_array()
            .is_some_and(|a| a.len() > 5))
    })
    .await?;
    ask(files::click("full-switch", 0)).await?;
    kernel_fx::until(Duration::from_secs(15), || async {
        Ok(ask(files::AGENT_ROWS.into())
            .await?
            .as_array()
            .is_some_and(|a| a.contains(&json!("exec"))))
    })
    .await?;
    // what the page is made of is no cell of it: its canvas, and the sidebar with the list these rows stand in
    let rows: Vec<String> =
        serde_json::from_value::<Vec<String>>(ask(files::AGENT_ROWS.into()).await?)?
            .into_iter()
            .filter(|id| ![CANVAS, SIDEBAR, LIST].contains(&id.as_str()))
            .collect();
    info.insert("E353_opens: rows".into(), json!(rows));
    let mut wrong = Vec::new();
    for id in &rows {
        ask(files::press_agent_row(id)).await?;
        let drawn = kernel_fx::until(Duration::from_secs(15), || async {
            Ok(!ask(files::opened(id)).await?.is_null())
        })
        .await?;
        // what its view reads is there too, a refusal among it
        pg.settled().await?;
        let shown = ask(files::opened(id)).await?;
        if !drawn || shown["refused"] != json!("") {
            wrong.push(json!([id, shown]));
        }
    }
    info.insert("E353_opens: not opened".into(), json!(wrong));
    r.set("E353_opens: 3 a click on each row of the agents list opens that agent, none shows a refusal", listed && wrong.is_empty());
    // an exec agent at rest says so, and its terminal starts under that line (#1506)
    ask(files::press_agent_row(EXEC)).await?;
    let says = |words: &'static str| {
        kernel_fx::until(Duration::from_secs(15), move || async move {
            Ok(ask(files::exec_strip())
                .await
                .is_ok_and(|v| v["text"] == json!(words) && v["over"] == json!(false)))
        })
    };
    let rest = says("no job running").await?;
    let mut jobs = Vec::new();
    for _ in 0..2 {
        jobs.push(
            rig.cell_call(
                EXEC,
                json!({"type": "start", "command": LASTS[0], "args": [LASTS[1]]}),
            )
            .await?["job_id"]
                .clone(),
        );
    }
    let busy = says("2 jobs running").await?;
    info.insert(
        "E353_opens: strip".into(),
        json!([jobs, ask(files::exec_strip()).await.unwrap_or_default()]),
    );
    for job in &jobs {
        rig.cell_call(EXEC, json!({"type": "stop", "job_id": job}))
            .await?;
    }
    let over = says("no job running").await?;
    r.set("E353_opens: 4 the terminal agent's view says how many jobs run, none or two, over a terminal that starts under their lines", rest && busy && over);
    // a chat shows its newest message again after One, Free and One (#1500)
    let canvas = Ui::new(pg);
    let canvas = canvas.canvas();
    ask(files::press_agent_row(RUNS)).await?;
    let read = || async {
        Ok(ask(files::NEWEST_SEEN.into())
            .await
            .is_ok_and(|v| v["seen"] == json!(true)))
    };
    let first = kernel_fx::until(Duration::from_secs(15), read).await?;
    for mode in ["spatial", "fit"] {
        canvas.set_view_mode(mode).await?;
    }
    let again = kernel_fx::until(Duration::from_secs(15), read).await?;
    info.insert(
        "E353_opens: after the switch".into(),
        ask(files::NEWEST_SEEN.into()).await.unwrap_or_default(),
    );
    r.set(
        "E353_opens: 5 a chat shown in One shows its newest message again after Free and One",
        first && again,
    );
    // a terminal is opened and left for a chat: its program goes on to its end, and its output is not sent to the page
    let argv = ["sh", "-c", FLOODS].map(str::to_string);
    let job = rig.start_term(EXEC, &argv).await?["job_id"].clone();
    let open = |id: &'static str| {
        kernel_fx::until(Duration::from_secs(15), move || async move {
            Ok(!ask(files::opened(id)).await?.is_null())
        })
    };
    ask(files::press_agent_row(EXEC)).await?;
    let seen = open(EXEC).await?;
    pg.settled().await?;
    // a viewer that reads it: from its first ack on, what is unread counts
    rig.cell_call(EXEC, json!({"type": "ack", "job_id": job, "chars": 0}))
        .await?;
    ask(files::press_agent_row(RUNS)).await?;
    let left = open(RUNS).await?;
    pg.settled().await?;
    pg.keep_ws_received();
    rig.cell_call(
        EXEC,
        json!({"type": "write", "job_id": job, "data": "go\n"}),
    )
    .await?;
    let state = || async {
        let st = rig
            .cell_call(EXEC, json!({"type": "status", "job_id": job}))
            .await?;
        Ok::<_, fantastic_e2e::Error>(st["jobs"][0]["status"].clone())
    };
    let ended = kernel_fx::until(Duration::from_secs(20), || async {
        Ok(state().await? == json!("done"))
    })
    .await?;
    let sent = pg
        .ws_received()
        .iter()
        .filter_map(|f| serde_json::from_str::<Value>(f).ok())
        .filter(|f| f["src"] == EXEC && f["payload"]["type"] == "output")
        .count();
    info.insert(
        "E353_opens: a terminal left".into(),
        json!({"seen": seen, "left": left, "status": state().await?, "output events": sent}),
    );
    if !ended {
        rig.cell_call(EXEC, json!({"type": "stop", "job_id": job}))
            .await?;
    }
    r.set(
        "E353_opens: 6 a terminal opened and left runs its program to its end, and none of its output comes to the page (#1522)",
        seen && left && ended && sent == 0,
    );
    Ok(())
}

/// The file in folder `dir`, as the tree names it.
fn inside(dir: &str) -> String {
    format!("{dir}/one.txt")
}

/// The project's folders, each with a file, and the tree that shows the project (a folder view over its
/// `files`, as the page makes one).
async fn tree(rig: &Rig) -> Result<()> {
    for dir in [STAYS, GOES, CLOSED] {
        std::fs::create_dir_all(rig.proj.join(dir))?;
        std::fs::write(rig.proj.join(inside(dir)), "one")?;
    }
    let verbs = [
        "list",
        "read",
        "watch_path",
        "unwatch_path",
        "watch",
        "read_stream",
    ];
    let view = json!({"id": TREE, "handler_module": "file_bridge.tools", "view": "folder", "bridge": "files", "path": ".", "display_name": TREE,
        "can": {"files": {"call": verbs}}, "x": AT[0], "y": AT[1], "w": AT[2], "h": AT[3]});
    // the next case's reset deletes it, as anything a case makes on the canvas
    reset::create(rig, CANVAS, &view).await?;
    Ok(())
}

/// The folders of [`folders`] open in the tree now, in its order: a folder that says it is open and lists its file.
async fn open_now(ui: &Ui<'_>) -> Result<Vec<&'static str>> {
    let tree = ui.tree(TREE);
    let mut open = Vec::new();
    for dir in [STAYS, GOES, CLOSED] {
        let says = tree.row(dir).attr("aria-expanded").await?;
        if says.as_deref() == Some("true") && tree.lists(&inside(dir)).await? {
            open.push(dir);
        }
    }
    Ok(open)
}

/// #222: the folders open in a file tree over a reload, and over the deletion of one of them.
async fn folders(
    rig: &Rig,
    pg: &Page,
    r: &mut Checks,
    info: &mut Map<String, Value>,
) -> Result<()> {
    let ui = Ui::new(pg);
    let tree = ui.tree(TREE);
    let drawn = || async { tree.lists(CLOSED).await };
    if !ui.until(40.0, drawn).await? {
        return Err(format!("the file tree {TREE} never listed the project").into());
    }
    for (dir, want) in [(STAYS, vec![STAYS]), (GOES, vec![STAYS, GOES])] {
        tree.toggle(dir).await?;
        if !ui
            .until(20.0, || async { Ok(open_now(&ui).await? == want) })
            .await?
        {
            return Err(format!("the folder {dir} never opened in {TREE}").into());
        }
    }

    pg.open(&rig.url).await?;
    let listed = ui.until(40.0, drawn).await?;
    let same = listed
        && ui
            .until(15.0, || async { Ok(open_now(&ui).await? == [STAYS, GOES]) })
            .await?;
    info.insert("E353_folders: reloaded".into(), json!(open_now(&ui).await?));
    r.set(
        "E353_folders: 1 the page reloaded shows the two folders open that were open, and the third closed",
        same,
    );

    // one of the two goes while no page is there to hear of it
    pg.cdp("Page.navigate", json!({"url": "about:blank"}))
        .await?;
    if !pg.until("location.href === 'about:blank'", 15.0).await? {
        return Err("the page never left the canvas".into());
    }
    std::fs::remove_dir_all(rig.proj.join(GOES))?;
    pg.clear_logs();
    pg.open(&rig.url).await?;
    let listed = ui.until(40.0, drawn).await?;
    let left = listed
        && ui
            .until(15.0, || async { Ok(open_now(&ui).await? == [STAYS]) })
            .await?;
    pg.settled().await?;
    let gone = !tree.lists(GOES).await? && !tree.lists(&inside(GOES)).await?;
    info.insert(
        "E353_folders: after the deletion".into(),
        json!(open_now(&ui).await?),
    );
    r.set(
        "E353_folders: 2 a folder deleted meanwhile is not there, and the other one is still open",
        left && gone,
    );
    let errors = page_errors(&pg.logs());
    r.set(
        "E353_folders: 3 the page logs no error for the deleted folder",
        listed && errors.is_empty(),
    );
    info.insert("E353_folders: page_errors".into(), json!(errors));
    Ok(())
}
