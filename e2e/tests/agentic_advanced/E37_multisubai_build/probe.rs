//! agentic_advanced/multisubai_build — the creator builds the three-solver team, sleeps, is
//! woken by its conclusion, validates, deletes the fleet, stops. Run by
//! `fantastic_e2e::agentic::multisubai`.
//!
//! Why whole product: a real model builds, sleeps, is woken and deletes a fleet of agents on a live kernel; the scored claim is the model's own route through the product.

use fantastic_e2e::agentic::common::Env;
use fantastic_e2e::ai::backends::backend;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;

pub const PROBE: Probe = Probe { id: "multisubai_build", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

async fn main(ctx: Ctx) -> Result<Outcome> {
    let env = Env::of(&ctx)?;
    let bk = backend(None)?;
    fantastic_e2e::agentic::multisubai::run_build(&env, &bk).await
}
