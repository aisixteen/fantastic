//! E21 canvas_user — one host, ONE user: a tab places a cell (a child of the canvas).
//!
//! Why whole product: one host serves the canvas to a tab in a real browser, which places a cell as a child of the canvas through the page.

use fantastic_e2e::browser::canvas_user::run_scenario;
use fantastic_e2e::probe::{Ctx, Probe};

pub const PROBE: Probe = Probe { id: "canvas_user", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

async fn main(ctx: Ctx) -> fantastic_e2e::Result<fantastic_e2e::verdict::Outcome> {
    run_scenario(&ctx.dir.join("scenario.yaml"), "E21").await
}
