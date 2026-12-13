//! E283 scenario_kernel — #924: every scenario folder's kernel part, with no browser.
//!
//! Why whole product: the calls go to a real `fantastic canvas` host over the canvas's own socket, as the page sends them.
//!
//! For the folders its `test.yaml` lists under `cases:` (ONE host for all, each scenario reset by calls, each its own pass or fail, #925): the
//! calls of its `data.yaml` in order, each answer held to its `expect`, then each canvas's state
//! held to `expect.state` ([`scenarios::run::kernel`]). One check per scenario; its failures,
//! each starting with the scenario id, go into the summary.

use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::scenarios;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map};

pub const PROBE: Probe = Probe { id: "scenario_kernel", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    let (mut r, mut info) = (Checks::default(), Map::new());
    // one launch for all the scenarios: each reset by calls, each its own pass or fail
    let outcomes = scenarios::run::group(&ctx.dir, scenarios::run::KERNEL).await?;
    for o in &outcomes {
        info.insert(o.id.clone(), json!(o.note));
        r.set(&format!("{}: the kernel part", o.id), o.ok);
    }
    r.set("the scenarios folder holds a scenario", !outcomes.is_empty());
    Ok(r.finish(&mut rig, info, 3000))
}
