//! E21 canvas_user — one host, ONE user: a tab gets in through `user`, and `around` reads the page records.
//!
//! The Rust twin of `runners/canvas_user.py` playing `scenario.yaml` (#779 wave 5a). The
//! scenario still runs under `run.py` until the canvas phase validates this one; run it by
//! hand with `fantastic-e2e probe e2e/tests/scenario/E21_canvas_user`.

use fantastic_e2e::browser::canvas_user::run_scenario;
use fantastic_e2e::probe::{Ctx, Probe};

pub const PROBE: Probe = Probe { id: "canvas_user", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

async fn main(ctx: Ctx) -> fantastic_e2e::Result<fantastic_e2e::verdict::Outcome> {
    run_scenario(&ctx.dir.join("scenario.yaml"), "E21").await
}
