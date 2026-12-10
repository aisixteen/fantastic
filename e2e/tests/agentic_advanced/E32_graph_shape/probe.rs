//! agentic_advanced/graph_shape — A/B: does naming the graph change the shape it builds? The
//! fixture, the readings, the scoring and the canary are the `build` probe's own
//! ([`fantastic_e2e::agentic::build`]): two copies of a scoring path let the arms diverge
//! silently. ONE variable: the `graph` arm's task carries one extra paragraph (`ARM=bare|graph`).
//!
//! Why whole product: a real model builds a multi-agent system on a live kernel and the A/B reads the shape of the tree it left.

use fantastic_e2e::agentic::build;
use fantastic_e2e::agentic::common::Env;
use fantastic_e2e::ai::backends::backend;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;

pub const PROBE: Probe = Probe { id: "graph_shape", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

async fn main(ctx: Ctx) -> Result<Outcome> {
    let env = Env::of(&ctx)?;
    let bk = backend(None)?;
    build::graph_shape(&env, &bk).await
}
