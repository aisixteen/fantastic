//! agentic_advanced/multisubai — three solvers, three oracles, one code: the harness builds
//! and kicks off; the swarm solves. Run by `fantastic_e2e::agentic::multisubai`.
//!
//! Why whole product: a real model swarm solves three oracles on a live kernel; the claim is the whole swarm running on the packaged host.

use fantastic_e2e::agentic::common::Env;
use fantastic_e2e::ai::backends::backend;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;

pub const PROBE: Probe = Probe { id: "multisubai", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

async fn main(ctx: Ctx) -> Result<Outcome> {
    let env = Env::of(&ctx)?;
    let bk = backend(None)?;
    fantastic_e2e::agentic::multisubai::run_solve(&env, &bk).await
}
