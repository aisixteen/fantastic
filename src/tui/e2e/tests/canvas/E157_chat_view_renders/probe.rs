//! E157 chat_view_renders — THE HOST of the Chat-A group (#925): ONE launch for the chat view's
//! cases, each reset by calls, never by a relaunch; each case its own pass or fail.
//!
//! Why whole product: each case drives the chat's renderer in a real browser over the packaged host, from a scripted model.
//!
//! The cases, in the order its `test.yaml` lists them under `cases:`, each body in its own `case.rs`:
//! * E157 — the chat view renders: bubbles, the tool row, an inquiry, a reload, a message from
//!   outside, other call forms, the history controls (`case.rs` beside this file);
//! * E297 — a `line_summary` call shows on the tree row and the chat head (`../E297_line_summary_view/case.rs`);
//! * E299 — Send now cuts the reply in flight; Enter, Stop, Esc (`../E299_force_send/case.rs`);
//! * E302 — the view re-reads after a socket cut or dropped events (`../E302_chat_reconnect/case.rs`);
//! * E349 — "back to here" on a message takes the conversation back to it (`../E349_chat_rewind/case.rs`).
//!
//! THE LAUNCH: one host (the CLI with vLLM), one scripted vLLM stub, and every case's chats
//! seeded together as records with their providers at the stub (distinct ids: a chat with lines
//! to its provider is no record a call can make).
//!
//! THE RESET before each case: a page the case before left open is closed, its storage cleared;
//! every chat of the launch runs no pass (one still running is stopped), so no pass of a case
//! before lands in this case's stub counts; the case's own chats are shown and every other one
//! hidden (seeded cells overlap: a real click must hit the case's own); the case's scripted
//! model is set on the stub. Each case opens its own page and closes it with its storage cleared.
//!
//! Each check keeps its old name, prefixed with its case id (`E297: a) the chat head shows the
//! line`). A case that errs, or runs out of its budget, also fails `<id>: the case ran to its end`.

use fantastic_e2e::browser::canvas::CANVAS;
use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::{Rig, RigPage};
use fantastic_e2e::group::{self, Case, Fut};
use fantastic_e2e::kernel_fx;
use fantastic_e2e::mocks::Mock;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

#[path = "case.rs"]
mod e157;
#[path = "../E297_line_summary_view/case.rs"]
mod e297;
#[path = "../E299_force_send/case.rs"]
mod e299;
#[path = "../E302_chat_reconnect/case.rs"]
mod e302;
#[path = "../E349_chat_rewind/case.rs"]
mod e349;

pub const PROBE: Probe = Probe {
    id: "chat_view_renders",
    endpoints: &[],
    roster: &[],
    run: |ctx| Box::pin(main(ctx)),
};

/// The group's one launch state: the vLLM stub and every case's chats seeded.
const LAUNCH: &str = "chats";

/// How long the reset waits for every chat of the launch to run no pass.
const QUIET_SECS: u64 = 30;

/// One case of the group.
struct Member {
    /// Its id, the member folder's stem.
    id: &'static str,
    /// Its budget: the member's own `limits.seconds` before the group.
    secs: f64,
    /// Its chats: shown while it runs, every other chat of the launch hidden.
    chats: &'static [&'static str],
    /// Its chats as records, seeded at the launch.
    seeds: fn(&Mock) -> (Vec<Value>, Vec<(String, Value)>),
    /// Its scripted model, set on the stub before it.
    script: fn(&Mock),
}

/// Every case of the group.
static MEMBERS: [Member; 5] = [
    Member {
        id: "E157",
        secs: 210.0,
        chats: e157::CHATS,
        seeds: e157::seeds,
        script: e157::script,
    },
    Member {
        id: "E297",
        secs: 90.0,
        chats: e297::CHATS,
        seeds: e297::seeds,
        script: e297::script,
    },
    Member {
        id: "E299",
        secs: 180.0,
        chats: e299::CHATS,
        seeds: e299::seeds,
        script: e299::script,
    },
    Member {
        id: "E302",
        secs: 300.0,
        chats: e302::CHATS,
        seeds: e302::seeds,
        script: e302::script,
    },
    Member {
        id: "E349",
        secs: 180.0,
        chats: e349::CHATS,
        seeds: e349::seeds,
        script: e349::script,
    },
];

fn member(id: &str) -> Result<&'static Member> {
    MEMBERS
        .iter()
        .find(|m| m.id == id)
        .ok_or_else(|| format!("{id}: no case of this group").into())
}

static DIR: OnceLock<PathBuf> = OnceLock::new();
/// What the world held when it ended: the checks and every case's info notes.
static OUT: Mutex<Option<(Checks, Map<String, Value>)>> = Mutex::new(None);

/// THE GROUP'S WORLD: the host and the stub of the one launch, the page a case has open, and
/// the checks every case sets.
pub struct World {
    /// The host.
    pub rig: Rig,
    /// The scripted vLLM model every chat of the launch asks.
    pub stub: Mock,
    /// The page the running case has open.
    pub page: Option<RigPage>,
    /// The group's one set of checks.
    pub r: Checks,
    /// The running case's info notes.
    pub info: Map<String, Value>,
    /// Every case's info notes, by case id.
    notes: Map<String, Value>,
    /// The case whose notes `info` holds.
    case: Option<String>,
}

impl World {
    /// File the running case's info notes under its id.
    fn file(&mut self) {
        if let Some(id) = self.case.take() {
            self.notes
                .insert(id, Value::Object(std::mem::take(&mut self.info)));
        }
    }
}

fn launch(state: &str) -> Fut<'_, World> {
    Box::pin(async move {
        let dir = DIR.get().ok_or("the group's test dir is not set")?;
        let mut rig = Rig::new_as(dir, false, state)?;
        rig.build(&["vllm"], None).await?;
        let stub = Mock::vllm("stub").await?;
        rig.make_home()?;
        // every case's chats with their providers at the stub, seeded together once
        let (mut cells, mut agents) = (Vec::new(), Vec::new());
        for m in &MEMBERS {
            let (c, a) = (m.seeds)(&stub);
            cells.extend(c);
            agents.extend(a);
        }
        // E297 and E349 read the list beside the canvas
        rig.lists = true;
        if let Err(e) = rig.init(&cells, &agents, false).await {
            rig.stop().await;
            stub.stop();
            return Err(e);
        }
        Ok(World {
            rig,
            stub,
            page: None,
            r: Checks::default(),
            info: Map::new(),
            notes: Map::new(),
            case: None,
        })
    })
}

/// Whether chat `id` runs no pass now: its `status` is not generating and holds no current call.
async fn idle(rig: &Rig, id: &str) -> Result<bool> {
    let st = rig.cell_call(id, json!({"type": "status"})).await?;
    if let Some(e) = st.get("error") {
        return Err(format!("{id} status: {e}").into());
    }
    Ok(
        st["generating"] != json!(true)
            && !st["current"].as_object().is_some_and(|c| !c.is_empty()),
    )
}

/// Every chat of the launch runs no pass: one a case before left running (it failed or ran out
/// of its budget) is stopped, so none lands in the next case's stub counts.
async fn quiet(rig: &Rig) -> Result<()> {
    let all: Vec<&str> = MEMBERS
        .iter()
        .flat_map(|m| m.chats.iter().copied())
        .collect();
    for id in &all {
        if !idle(rig, id).await? {
            let stopped = rig.cell_call(id, json!({"type": "stop"})).await?;
            if let Some(e) = stopped.get("error") {
                return Err(format!("{id} stop: {e}").into());
            }
        }
    }
    let held = kernel_fx::until(Duration::from_secs(QUIET_SECS), || async {
        for id in &all {
            if !idle(rig, id).await? {
                return Ok(false);
            }
        }
        Ok(true)
    })
    .await?;
    if held {
        Ok(())
    } else {
        Err(format!("a chat of the launch still runs a pass after {QUIET_SECS} s").into())
    }
}

fn reset_case<'a>(w: &'a mut World, c: &'a Case) -> Fut<'a, ()> {
    Box::pin(async move {
        w.file();
        w.case = Some(c.id.clone());
        let m = member(&c.id)?;
        if let Some(rp) = w.page.take() {
            reset::clear_page(&mut w.rig, rp).await?;
        }
        quiet(&w.rig).await?;
        reset::hide_except(&w.rig, CANVAS, m.chats).await?;
        (m.script)(&w.stub);
        Ok(())
    })
}

fn play<'a>(w: &'a mut World, c: &'a Case) -> Fut<'a, ()> {
    Box::pin(async move {
        match c.id.as_str() {
            "E157" => e157::case(w).await,
            "E297" => e297::case(w).await,
            "E299" => e299::case(w).await,
            "E302" => e302::case(w).await,
            "E349" => e349::case(w).await,
            id => Err(format!("{id}: no case of this group").into()),
        }
    })
}

fn end(mut w: World) -> Fut<'static, ()> {
    Box::pin(async move {
        // the last case's page, when it ran out of its budget with it open
        let closed = match w.page.take() {
            Some(rp) => reset::clear_page(&mut w.rig, rp).await,
            None => Ok(()),
        };
        w.file();
        w.rig.stop().await;
        let wrote = w.stub.write_requests(&w.rig.art.join("stub").join("stub"));
        w.stub.stop();
        *OUT.lock().map_err(|_| "a poisoned lock")? = Some((w.r, w.notes));
        closed.and(wrote)
    })
}

/// The cases `spec`'s `cases:` lists, in its order, and a failure for each id it lists that is
/// no case of the group and for each case of the group it does not list.
fn cases_of(spec: &Value) -> (Vec<Case>, Vec<group::Outcome>) {
    let listed: Vec<&str> = spec["cases"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let fail = |id: &str, why: &str| group::Outcome {
        id: id.to_string(),
        ok: false,
        note: format!("{id}: {why}"),
    };
    let mut cases = Vec::new();
    let mut bad = Vec::new();
    for id in &listed {
        match member(id) {
            Ok(m) => cases.push(Case::new(m.id, LAUNCH, m.secs)),
            Err(_) => bad.push(fail(id, "`cases:` names no case of this group")),
        }
    }
    for m in MEMBERS.iter().filter(|m| !listed.contains(&m.id)) {
        bad.push(fail(
            m.id,
            "a case of this group that `cases:` does not list",
        ));
    }
    (cases, bad)
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    let _ = DIR.set(ctx.dir.clone());
    let (cases, mut outcomes) = cases_of(&rig.spec);
    outcomes.extend(group::run(&cases, launch, reset_case, play, end).await);
    let (mut r, mut info) = OUT
        .lock()
        .map_err(|_| "a poisoned lock")?
        .take()
        .unwrap_or_default();
    for o in outcomes.iter().filter(|o| !o.ok) {
        r.set(&format!("{}: the case ran to its end", o.id), false);
        println!("  {}", o.note);
    }
    let notes: Vec<&str> = outcomes.iter().map(|o| o.note.as_str()).collect();
    info.insert("cases".into(), json!(notes));
    Ok(r.finish(&mut rig, info, 4000))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cases_are_the_listed_members_in_order() {
        let (cases, bad) = cases_of(&json!({"cases": ["E297", "E157", "E349", "E302", "E299"]}));
        let ids: Vec<&str> = cases.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["E297", "E157", "E349", "E302", "E299"]);
        assert!(bad.is_empty());
        assert!(cases.iter().all(|c| c.launch == LAUNCH));
        assert_eq!(cases[0].budget, Duration::from_secs(90));
    }

    #[test]
    fn an_unknown_or_an_unlisted_case_fails() {
        let (cases, bad) = cases_of(&json!({"cases": ["E157", "E999"]}));
        assert_eq!(cases.len(), 1);
        let notes: Vec<&str> = bad.iter().map(|o| o.note.as_str()).collect();
        assert_eq!(
            notes,
            [
                "E999: `cases:` names no case of this group",
                "E297: a case of this group that `cases:` does not list",
                "E299: a case of this group that `cases:` does not list",
                "E302: a case of this group that `cases:` does not list",
                "E349: a case of this group that `cases:` does not list",
            ]
        );
    }

    #[test]
    fn every_chat_belongs_to_one_case() {
        let mut ids: Vec<&str> = MEMBERS
            .iter()
            .flat_map(|m| m.chats.iter().copied())
            .collect();
        let n = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), n, "every chat belongs to one case");
    }
}
