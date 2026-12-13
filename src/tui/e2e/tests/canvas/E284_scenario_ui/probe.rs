//! E284 scenario_ui — #924: every scenario folder through the page.
//!
//! Why whole product: a real browser opens the page on a real host; the UI step drives it through the semantic driver and the page's state is read back.
//!
//! For the folders its `test.yaml` lists under `cases:` (ONE host for all, each scenario reset by calls, each its own pass or fail, #925): its
//! kernel part, then its UI part ([`scenarios::run::scenario`]): the page opens on `data.page`
//! at `data.viewport`, the scenario's UI step runs, and the page's semantic state (the debug
//! page hook) must hold `expect.page`. A kernel pass with a UI failure names the broken input
//! path.  The rig sets `page_hook`, so its CLI is a debug build.

use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::scenarios;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map};

pub const PROBE: Probe = Probe { id: "scenario_ui", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    let (mut r, mut info) = (Checks::default(), Map::new());
    // one launch for all the scenarios: each reset by calls, each its own pass or fail
    let outcomes = scenarios::run::group(&ctx.dir, scenarios::run::PAGE).await?;
    for o in &outcomes {
        info.insert(o.id.clone(), json!(o.note));
        r.set(&format!("{}: the kernel part, then the page", o.id), o.ok);
    }
    r.set("the scenarios folder holds a scenario", !outcomes.is_empty());
    Ok(r.finish(&mut rig, info, 3000))
}
