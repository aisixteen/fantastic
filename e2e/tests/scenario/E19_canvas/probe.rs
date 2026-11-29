//! E19 canvas — the canvas, a thin web UI, end to end: a REAL headless Chrome over CDP, no model.
//!
//! The Rust twin of `runners/canvas.py` playing `scenario.yaml` (#779 wave 5a). The scenario
//! still runs under `run.py` until the canvas phase validates this one; run it by hand with
//! `fantastic-e2e probe e2e/tests/scenario/E19_canvas`.

use fantastic_e2e::browser::canvas::run_scenario;
use fantastic_e2e::probe::{Ctx, Probe};

pub const PROBE: Probe = Probe { id: "canvas", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

async fn main(ctx: Ctx) -> fantastic_e2e::Result<fantastic_e2e::verdict::Outcome> {
    run_scenario(&ctx.dir.join("scenario.yaml"), "E19").await
}
