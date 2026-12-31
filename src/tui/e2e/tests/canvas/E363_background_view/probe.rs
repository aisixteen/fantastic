//! E363 background_view — THE BACKGROUND AGENT'S OWN VIEW (#1463): see README.
//!
//! Why whole product: the view is served by the bundle and mounted by the page into a cell, and a press in it changes the page itself.

use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::Map;

#[path = "../E362_skin_view/pick_case.rs"]
mod pick_case;

pub const PROBE: Probe = Probe {
    id: "background_view",
    endpoints: &[],
    roster: &[],
    run: |ctx| Box::pin(main(ctx)),
};

const PICKS: pick_case::Picks = pick_case::Picks {
    id: "background",
    list: "list",
    default: "light",
    by_key: "halftone",
    by_other: "isoline-ember",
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
