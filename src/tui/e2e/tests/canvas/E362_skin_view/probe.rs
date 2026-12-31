//! E362 skin_view — THE SKIN AGENT'S OWN VIEW (#1462): see README.
//!
//! Why whole product: the view is served by the bundle and mounted by the page into a cell, and a press in it changes the page itself.

use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::Map;

#[path = "pick_case.rs"]
mod pick_case;

pub const PROBE: Probe = Probe {
    id: "skin_view",
    endpoints: &[],
    roster: &[],
    run: |ctx| Box::pin(main(ctx)),
};

const PICKS: pick_case::Picks = pick_case::Picks {
    id: "skin",
    list: "stock",
    default: "dark",
    by_key: "day",
    by_other: "ember",
};

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    let (mut r, mut info) = (Checks::new(), Map::new());
    let res = PICKS.play(&mut rig, &mut r, &mut info).await;
    rig.stop().await;
    if let Err(e) = res {
        r.set(&format!("the run ended: {e}"), false);
    }
    Ok(r.finish(&mut rig, info, 6000))
}
