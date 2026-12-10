//! agentic_advanced/new_tool — the model writes a NEW agent and uses it as a tool (#727).
//!
//! Why whole product: a real model writes a new agent's program and uses it as a tool on a live kernel; the digest it returns can only come from the program running as a real process.
//!
//! The whole run, its scoring and the claim live in [`fantastic_e2e::agentic::new_tool`]
//! (E162, the free twin, scripts the same route; `harness/agentic_new_tool` plays the
//! module against a scripted model). A MODEL runs: the plug `BACKEND` names.

use fantastic_e2e::agentic::common::Env;
use fantastic_e2e::agentic::new_tool;
use fantastic_e2e::ai::backends::backend;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;

pub const PROBE: Probe = Probe { id: "new_tool", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let env = Env::of(&ctx)?;
    new_tool::run(&env, &bk).await
}
