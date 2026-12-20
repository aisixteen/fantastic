//! E138 headless_web — the HEADLESS GROUP (#925): E138 and E139 on one launch.
//!
//! Why whole product: `fantastic --headless` is started in a folder a `canvas` run recorded and
//! serves the page, the sockets and the routes of several agents on one real host.
//!
//! The launch: one `canvas` run records `web`, the canvas page and its socket leg; with the host
//! stopped, each case's records go in (E138: `note.txt` allowed on `static_files`; E139: a second
//! `web_ws` leg `page_ws` with `route: /page_ws/ws`); then ONE `fantastic --headless` in the same
//! folder. The cases its `test.yaml` lists under `cases:` run on that host in order, each its own
//! pass or fail ([`group::run`]); every check is named `<case id>: <its old name>`.
//!
//! * `E138` ([`e138`]): the recorded web serves the page, the canvas socket and `static_files`;
//! * `E139` ([`e139`]): the canvas's catch-all socket and the literal route both call.
//!
//! No reset between cases: both only read over HTTP and the sockets.

#[path = "case.rs"]
mod e138;
#[path = "../E139_ws_route/case.rs"]
mod e139;

use fantastic_e2e::browser::export_probe::Headless;
use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::group::{self, Case, Fut};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{Map, Value};
use std::sync::Mutex;

pub const PROBE: Probe = Probe {
    id: "headless_web",
    endpoints: &[],
    roster: &[],
    run: |ctx| Box::pin(main(ctx)),
};

/// The launch state every case shares.
const LAUNCH: &str = "headless";

/// Each case's budget: its old `limits.seconds`.
const BUDGETS: [(&str, f64); 2] = [("E138", 120.0), ("E139", 120.0)];

/// What `main` hands the launch and `end` hands back: the rig, the one set of checks, the info
/// (each case's under its id).
struct Held {
    rig: Rig,
    r: Checks,
    info: Map<String, Value>,
}

/// The launch and the end are plain fns: they take and give back [`Held`] here.
static HELD: Mutex<Option<Held>> = Mutex::new(None);

fn put(h: Held) -> Result<()> {
    *HELD.lock().map_err(|_| "a poisoned lock")? = Some(h);
    Ok(())
}

fn take() -> Result<Held> {
    let h = HELD.lock().map_err(|_| "a poisoned lock")?.take();
    h.ok_or_else(|| "the group's rig is not held".into())
}

/// ONE LAUNCH: the recorded project served by one `--headless` host.
struct World {
    held: Held,
    host: Headless,
    /// The canvas page's last answer while the host came up: `(status, body)`.
    page: (u16, String),
    /// What E138's `note.txt` holds.
    nonce: String,
}

/// The first `canvas` (it records `web`, the canvas agents and `canvas_ws`), stopped; each case's
/// records; then `--headless`.
async fn up(rig: &mut Rig) -> Result<(Headless, (u16, String), String)> {
    rig.start().await?;
    rig.stop().await;
    let nonce = e138::seed(rig)?;
    e139::seed(rig)?;
    let (host, status, body) = Headless::serve(rig).await?;
    Ok((host, (status, body), nonce))
}

fn launch(_: &str) -> Fut<'_, World> {
    Box::pin(async move {
        let mut held = take()?;
        match up(&mut held.rig).await {
            Ok((host, page, nonce)) => Ok(World {
                held,
                host,
                page,
                nonce,
            }),
            Err(e) => {
                held.rig.stop().await;
                put(held)?;
                Err(e)
            }
        }
    })
}

fn reset<'a>(_: &'a mut World, _: &'a Case) -> Fut<'a, ()> {
    // nothing to put back: no case changes the host, its records or the project
    Box::pin(async { Ok(()) })
}

fn play<'a>(w: &'a mut World, c: &'a Case) -> Fut<'a, ()> {
    Box::pin(async move {
        let Held { rig, r, info: all } = &mut w.held;
        let mut info = Map::new();
        let res = match c.id.as_str() {
            "E138" => e138::case(rig, &w.page, &w.nonce, r, &mut info).await,
            "E139" => e139::case(rig, &w.page, r, &mut info).await,
            other => Err(format!("{other}: no such case in this group").into()),
        };
        all.insert(c.id.clone(), Value::Object(info));
        res?;
        let mine = format!("{}: ", c.id);
        let failed: Vec<&str> = r
            .failed()
            .into_iter()
            .filter(|n| n.starts_with(&mine))
            .collect();
        if failed.is_empty() {
            Ok(())
        } else {
            Err(format!("failed: {}", failed.join(", ")).into())
        }
    })
}

fn end(mut w: World) -> Fut<'static, ()> {
    Box::pin(async move {
        w.host.stop().await;
        w.held.rig.stop().await;
        put(w.held)
    })
}

/// The cases the `cases:` of the test's `test.yaml` names, in its order, each with its budget;
/// a name with no budget here is a failure of that case.
fn cases(spec: &Value) -> (Vec<Case>, Vec<group::Outcome>) {
    let mut run = Vec::new();
    let mut out = Vec::new();
    for id in spec
        .get("cases")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        match BUDGETS.iter().find(|(c, _)| *c == id) {
            Some((_, secs)) => run.push(Case::new(id, LAUNCH, *secs)),
            None => out.push(group::Outcome {
                id: id.to_string(),
                ok: false,
                note: format!("{id}: `cases:` names no case of this group"),
            }),
        }
    }
    (run, out)
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home()?;
    let (run, mut outcomes) = cases(&rig.spec);
    put(Held {
        rig,
        r: Checks::new(),
        info: Map::new(),
    })?;
    outcomes.extend(group::run(&run, launch, reset, play, end).await);
    let Held { mut rig, r, info } = take()?;
    r.record(&mut rig, info, 0);
    let (ok, note) = group::verdict(&outcomes);
    Ok(rig.finish(ok && r.all(), &format!("{}; {note}", r.note_all())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_cases_are_the_yaml_list_with_their_budgets() {
        let (run, out) = cases(&json!({"cases": ["E139", "E138", "E1"]}));
        let ids: Vec<&str> = run.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["E139", "E138"]);
        assert!(run
            .iter()
            .all(|c| c.launch == LAUNCH && c.budget.as_secs() == 120));
        assert_eq!(out.len(), 1);
        assert!(!out[0].ok && out[0].note.starts_with("E1: "));
    }
}
