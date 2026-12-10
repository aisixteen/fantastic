//! agentic_advanced/self_complete — a thin probe over `fantastic_e2e::agentic::self_complete`: the model the
//! plug `BACKEND` names runs it (no model, endpoint or key is named here).
//!
//! Why whole product: a real model, named by the plug, drives the kernel through its own verbs and the result is scored on the kernel's state.

use fantastic_e2e::agentic::common::Env;
use fantastic_e2e::ai::backends::backend;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;

pub const PROBE: Probe = Probe { id: "self_complete", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

async fn main(ctx: Ctx) -> Result<Outcome> {
    let env = Env::of(&ctx)?;
    let bk = backend(None)?;
    fantastic_e2e::agentic::self_complete::run(&env, &bk).await
}
