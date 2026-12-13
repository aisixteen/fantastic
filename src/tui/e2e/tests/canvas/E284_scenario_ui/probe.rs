//! E284 scenario_ui — #924: every scenario folder through the page.
//!
//! Why whole product: a real browser opens the page on a real host; the UI step drives it through the semantic driver and the page's state is read back.
//!
//! For each folder under `e2e/scenarios/` (one host each, its logs in `<id>_<scenario>`): its
//! kernel part, then its UI part ([`scenarios::run::scenario`]): the page opens on `data.page`
//! at `data.viewport`, the scenario's UI step runs, and the page's semantic state (the debug
//! page hook) must hold `expect.page`. A kernel pass with a UI failure names the broken input
//! path. Muted until the rig builds a debug CLI for it in the CI run (#922).

use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::scenarios;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map};

pub const PROBE: Probe = Probe { id: "scenario_ui", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

async fn one(ctx: &Ctx, s: &scenarios::Scenario) -> Result<Vec<String>> {
    let mut rig = Rig::new_as(&ctx.dir, false, &s.id)?;
    // the page's own default view (no remembered choice)
    rig.view = None;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    let res = async {
        rig.init(&[], &[], false).await?;
        scenarios::run::scenario(&mut rig, s).await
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
        r.set(&format!("{} {}: the kernel part, then the page", s.id, s.slug), fails.is_empty());
    }
    r.set("the scenarios folder holds a scenario", !all.is_empty());
    Ok(r.finish(&mut rig, info, 3000))
}
