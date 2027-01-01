//! E358 free_canvas — THE SHIPPED CANVAS PAGE (#1366, the web part of #1260): see README.
//!
//! Why whole product: the page the blueprint ships is opened in a real browser, with real chats on a stub model, and read
//! after real presses, keys and turns of the wheel.

use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::{chat_pair, with, Rig, FOLDER};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::mocks::{newest_message, Mock, Plan};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::tree::Tree;
use fantastic_e2e::ui::Ui;
use fantastic_e2e::ui_registry::{self, Run};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe {
    id: "free_canvas",
    endpoints: &[],
    roster: &[],
    run: |ctx| Box::pin(main(ctx)),
};

const CANVAS: &str = "canvas_root";
/// The chats, each with its cell: the first is asked for two questions, the last for one.
const CHATS: [(&str, [i64; 4]); 3] = [
    ("alpha", [40, 60, 400, 560]),
    ("bravo", [480, 60, 400, 560]),
    ("charlie", [920, 60, 400, 560]),
];
/// The panel the page starts without.
const AWAY: &str = "away";
/// The person's message that makes a chat ask, and the question it asks.
const ASK: &str = "ask me ";
/// Where the popup is opened: bare canvas under the chats.
const SPOT: (f64, f64) = (300.0, 760.0);

/// A message with [`ASK`] makes chat `<id>` ask question `<n>` (`ask me <id> <n>`); any other is answered `ok`.
fn responder(req: &Value) -> (String, Plan) {
    let newest = newest_message(req);
    let say = |t: String| (t, Plan::default());
    let Some((_, rest)) = newest.split_once(ASK) else {
        return say("ok".into());
    };
    let mut words = rest.split_whitespace();
    let (id, n) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
    say(json!({"name": "send", "arguments": {"routing": {"target_id": id}, "type": "inquiry", "text": question(id, n), "kind": "single", "options": ["red", "blue"]}}).to_string())
}

/// Question `n` of chat `id`.
fn question(id: &str, n: &str) -> String {
    format!("Which colour, {id} {n}?")
}

/// The chats on the stub at `url`: their cells, and the providers beneath them.
fn seeds(url: &str) -> (Vec<Value>, Vec<(String, Value)>) {
    let plug = json!({"handler_module": "vllm_backend.tools", "endpoint": url, "model": "stub", "context_window": 32768, "max_tokens": 4096, "kv_slots": 4, "kv_overflow": "evict"});
    let plug = plug.as_object().cloned().unwrap_or_default();
    CHATS
        .iter()
        .map(|(id, [x, y, w, h])| {
            let (cell, provider) = chat_pair(&plug, id, &Map::new(), None);
            (
                with(cell, json!({"x": x, "y": y, "w": w, "h": h})),
                (format!("{FOLDER}/agents/{id}"), provider),
            )
        })
        .unzip()
}

/// Whether cell `id` is the chosen one.
async fn chosen(ui: &Ui<'_>, id: &str) -> Result<bool> {
    let class = ui.cell(id).frame().attr("class").await?;
    Ok(class.is_some_and(|c| c.split(' ').any(|k| k == "chosen")))
}

/// The cells that are chosen now.
async fn all_chosen(ui: &Ui<'_>) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for id in ui.canvas().cells().await? {
        if chosen(ui, &id).await? {
            out.push(id);
        }
    }
    Ok(out)
}

/// The key to the next question.
async fn next_question(pg: &Page) -> Result<()> {
    for typ in ["rawKeyDown", "keyUp"] {
        pg.cdp("Input.dispatchKeyEvent", json!({"type": typ, "key": "n", "code": "KeyN", "windowsVirtualKeyCode": 78, "modifiers": 1})).await?;
    }
    Ok(())
}

/// The key goes on until the keyboard is at question `n` of chat `id`, which is then the chosen cell.
async fn goes_to(pg: &Page, ui: &Ui<'_>, id: &str, n: &str) -> Result<bool> {
    next_question(pg).await?;
    let want = question(id, n);
    ui.until(10.0, || async {
        Ok(ui.question_in_focus().await? == want && chosen(ui, id).await?)
    })
    .await
}

/// Chat `id` asks its question `n`: its head says so, and it counts `open` of them.
async fn asks(ui: &Ui<'_>, id: &str, n: &str, open: usize) -> Result<bool> {
    let chat = ui.chat_of(id);
    chat.say(&format!("{ASK}{id} {n}")).await?;
    let want = question(id, n);
    let (line, count) = (ui.cell(id).part("frame-line"), chat.part("inquiry-count")?);
    ui.until(30.0, || async {
        Ok(line.attr("class").await?.as_deref() == Some("asks")
            && count
                .text()
                .await?
                .is_some_and(|t| t.contains(&open.to_string()))
            && ui.cell(id).text().await?.is_some_and(|t| t.contains(&want)))
    })
    .await
}

/// The questions: raised in two chats, walked with the key, one of them answered with a digit.
async fn questions(
    pg: &Page,
    ui: &Ui<'_>,
    r: &mut Checks,
    info: &mut Map<String, Value>,
) -> Result<()> {
    let [(a, _), _, (c, _)] = CHATS;
    let mut shown = asks(ui, a, "1", 1).await?;
    shown &= asks(ui, a, "2", 2).await?;
    // the person writes in the last chat while the first one asks: the keyboard stays where they are
    shown &= asks(ui, c, "1", 1).await?;
    let at = ui.question_in_focus().await?;
    r.set("wide: 3 a chat that asks says so in its head and counts its open questions, and takes no focus", shown && at.is_empty());
    info.insert("asked".into(), json!({"shown": shown, "focus at": at, "line": ui.cell(a).part("frame-line").text().await?, "count": ui.chat_of(a).part("inquiry-count")?.text().await?}));
    let mut walk = Vec::new();
    for (id, n) in [(c, "1"), (a, "1"), (a, "2"), (c, "1"), (a, "1")] {
        walk.push(goes_to(pg, ui, id, n).await?);
    }
    r.set("wide: 4a the key goes to the next question of the chat, then to the next asking chat, and round", walk.iter().all(|w| *w));
    info.insert("walk".into(), json!(walk));
    for typ in ["keyDown", "keyUp"] {
        pg.cdp("Input.dispatchKeyEvent", json!({"type": typ, "key": "2", "code": "Digit2", "windowsVirtualKeyCode": 50, "text": if typ == "keyDown" { "2" } else { "" }})).await?;
    }
    let count = ui.chat_of(a).part("inquiry-count")?;
    let answered = ui
        .until(30.0, || async {
            Ok(count.text().await?.is_some_and(|t| t.contains('1'))
                && ui.cell(a).text().await?.is_some_and(|t| t.contains("blue")))
        })
        .await?;
    r.set(
        "wide: 4b a digit answers the question the keyboard is at, and the chat counts one less",
        answered,
    );
    Ok(())
}

/// Twenty turns of the wheel by `dy` over the bare canvas at [`SPOT`]: each is a twentieth of the zoom, so all of them take
/// the camera far away, or back.
async fn zoom(pg: &Page, dy: i32) -> Result<()> {
    for _ in 0..20 {
        pg.cdp(
            "Input.dispatchMouseEvent",
            json!({"type": "mouseWheel", "x": SPOT.0, "y": SPOT.1, "deltaX": 0, "deltaY": dy}),
        )
        .await?;
    }
    pg.settled().await
}

/// Whether the second chat's cell stands `x` px right of the first one's.
async fn apart(ui: &Ui<'_>, x: f64) -> Result<bool> {
    let (a, b) = (ui.cell(CHATS[0].0).frame().rect().await?, ui.cell(CHATS[1].0).frame().rect().await?);
    Ok(a.zip(b).is_some_and(|(a, b)| (b.x - a.x - x).abs() < 3.0))
}

/// The wide page: every promise of the free canvas.
async fn wide(rig: &Rig, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let ui = Ui::new(pg);
    let canvas = ui.canvas();
    let ids: Vec<String> = CHATS.iter().map(|(id, _)| (*id).to_string()).collect();
    ui.until(30.0, || async {
        Ok(canvas.shown_cells().await?.len() == ids.len())
    })
    .await?;
    for (id, _) in CHATS {
        ui.chat_of(id).wait_drawn(30.0).await?;
    }
    pg.settled().await?;
    // 1: the free canvas alone
    let bare = !ui.agents_list().present().await?
        && ui.kernels_list().rows().await?.is_empty()
        && !canvas.view_switch().shown().await?;
    let mut named = canvas.shown_mode().await?.as_deref() == Some("spatial");
    for id in &ids {
        named &= ui
            .cell(id)
            .part("frame-title")
            .text()
            .await?
            .is_some_and(|t| t.contains(id.as_str()));
    }
    r.set(
        "wide: 1 no list and no view switch; every cell is drawn with its name in its head",
        bare && named,
    );
    // 2: a press chooses
    let mut ok = true;
    for id in [&ids[1], &ids[0]] {
        ui.cell(id).part("frame-face").click().await?;
        ok &= ui
            .until(5.0, || async { Ok(all_chosen(&ui).await? == [id.clone()]) })
            .await?;
    }
    r.set(
        "wide: 2 a press on a cell's head chooses it, and it alone",
        ok,
    );
    // 2b: a press on the head of a cell that lies over another docks nothing (#1516)
    let [x, y, w, h] = CHATS[1].1;
    let lay = |x: i64| rig.page_call(CANVAS, CANVAS, json!({"type": "move", "id": ids[1], "x": x, "y": y, "w": w, "h": h}));
    // the chosen cell is the one on top
    ui.cell(&ids[1]).part("frame-face").click().await?;
    lay(240).await?;
    let laid = ui.until(10.0, || apart(&ui, 200.0)).await?;
    ui.cell(&ids[1]).part("frame-face").click().await?;
    // NO EVENT: a group that never comes says nothing; its `create` takes far less
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    let cells = canvas.cells().await?;
    info.insert("pressed over another".into(), json!({"laid": laid, "cells": cells}));
    r.set("wide: 2b a press on the head of a cell that lies over another leaves both as they are", laid && ids.iter().all(|id| cells.contains(id)) && !cells.iter().any(|c| c.starts_with("view_group")));
    lay(x).await?;
    ui.until(10.0, || apart(&ui, 440.0)).await?;
    questions(pg, &ui, r, info).await?;
    // 5: far away
    let card = |id: &str| ui.cell(id).part("far-card");
    zoom(pg, 100).await?;
    let far = ui
        .until(10.0, || async {
            Ok(card(&ids[1]).shown().await?
                && card(&ids[1])
                    .text()
                    .await?
                    .is_some_and(|t| t.contains(ids[1].as_str())))
        })
        .await?;
    zoom(pg, -100).await?;
    let near = ui
        .until(10.0, || async {
            Ok(!card(&ids[1]).shown().await? && ui.cell(&ids[1]).drawn().await?)
        })
        .await?;
    info.insert(
        "far".into(),
        json!({"far": far, "near": near, "camera": canvas.camera().await?}),
    );
    r.set(
        "wide: 5 far away a cell is a card with its name, and its view again when near",
        far && near,
    );
    // 5b: the canvas dragged until the last chat is past the window's edge; its field takes the keyboard
    let mouse = |typ: &'static str, x: f64| {
        pg.cdp("Input.dispatchMouseEvent", json!({"type": typ, "x": x, "y": SPOT.1, "button": "left", "buttons": 1, "clickCount": 1}))
    };
    mouse("mousePressed", SPOT.0).await?;
    mouse("mouseMoved", SPOT.0 + 300.0).await?;
    mouse("mouseMoved", SPOT.0 + 600.0).await?;
    mouse("mouseReleased", SPOT.0 + 600.0).await?;
    pg.settled().await?;
    let field = ui.chat_of(CHATS[2].0).part("text")?;
    let stands = || async {
        let pane = canvas.pane().rect().await?.ok_or("no page")?;
        Ok::<_, fantastic_e2e::Error>(
            field
                .rect()
                .await?
                .map(|f| (f.x >= pane.x && f.x + f.w <= pane.x + pane.w, f.x)),
        )
    };
    let out = stands().await?;
    field.eval("(e) => (e.focus(), true)").await?;
    // the browser scrolls first and tells after: both are so once the page has taken it
    let still = || async {
        let at = "(e) => e.scrollLeft === 0 && e.scrollTop === 0";
        Ok::<_, fantastic_e2e::Error>(canvas.pane().eval(at).await? == json!(true))
    };
    let seen = ui
        .until(10.0, || async {
            Ok(still().await? && stands().await?.is_some_and(|(inside, _)| inside))
        })
        .await?;
    info.insert(
        "far field".into(),
        json!({"before": out, "after": stands().await?, "pane still": still().await?}),
    );
    r.set(
        "wide: 5b a field past the window's edge that takes the keyboard is brought into view by the camera; the canvas itself does not scroll",
        out.is_some_and(|(inside, _)| !inside) && seen,
    );
    // 6: the popup adds where the press was. The page opened again stands where it began
    pg.open(&rig.url).await?;
    ui.until(30.0, || async {
        Ok(canvas.shown_cells().await?.len() == ids.len())
    })
    .await?;
    pg.settled().await?;
    let before = canvas.cells().await?;
    ui.popup().pick(SPOT.0, SPOT.1, "file tree").await?;
    ui.expect("the popup's file tree", 10.0, || async {
        Ok(canvas.cells().await?.len() > before.len())
    })
    .await?;
    let tree = canvas.cells().await?;
    let tree = tree.into_iter().find(|c| !before.contains(c));
    let tree = tree.ok_or("no file tree came from the popup")?;
    ui.expect("the tree lists the project", 15.0, || async {
        ui.tree(&tree).lists_anything().await
    })
    .await?;
    ui.until(5.0, || chosen(&ui, &tree)).await?;
    pg.settled().await?;
    let at = ui.cell(&tree).placed().await?;
    let state = rig.canvas_state(CANVAS).await?;
    info.insert("tree".into(), json!({"id": tree, "placed": at}));
    let stands =
        at.is_some_and(|[x, y, ..]| (x - SPOT.0).abs() < 220.0 && (y - SPOT.1).abs() < 320.0);
    r.set(
        "wide: 6 what the popup adds stands where the press was and is the chosen cell",
        stands && chosen(&ui, &tree).await? && state["cells"].to_string().contains(&tree),
    );
    // 7: the way back of a hidden agent
    let row = ui.tree(&tree).agent_row(AWAY);
    ui.expect("the tree's agents", 20.0, || row.present())
        .await?;
    let marked = ui
        .until(10.0, || async { Tree::has_flag(&row, "hidden").await })
        .await?;
    // the agents stand under the project's files: scrolled to
    row.eval("(e) => (e.scrollIntoView({block: 'center'}), true)")
        .await?;
    pg.settled().await?;
    row.double_click().await?;
    let back = ui
        .until(20.0, || async {
            Ok(canvas.shown_cells().await?.iter().any(|c| c == AWAY) && chosen(&ui, AWAY).await?)
        })
        .await?;
    r.set(
        "wide: 7 the file tree lists the hidden agent as hidden, and a double click brings it back",
        marked && back,
    );
    // 8: an empty canvas
    let empty = ui.at(&[fantastic_e2e::ui::Q::part("canvas-empty")]);
    let was = empty.shown().await?;
    reset::hide_except(rig, CANVAS, &[]).await?;
    let says = ui
        .until(20.0, || async {
            Ok(empty.shown().await? && empty.text().await?.is_some_and(|t| !t.trim().is_empty()))
        })
        .await?;
    r.set(
        "wide: 8 with no cell shown the canvas says how to add one",
        !was && says,
    );
    info.insert("wide console".into(), json!(page_errors(&pg.logs())));
    Ok(())
}

/// The narrow page: a phone.
async fn narrow(pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let ui = Ui::new(pg);
    ui.until(30.0, || async {
        Ok(ui.leaves().await?.len() == CHATS.len())
    })
    .await?;
    pg.settled().await?;
    let mut rects = Vec::new();
    for (id, _) in CHATS {
        rects.push(ui.leaf(id).rect().await?.ok_or("a cell has no column")?);
    }
    // as wide as the window came out: a desktop Chrome has a least width of its own
    let page = ui.canvas().pane().rect().await?.ok_or("no page")?.w;
    let stacked = rects.windows(2).all(|p| p[1].y >= p[0].y + p[0].h - 1.0)
        && rects
            .iter()
            .all(|b| b.x >= 0.0 && b.x + b.w <= page && b.w > page - 40.0);
    let titles = ui.dock().text().await?.unwrap_or_default();
    r.set(
        "narrow: 1 the cells stand one under another, as wide as the page, each with its name",
        stacked && CHATS.iter().all(|(id, _)| titles.contains(id)),
    );
    info.insert("narrow".into(), json!({"page": page, "names": titles.chars().take(300).collect::<String>(), "cells": rects.iter().map(|b| [b.x, b.y, b.w, b.h]).collect::<Vec<_>>()}));
    // the end of the page
    let (x, y) = ui.popup().end_of_phone().await?;
    pg.settled().await?;
    let seen = (0.0..=844.0).contains(&y);
    let moved = ui
        .leaf(CHATS[0].0)
        .rect()
        .await?
        .is_some_and(|b| b.y < rects[0].y - 100.0);
    let open = ui.popup().open_at(x, y).await.is_ok();
    r.set(
        "narrow: 2 the page scrolls to its end, where a double tap opens the popup",
        seen && moved && open,
    );
    info.insert("narrow console".into(), json!(page_errors(&pg.logs())));
    Ok(())
}

async fn play(
    rig: &mut Rig,
    stub: &Mock,
    r: &mut Checks,
    info: &mut Map<String, Value>,
) -> Result<()> {
    rig.build(&["vllm"], None).await?;
    rig.make_home()?;
    let (cells, agents) = seeds(&stub.url());
    rig.init(&cells, &agents, false).await?;
    std::fs::write(rig.proj.join("away.txt"), "away\n")?;
    reset::create(rig, CANVAS, &json!({"id": AWAY, "handler_module": "file_bridge.tools", "view": "file", "bridge": "files", "path": "away.txt", "can": {"files": {"call": ["read", "watch_path", "unwatch_path"]}}, "x": 1360, "y": 60, "w": 300, "h": 300})).await?;
    let ids = CHATS.map(|(id, _)| id);
    reset::hide_except(rig, CANVAS, &ids).await?;
    let (cfg, _) = ui_registry::load(&fantastic_e2e::repo_root())?;
    let rp = rig.run_page(&cfg, Run::Wide, &[]).await?;
    let res = wide(rig, &rp, r, info).await;
    reset::clear_page(rig, rp).await?;
    res?;
    reset::hide_except(rig, CANVAS, &ids).await?;
    let rp = rig.run_page(&cfg, Run::Narrow, &[]).await?;
    let res = narrow(&rp, r, info).await;
    reset::clear_page(rig, rp).await?;
    res
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    let stub = Mock::vllm("stub").await?;
    stub.set_script(responder);
    let (mut r, mut info) = (Checks::new(), Map::new());
    let res = play(&mut rig, &stub, &mut r, &mut info).await;
    rig.stop().await;
    stub.stop();
    if let Err(e) = res {
        r.set(&format!("the run ended: {e}"), false);
    }
    Ok(r.finish(&mut rig, info, 6000))
}
