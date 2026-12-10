//! E19 canvas — the canvas, a thin web UI, end to end: a REAL headless Chrome over CDP, no model.
//!
//! Why whole product: a real headless Chrome over CDP drives the canvas web UI end to end.

use fantastic_e2e::browser::canvas::run_scenario;
use fantastic_e2e::probe::{Ctx, Probe};

pub const PROBE: Probe = Probe { id: "canvas", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

async fn main(ctx: Ctx) -> fantastic_e2e::Result<fantastic_e2e::verdict::Outcome> {
    run_scenario(&ctx.dir.join("scenario.yaml"), "E19").await
}
