//! E370 living_robot (#1481): a chat's picture is its robot, wherever the page shows it. It shows what the chat does, each
//! mood from the chat's own events, says it in words, and draws nothing when nothing moves.
//!
//! Why whole product: the moods come from the live events of a real chat on a stub model, the picture from
//! WebGL in a real browser, and the drawings are counted there.
//!
//! a) a fresh chat's robot is drawn, idle, and named so;
//! b) words in the composer: it listens;
//! c) a thought answer: it reads, thinks and is done;
//! d) a call of a tool whose reply is out: it works with tools; e) a job of its own runs: it waits; e2) a message
//!    reaches another agent: that one's robot reads, writes and is done;
//! f) a question to the person: it asks, until the answer; g) a request the server refuses: it failed;
//! h) at rest it moves in short bursts, falls asleep, and asleep draws nothing; a pointer over the chat wakes it;
//! i) with less motion asked for, one picture of the new mood and no more;
//! k) it wears the skin its chat's record names (`ui.robot`), and another once that changes;
//! j) it is the picture in the window's head and in the agents list, and nothing of it stands by the composer; on a
//!    phone-wide page it is in the head there.
//!
//! Runs as a case of E280's group (#925): [`chats`] is seeded at the group's launch, and [`case`] plays on that
//! host with its own stub; every check is named `E370: <its name>`.

use fantastic_e2e::ai::toolparse::send_text;
use fantastic_e2e::browser::canvas::page_call;
use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::{chat_cells, exec_line, Rig, FOLDER};
use fantastic_e2e::capture::png;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::mocks::{newest_message, Mock, Plan};
use fantastic_e2e::ui::{Part, Ui, Q};
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::path::Path;
use std::time::Duration;

const CHAT: &str = "chat_e370";
const OTHER: &str = "other_e370";
/// The agent that runs its commands: `sleep` and nothing else.
const RUNS: &str = "runs_e370";
/// How long the stub holds each part of an answer.
const HOLD: f64 = 1.5;
/// The robot falls asleep after a minute and a half.
const TO_SLEEP: f64 = 110.0;
/// The seconds its drawings are counted.
const WATCH: u64 = 20;

/// The two chats, one beside the other; the first may write to the second and run a command.
pub fn chats(stub: &Mock, other: &Mock) -> (Vec<Value>, Vec<(String, Value)>) {
    let plug = json!({"handler_module": "anthropic_backend.tools", "endpoint": stub.url(), "model": "stub", "context_window": 32768});
    let (mut cells, mut agents) = chat_cells(&plug, &[(CHAT, [40, 60, 520, 620])]);
    let plug = json!({"handler_module": "vllm_backend.tools", "endpoint": other.url(), "model": "stub", "context_window": 32768, "max_tokens": 4096, "kv_slots": 4, "kv_overflow": "evict"});
    let (c, a) = chat_cells(&plug, &[(OTHER, [600, 60, 440, 620])]);
    cells.extend(c);
    cells[1]["ui"] = json!({"robot": "worker"});
    agents.extend(a);
    cells[0]["can"][OTHER] = json!({"call": ["send"]});
    cells[0]["can"][RUNS] = exec_line();
    agents.push((format!("{FOLDER}/agents/{CHAT}"), json!({"id": RUNS, "handler_module": "exec_bridge.tools", "cwd": ".", "allowed": ["^sleep [0-9]+$"], "inherit_env": ["PATH"]})));
    (cells, agents)
}

fn answer(req: &Value) -> (String, Plan) {
    let last = newest_message(req);
    let has = |w: &str| last.contains(w);
    if has("think of it") {
        return (
            "<think></think>Thought it over.".into(),
            Plan {
                stall: Duration::from_secs_f64(HOLD),
                stall_mid: Duration::from_secs_f64(HOLD),
                ..Plan::default()
            },
        );
    }
    if has("use a tool") {
        return (
            send_text(
                RUNS,
                &json!({"type": "run", "command": "sleep", "args": ["3"]}),
            ),
            Plan::default(),
        );
    }
    if has("start a job") {
        return (
            send_text(
                RUNS,
                &json!({"type": "start", "command": "sleep", "args": ["5"]}),
            ),
            Plan::default(),
        );
    }
    if has("ask the other") {
        return (
            send_text(OTHER, &json!({"type": "send", "text": "are you there"})),
            Plan::default(),
        );
    }
    if has("ask me") {
        return (
            send_text(
                CHAT,
                &json!({"type": "inquiry", "text": "Which colour?", "kind": "single", "options": ["red", "blue"]}),
            ),
            Plan::default(),
        );
    }
    ("ok".into(), Plan::default())
}

/// The other one's model takes its time: before its answer, and in the middle of it.
fn slow(_: &Value) -> (String, Plan) {
    (
        "I am.\nAnd so are you.".into(),
        Plan {
            stall: Duration::from_secs_f64(HOLD),
            stall_mid: Duration::from_secs_f64(HOLD),
            ..Plan::default()
        },
    )
}

/// Whether `moods` holds `want`, in that order.
fn went(moods: &[String], want: &[&str]) -> bool {
    let mut at = moods.iter();
    want.iter().all(|w| at.any(|m| m == w))
}

/// Chat `id`'s picture in its window's head, where its robot stands.
fn face<'p>(ui: &Ui<'p>, id: &str) -> Part<'p> {
    ui.cell(id).part("frame-face")
}

/// A robot is drawn: a square of at least `size`, with a picture in it.
fn stands(v: &Value, size: f64) -> bool {
    let n = |k: &str| v["box"][k].as_f64().unwrap_or(-1.0);
    n("w") >= size && (n("w") - n("h")).abs() < 1.0 && v["colours"].as_u64() > Some(20)
}

async fn mood(ui: &Ui<'_>, id: &str, want: &str, secs: f64) -> Result<bool> {
    let robot = face(ui, id);
    ui.until(secs, || async { Ok(robot.robot().await?["mood"] == want) })
        .await
}

/// The drawings of the next `WATCH` seconds.
async fn drawings(ui: &Ui<'_>) -> Result<u64> {
    let robot = face(ui, CHAT);
    let from = robot.robot_seen().await?.1;
    tokio::time::sleep(Duration::from_secs(WATCH)).await;
    Ok(robot.robot_seen().await?.1 - from)
}

/// The page as it is now, as `robot-<name>.png` beside the run's other files.
async fn picture(pg: &Page, art: &Path, name: &str) -> Result<()> {
    let shot = pg
        .cdp("Page.captureScreenshot", json!({"format": "png"}))
        .await?;
    std::fs::write(
        art.join(format!("robot-{name}.png")),
        png::base64(shot["data"].as_str().unwrap_or_default())?,
    )?;
    Ok(())
}

async fn drive(
    port: u16,
    stub: &Mock,
    pg: &Page,
    art: &Path,
    r: &mut Checks,
    info: &mut Map<String, Value>,
) -> Result<()> {
    let ui = Ui::new(pg);
    let (chat, other) = (ui.chat_of(CHAT), ui.chat_of(OTHER));
    let (robot, others) = (face(&ui, CHAT), face(&ui, OTHER));
    for (id, c, robot) in [(CHAT, &chat, &robot), (OTHER, &other, &others)] {
        if !c.wait_drawn(30.0).await? {
            return Err(format!("the chat view {id} never drew").into());
        }
        ui.expect(&format!("{id}'s robot"), 20.0, || async {
            Ok(!robot.robot().await?.is_null())
        })
        .await?;
        robot.watch_robot().await?;
    }
    let drawn = ui
        .until(20.0, || async { Ok(stands(&robot.robot().await?, 20.0)) })
        .await?;
    let first = robot.robot().await?;
    info.insert("E370: first".into(), first.clone());
    picture(pg, art, "idle").await?;
    r.set(
        "E370: a) a fresh chat's robot is drawn, idle, and says so",
        drawn
            && first["mood"] == "idle"
            && first["label"]
                .as_str()
                .is_some_and(|l| l.ends_with(": idle")),
    );
    // the chat's own view: what stands beside its field, and its own head, which the window's stands for
    let within = chat
        .part("text")?
        .eval("(e) => [...e.getRootNode().querySelectorAll('canvas')].filter((c) => c.getBoundingClientRect().width > 0).length")
        .await?;
    r.set(
        "E370: j) the chat's own part of the window shows none: nothing stands by the composer",
        within == 0,
    );

    r.set(
        "E370: k) each wears its record's skin; one that names none is the plain one",
        first["skin"] == "generic" && others.robot().await?["skin"] == "worker",
    );
    let set = page_call(
        port,
        "canvas_root",
        "kernel",
        json!({"type": "update_agent", "id": CHAT, "ui": {"robot": "lead"}}),
        30.0,
    )
    .await?;
    let worn = ui
        .until(10.0, || async { Ok(robot.robot().await?["skin"] == "lead") })
        .await?;
    tokio::time::sleep(Duration::from_secs(2)).await;
    picture(pg, art, "skins").await?;
    info.insert("E370: the record's change".into(), set);
    r.set("E370: k2) its record names another: it wears that one", worn);

    chat.part("text")?.type_text("think of it").await?;
    r.set(
        "E370: b) words in the composer: it listens",
        mood(&ui, CHAT, "listening", 10.0).await?,
    );
    chat.key("Enter", false).await?;
    let done = mood(&ui, CHAT, "done", 30.0).await?;
    let seen = robot.robot_seen().await?.0;
    r.set(
        "E370: c) an answer thought over: it reads, thinks and is done",
        done && went(&seen, &["listening", "reading", "thinking", "done"]),
    );

    chat.say("use a tool").await?;
    r.set(
        "E370: d) a call of a tool is out: it works with tools",
        mood(&ui, CHAT, "tools", 20.0).await?,
    );
    r.set(
        "E370: d2) its reply came: it goes on and is done",
        mood(&ui, CHAT, "done", 30.0).await?,
    );

    chat.say("start a job").await?;
    r.set(
        "E370: e) a job of its own runs: it waits",
        mood(&ui, CHAT, "waiting", 20.0).await?,
    );
    r.set(
        "E370: e1) the job ended: it goes on and is done",
        mood(&ui, CHAT, "done", 30.0).await?,
    );

    chat.say("ask the other").await?;
    let reads = ui
        .until(20.0, || async {
            Ok(went(
                &others.robot_seen().await?.0,
                &["idle", "reading", "writing", "done"],
            ))
        })
        .await?;
    r.set(
        "E370: e2) its message reaches another agent: that one's robot reads, writes and is done",
        reads && mood(&ui, CHAT, "done", 30.0).await?,
    );

    chat.say("ask me").await?;
    r.set(
        "E370: f) a question to the person is open: it asks",
        mood(&ui, CHAT, "asks", 20.0).await?,
    );
    let asks = robot.robot().await?;
    tokio::time::sleep(Duration::from_secs(1)).await;
    picture(pg, art, "asks").await?;
    r.set(
        "E370: f2) and says so in words",
        asks["label"]
            .as_str()
            .is_some_and(|l| l.ends_with(": asks you")),
    );
    chat.choose("red").await?;
    r.set(
        "E370: f3) the answer is given: it asks no more",
        mood(&ui, CHAT, "done", 30.0).await?,
    );

    stub.error(400, None, None);
    chat.say("again").await?;
    r.set(
        "E370: g) the server refuses the request: it failed",
        mood(&ui, CHAT, "failed", 60.0).await?,
    );
    stub.clear_error();
    chat.say("once more").await?;
    let well = mood(&ui, CHAT, "done", 30.0).await?;

    // the pointer leaves the chat, and nobody touches it
    pg.mouse("mouseMoved", 1390.0, 880.0, 0, 0).await?;
    tokio::time::sleep(Duration::from_secs(3)).await;
    let idle = drawings(&ui).await?;
    r.set(
        "E370: h) at rest it moves in short bursts, less than half of the time",
        well && idle > 0 && idle < WATCH * 15,
    );
    let slept =
        mood(&ui, CHAT, "asleep", TO_SLEEP).await? && mood(&ui, OTHER, "asleep", TO_SLEEP).await?;
    tokio::time::sleep(Duration::from_secs(3)).await;
    let asleep = drawings(&ui).await?;
    info.insert(
        "E370: drawings".into(),
        json!({"seconds": WATCH, "at rest": idle, "asleep": asleep}),
    );
    r.set(
        "E370: h2) it falls asleep, and asleep draws nothing",
        slept && asleep == 0,
    );
    chat.part("text")?.hover().await?;
    r.set(
        "E370: h3) a pointer over the chat wakes it",
        mood(&ui, CHAT, "done", 10.0).await?,
    );

    pg.cdp(
        "Emulation.setEmulatedMedia",
        json!({"features": [{"name": "prefers-reduced-motion", "value": "reduce"}]}),
    )
    .await?;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let before = robot.robot_seen().await?.1;
    chat.part("text")?.type_text("x").await?;
    let still = mood(&ui, CHAT, "listening", 10.0).await?;
    tokio::time::sleep(Duration::from_secs(3)).await;
    let drew = robot.robot_seen().await?.1 - before;
    info.insert("E370: less motion".into(), json!(drew));
    // the pointer's touch and the new mood: a picture each
    r.set(
        "E370: i) less motion asked for: a still picture of the new mood and no more",
        still && (1..=3).contains(&drew),
    );
    info.insert("E370: moods".into(), json!(robot.robot_seen().await?.0));
    Ok(())
}

/// The case on the group's host: its chats seeded at launch and the only cells shown; its pages closed with the
/// origin's storage cleared.
pub async fn case(
    rig: &mut Rig,
    stub: &Mock,
    other: &Mock,
    r: &mut Checks,
    info: &mut Map<String, Value>,
) -> Result<()> {
    stub.set_script(answer);
    other.set_script(slow);
    let rp = rig.page(1400, 900, &[]).await?;
    let res = drive(rig.port, stub, &rp, &rig.art.clone(), r, info).await;
    reset::clear_page(rig, rp).await?;
    res?;
    let rp = rig.page(390, 844, &[]).await?;
    let ui = Ui::new(&rp);
    // so narrow a page is one column: it shows the list's first chat, whichever it is
    let chat = ui.chat(0);
    let robot = ui.at(&[Q::part("leaf-head")]);
    let ok = chat.wait_drawn(30.0).await?
        && ui
            .until(20.0, || async { Ok(stands(&robot.robot().await?, 20.0)) })
            .await?;
    info.insert("E370: narrow".into(), robot.robot().await?);
    picture(&rp, &rig.art, "narrow").await?;
    r.set("E370: j2) on a phone-wide page it stands in the head there", ok);
    reset::clear_page(rig, rp).await
}
