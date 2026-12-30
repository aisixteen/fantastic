//! E155 store_view — HOST of the Renderers group (#925): the renderer probes E155, E156, E275,
//! E93, E78, E56, E306 and E351 on ONE launch, each a case reset by calls (never a relaunch), each its
//! own pass or fail.
//!
//! Why whole product: each case draws an agent's renderer in a real browser over a real host.
//!
//! The launch seeds what no call can make: E155's `ram_store`, E156's scheduler and E275's
//! `ram_store` (all three at 40,40), E56's exec `dev` (its port picked here) and its five panels
//! with their lines on `dev`, and E351's credential store, MCP connector and mail agent (each with
//! its line on the store; the two servers they use run from the launch to the end). E93's and E78's panels (no lines) and E306's terminal and file
//! views are made by the page's `create` in their cases. Each case's reset deletes what the last case's `create` calls made, then hides
//! every cell of the canvas but the case's own (cells seeded at one rect overlap); each case
//! closes its last page with the origin's storage cleared, so the next case opens a fresh page.
//! Every check keeps its member's name, prefixed `<case id>: `.

#[path = "case.rs"]
mod e155;
#[path = "../E156_scheduler_view/case.rs"]
mod e156;
#[path = "../E275_agent_page/case.rs"]
mod e275;
#[path = "../E306_views_resume/case.rs"]
mod e306;
#[path = "../E351_small_views_resume/case.rs"]
mod e351;
#[path = "../E56_dev_reactive/case.rs"]
mod e56;
#[path = "../E78_fit/case.rs"]
mod e78;
#[path = "../E93_reflect_view/case.rs"]
mod e93;

use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::group::{self, Case, Fut};
use fantastic_e2e::host::free_port;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

pub const PROBE: Probe = Probe {
    id: "store_view",
    endpoints: &[],
    roster: &[],
    run: |ctx| Box::pin(main(ctx)),
};

const CANVAS: &str = "canvas_root";
/// The group's one launch state: every case shares it.
const LAUNCH: &str = "renderers";
/// The cases in their order (the `cases:` of this folder's `test.yaml`), each with its
/// member's old `limits.seconds` as its budget.
const CASES: [(&str, f64); 8] = [
    ("E155", 300.0),
    ("E156", 300.0),
    ("E275", 120.0),
    ("E93", 300.0),
    ("E78", 150.0),
    ("E56", 120.0),
    ("E306", 180.0),
    ("E351", 150.0),
];

static DIR: OnceLock<PathBuf> = OnceLock::new();
/// What the world held when it ended: the checks, the info, the page waits that ran out.
type Left = (Checks, Map<String, Value>, Vec<String>);
static LEFT: Mutex<Option<Left>> = Mutex::new(None);

/// The group's world: one host, its seeds, and what the cases have found.
struct World {
    rig: Rig,
    /// E56's dev server port, picked at the launch (its exec record and programs carry it).
    port: u16,
    /// The MCP server and the mail server E351's agents use, up since the launch (their records name the ports).
    servers: e351::Servers,
    /// What the last case's `create` calls made: (canvas, holder, id).
    made: Vec<(String, String, String)>,
    r: Checks,
    info: Map<String, Value>,
}

/// The seeded cells case `id` shows; the reset hides every other cell of the canvas.
fn keep(id: &str) -> &'static [&'static str] {
    match id {
        "E155" => &[e155::ID],
        "E156" => &[e156::SCHED],
        "E275" => &[e275::ID],
        "E56" => &e56::SHOWN,
        "E351" => &[e351::CREDS, e351::MCP, e351::MAIL],
        // E93's and E78's panels and E306's cells are made in their cases, after the reset
        _ => &[],
    }
}

fn launch(_: &str) -> Fut<'_, World> {
    Box::pin(async move {
        let dir = DIR.get().ok_or("the group's test dir is not set")?;
        let mut rig = Rig::new_as(dir, false, "group")?;
        rig.build(&[], None).await?;
        rig.make_home()?;
        let port = free_port()?;
        let mut cells = vec![e155::seed(), e156::seed(), e275::seed()];
        cells.extend(e56::seeds(&rig, port)?);
        let servers = e351::servers().await?;
        cells.extend(e351::seeds(&servers));
        // E306 reads the list beside the canvas
        rig.lists = true;
        if let Err(e) = rig.init(&cells, &e56::host_agents(port), false).await {
            rig.stop().await;
            return Err(e);
        }
        Ok(World {
            rig,
            port,
            servers,
            made: Vec::new(),
            r: Checks::new(),
            info: Map::new(),
        })
    })
}

fn reset<'a>(w: &'a mut World, c: &'a Case) -> Fut<'a, ()> {
    Box::pin(async move {
        // (each case closes its last page with the origin's storage cleared: reset::clear_page)
        reset::delete_made(&w.rig, std::mem::take(&mut w.made)).await?;
        reset::hide_except(&w.rig, CANVAS, keep(&c.id)).await
    })
}

fn play<'a>(w: &'a mut World, c: &'a Case) -> Fut<'a, ()> {
    Box::pin(async move {
        let mut info = Map::new();
        let (rig, r, made) = (&mut w.rig, &mut w.r, &mut w.made);
        let res = match c.id.as_str() {
            "E155" => e155::case(rig, r, &mut info).await,
            "E156" => e156::case(rig, r, &mut info).await,
            "E275" => e275::case(rig, r, &mut info).await,
            "E93" => e93::case(rig, r, &mut info, made).await,
            "E78" => e78::case(rig, r, &mut info, made).await,
            "E56" => e56::case(rig, w.port, r, &mut info).await,
            "E306" => e306::case(rig, r, &mut info, made).await,
            "E351" => e351::case(rig, &w.servers, r, &mut info).await,
            other => Err(format!("{other}: no such case in this group").into()),
        };
        w.info.insert(c.id.clone(), Value::Object(info));
        res?;
        // a failed check of the case fails the case
        let own = format!("{}: ", c.id);
        let failed = w.r.failed().iter().filter(|n| n.starts_with(&own)).count();
        if failed == 0 {
            Ok(())
        } else {
            Err(format!("{failed} of its checks failed").into())
        }
    })
}

fn end(mut w: World) -> Fut<'static, ()> {
    Box::pin(async move {
        w.rig.stop().await;
        w.servers.mcp.server.stop();
        let misses = std::mem::take(&mut w.rig.misses);
        *LEFT.lock().map_err(|_| "a poisoned lock")? = Some((w.r, w.info, misses));
        Ok(())
    })
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    let _ = DIR.set(ctx.dir.clone());
    let cases: Vec<Case> = CASES
        .iter()
        .map(|(id, secs)| Case::new(id, LAUNCH, *secs))
        .collect();
    let outcomes = group::run(&cases, launch, reset, play, end).await;
    let (r, mut info, misses) = LEFT
        .lock()
        .map_err(|_| "a poisoned lock")?
        .take()
        .unwrap_or_default();
    rig.misses = misses;
    let (ok, cases_note) = group::verdict(&outcomes);
    let notes: Map<String, Value> = outcomes
        .iter()
        .map(|o| (o.id.clone(), json!(o.note)))
        .collect();
    info.insert("cases".into(), Value::Object(notes));
    let note = if ok {
        r.note_count()
    } else {
        format!("{} · {cases_note}", r.note_count())
    };
    let all = r.all();
    r.record(&mut rig, info, 3000);
    Ok(rig.finish(ok && all, &note))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_yaml_lists_the_cases_in_their_order() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../src/tui/e2e/tests/canvas/E155_store_view/test.yaml");
        let spec: Value =
            serde_yaml::from_str(&std::fs::read_to_string(dir).expect("its test.yaml")).unwrap();
        let listed: Vec<&str> = spec["cases"]
            .as_array()
            .expect("cases:")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(listed, CASES.map(|c| c.0));
    }

    #[test]
    fn a_seeded_cell_is_shown_only_in_its_own_case() {
        assert_eq!(keep("E155"), [e155::ID]);
        assert_eq!(keep("E156"), [e156::SCHED]);
        assert_eq!(keep("E275"), [e275::ID]);
        assert!(keep("E93").is_empty() && keep("E78").is_empty() && keep("E306").is_empty());
        assert!(e56::SHOWN.contains(&"dev"));
        assert_eq!(keep("E351"), [e351::CREDS, e351::MCP, e351::MAIL]);
    }
}
