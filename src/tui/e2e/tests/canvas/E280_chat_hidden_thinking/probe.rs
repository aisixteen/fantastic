//! E280 chat_hidden_thinking — the HOST of the Chat-B group (#925): the chat view's cases on ONE
//! host, each its own pass or fail.
//!
//! Why whole product: every case drives the canvas page in a real browser over the packaged host
//! and a stub model, and reads what it checks from the drawn DOM (each `case.rs` says what).
//!
//! The launch: one host on a fresh project, one stub model per case (Anthropic for E280, E304 and E370,
//! vLLM for E281, E298, E305, E307, E350 and E370's other chat), and every case's chats with their providers seeded as records at once
//! (distinct ids: a chat's provider at a stub is a record no call makes). The cases are the
//! `cases:` of its `test.yaml`, in that order, each under its own budget (its old
//! `limits.seconds`), E307 last: it restarts the host. Each case is reset through calls, never by a restart: what the last case
//! made on the canvas goes (the canvas's children against the launch's) and every cell but the
//! case's own chats is hidden (they share rects: a real click lands on the case's own); each case
//! closes its page with the origin's storage cleared ([`reset::clear_page`]), so the next one
//! opens a fresh page. Every check keeps its name, prefixed `<case id>: `.
//!
//! | case | what it checks | its chats |
//! |---|---|---|
//! | E280 | an empty thinking block shows as thinking, then words (#973) | chat_e280 |
//! | E281 | long text wraps in bubble and column; live rows after a remount (#1001, #994); the composer grows and moves nothing else (#1365), per run | chat_e281_wide, chat_e281_narrow, chat_e281_webkit |
//! | E298 | a chat's embed cards for a terminal and a chat, live and after a socket drop; an agent the page may not view says one reason as a card and as a cell (#515) | chat_e298, other_e298; term_e298 made by a page `create`; sealed_e298, a store at the root |
//! | E304 | each pass's cost and the head total; nothing for an unpriced chat (#970) | chat_e304, chat_e304u |
//! | E305 | Markdown and math drawn in a message and in a file's preview (#1353), per run | chat_e305_wide, chat_e305_narrow, chat_e305_webkit; the file view md_e305 |
//! | E370 | the chat's robot shows what the chat does and rests when it does nothing (#ROBOT) | chat_e370, other_e370 |
//! | E350 | an answer cut at the output limit with nothing dispatched: its words, then the error, also after a reload (#1320) | chat_e350 |
//! | E307 | the files an answer names open from the chat, with a way back, also after a kernel restart (#1374), per run | chat_e307_wide, chat_e307_narrow, chat_e307_webkit; the file views its page makes |

#[path = "case.rs"]
mod e280;
#[path = "../E281_chat_long_text_badge_gone/case.rs"]
mod e281;
#[path = "../E298_embed_cards/case.rs"]
mod e298;
#[path = "../E304_chat_cost/case.rs"]
mod e304;
#[path = "../E305_chat_markdown/case.rs"]
mod e305;
#[path = "../E307_chat_files/case.rs"]
mod e307;
#[path = "../E350_chat_cut_answer/case.rs"]
mod e350;
#[path = "../E370_living_robot/case.rs"]
mod e370;

use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::group::{self, Case, Fut};
use fantastic_e2e::mocks::Mock;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

pub const PROBE: Probe = Probe {
    id: "chat_hidden_thinking",
    endpoints: &[],
    roster: &[],
    run: |ctx| Box::pin(main(ctx)),
};

const CANVAS: &str = "canvas_root";
/// The group's one launch state: the host with every case's chats seeded, a stub per case.
const LAUNCH: &str = "chats";
/// The cases of this group, each with its budget: its old `limits.seconds`.
const CASES: [(&str, f64); 8] = [
    ("E280", 90.0),
    ("E281", 180.0),
    ("E298", 150.0),
    ("E304", 120.0),
    ("E305", 180.0),
    ("E350", 120.0),
    ("E370", 240.0),
    ("E307", 240.0),
];

static DIR: OnceLock<PathBuf> = OnceLock::new();
/// What the launch leaves once it ends (or fails): its rig, the host stopped, with the checks and
/// the notes of every case; the verdict is written on it.
static LEFT: Mutex<Option<(Rig, Checks, Map<String, Value>)>> = Mutex::new(None);

/// One stub model per case: a script, the token counts and the pass count stay the case's own.
struct Stubs {
    e280: Mock,
    e281: Mock,
    e298: Mock,
    e304: Mock,
    e305: Mock,
    e307: Mock,
    e350: Mock,
    e370: Mock,
    e370_other: Mock,
}

impl Stubs {
    fn all(&self) -> [(&'static str, &Mock); 9] {
        [
            ("E280", &self.e280),
            ("E281", &self.e281),
            ("E298", &self.e298),
            ("E304", &self.e304),
            ("E305", &self.e305),
            ("E307", &self.e307),
            ("E350", &self.e350),
            ("E370", &self.e370),
            ("E370-other", &self.e370_other),
        ]
    }
}

/// ONE LAUNCH FOR THE GROUP: the host, the stubs, and what each case reads and writes.
struct World {
    rig: Rig,
    stubs: Stubs,
    /// Each case's own chats: the cells its page shows.
    own: BTreeMap<&'static str, Vec<String>>,
    /// The canvas's children right after the launch: anything else a case made.
    launched: BTreeSet<String>,
    r: Checks,
    info: Map<String, Value>,
}

/// The build, the stubs, every case's chats seeded at once, and the canvas's children then.
async fn up(
    rig: &mut Rig,
) -> Result<(Stubs, BTreeMap<&'static str, Vec<String>>, BTreeSet<String>)> {
    rig.build(&["anthropic", "vllm"], None).await?;
    let stubs = Stubs {
        e280: Mock::anthropic("stub").await?,
        e281: Mock::vllm("stub").await?,
        e298: Mock::vllm("stub").await?,
        e304: Mock::anthropic("stub").await?,
        e305: e305::stub().await?,
        e307: e307::stub().await?,
        e350: Mock::vllm("stub").await?,
        e370: Mock::anthropic("stub").await?,
        e370_other: Mock::vllm("stub").await?,
    };
    rig.make_home()?;
    let seeds = [
        ("E280", e280::chats(&stubs.e280)),
        ("E281", e281::chats(&stubs.e281)?),
        ("E298", e298::chats(&stubs.e298.url())),
        ("E304", e304::chats(&stubs.e304)),
        ("E305", e305::seeds(&stubs.e305)?),
        ("E307", e307::seeds(&stubs.e307)?),
        ("E350", e350::chats(&stubs.e350)),
        ("E370", e370::chats(&stubs.e370, &stubs.e370_other)),
    ];
    let (mut cells, mut agents, mut own) = (Vec::new(), Vec::new(), BTreeMap::new());
    for (id, (c, a)) in seeds {
        let ids = c
            .iter()
            .filter_map(|v| v["id"].as_str().map(str::to_string))
            .collect();
        own.insert(id, ids);
        cells.extend(c);
        agents.extend(a);
    }
    // E298 picks an agent in the list beside the canvas
    rig.lists = true;
    rig.init(&cells, &agents, false).await?;
    let launched = reset::children(rig, CANVAS).await?;
    Ok((stubs, own, launched))
}

fn launch(_: &str) -> Fut<'_, World> {
    Box::pin(async move {
        let dir = DIR.get().ok_or("the group's test dir is not set")?;
        let mut rig = Rig::new(dir, false)?;
        match up(&mut rig).await {
            Ok((stubs, own, launched)) => Ok(World {
                rig,
                stubs,
                own,
                launched,
                r: Checks::default(),
                info: Map::new(),
            }),
            Err(e) => {
                rig.stop().await;
                *LEFT.lock().map_err(|_| "a poisoned lock")? =
                    Some((rig, Checks::default(), Map::new()));
                Err(e)
            }
        }
    })
}

fn reset<'a>(w: &'a mut World, c: &'a Case) -> Fut<'a, ()> {
    Box::pin(async move {
        // what the last case made and left on the canvas (E298's terminal, when its play
        // stopped before deleting it), newest first
        reset::delete_new(&w.rig, CANVAS, CANVAS, &w.launched).await?;
        // the case's own chats alone are shown: the others share their rects
        let keep: Vec<&str> = w
            .own
            .get(c.id.as_str())
            .map(|v| v.iter().map(String::as_str).collect())
            .unwrap_or_default();
        reset::hide_except(&w.rig, CANVAS, &keep).await
    })
}

fn play<'a>(w: &'a mut World, c: &'a Case) -> Fut<'a, ()> {
    Box::pin(async move {
        let World {
            rig,
            stubs,
            r,
            info,
            ..
        } = w;
        match c.id.as_str() {
            "E280" => e280::case(rig, &stubs.e280, r, info).await,
            "E281" => e281::case(rig, &stubs.e281, r, info).await,
            "E298" => e298::case(rig, &stubs.e298, r, info).await,
            "E304" => e304::case(rig, &stubs.e304, r, info).await,
            "E305" => e305::case(rig, &stubs.e305, r, info).await,
            "E307" => e307::case(rig, &stubs.e307, r, info).await,
            "E350" => e350::case(rig, &stubs.e350, r, info).await,
            "E370" => e370::case(rig, &stubs.e370, &stubs.e370_other, r, info).await,
            other => Err(format!("{other}: no such case in this group").into()),
        }
    })
}

fn end(mut w: World) -> Fut<'static, ()> {
    Box::pin(async move {
        w.rig.stop().await;
        let mut wrote = Ok(());
        for (id, stub) in w.stubs.all() {
            if wrote.is_ok() {
                wrote = stub.write_requests(&w.rig.art.join("stub").join(id));
            }
            stub.stop();
        }
        *LEFT.lock().map_err(|_| "a poisoned lock")? = Some((w.rig, w.r, w.info));
        wrote
    })
}

/// The cases the `cases:` of `dir`'s `test.yaml` lists, in that order, each with its budget; an
/// id that is not a case of this group is that case's failure.
fn cases(dir: &Path) -> Result<(Vec<Case>, Vec<group::Outcome>)> {
    let spec: Value = serde_yaml::from_str(&std::fs::read_to_string(dir.join("test.yaml"))?)?;
    let listed: Vec<&str> = spec
        .get("cases")
        .and_then(Value::as_array)
        .map(|v| v.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let (mut run, mut out) = (Vec::new(), Vec::new());
    for id in listed {
        match CASES.iter().find(|(c, _)| *c == id) {
            Some((_, secs)) => run.push(Case::new(id, LAUNCH, *secs)),
            None => out.push(group::Outcome {
                id: id.to_string(),
                ok: false,
                note: format!("{id}: `cases:` names no case of this group"),
            }),
        }
    }
    Ok((run, out))
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let _ = DIR.set(ctx.dir.clone());
    let (run, mut outcomes) = cases(&ctx.dir)?;
    outcomes.extend(group::run(&run, launch, reset, play, end).await);
    if outcomes.is_empty() {
        return Err("the group ran no case: its test.yaml lists none under `cases:`".into());
    }
    let left = LEFT.lock().map_err(|_| "a poisoned lock")?.take();
    let (mut rig, mut r, mut info) = match left {
        Some(l) => l,
        None => (Rig::new(&ctx.dir, false)?, Checks::default(), Map::new()),
    };
    // a case that ended in an error or over its budget fails as itself, its note the check
    for o in &outcomes {
        info.insert(o.id.clone(), json!(o.note));
        if !o.ok {
            r.set(&o.note, false);
        }
    }
    Ok(r.finish(&mut rig, info, 15000))
}
