//! agentic_advanced/inquiry — a thin probe over `fantastic_e2e::agentic::inquiry`: the model the
//! plug `BACKEND` names runs it (no model, endpoint or key is named here).
//!
//! Why whole product: a real model asks the person in its own chat on a live kernel and the answer is scored on the kernel's state.

use fantastic_e2e::agentic::common::Env;
use fantastic_e2e::ai::backends::backend;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;

pub const PROBE: Probe = Probe { id: "inquiry", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

async fn main(ctx: Ctx) -> Result<Outcome> {
    let env = Env::of(&ctx)?;
    let bk = backend(None)?;
    fantastic_e2e::agentic::inquiry::run(&env, &bk).await
}
