//! E283 scenario_kernel — #924: every scenario folder's kernel part, with no browser.
//!
//! Why whole product: the calls go to a real `fantastic canvas` host over the canvas's own socket, as the page sends them.
//!
//! For each folder under `e2e/scenarios/` (one host each, its logs in `<id>_<scenario>`): the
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

async fn one(ctx: &Ctx, s: &scenarios::Scenario) -> Result<Vec<String>> {
    let mut rig = Rig::new_as(&ctx.dir, false, &s.id)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    let res = async {
        rig.start().await?;
        scenarios::run::kernel(&rig, s).await
    }
    .await;
    rig.stop().await;
    res
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let all = scenarios::load_all(&scenarios::root_dir())?;
    let mut rig = Rig::new(&ctx.dir, false)?;
    let (mut r, mut info) = (Checks::default(), Map::new());
    for s in &all {
        let fails = one(&ctx, s).await.unwrap_or_else(|e| vec![format!("{}: {e}", s.id)]);
        info.insert(s.id.clone(), json!(fails));
        r.set(&format!("{} {}: the kernel part", s.id, s.slug), fails.is_empty());
    }
    r.set("the scenarios folder holds a scenario", !all.is_empty());
    Ok(r.finish(&mut rig, info, 3000))
}
