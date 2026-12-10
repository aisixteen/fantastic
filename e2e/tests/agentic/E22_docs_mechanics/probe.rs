//! agentic/docs_mechanics — a reflect says what an agent IS, and with `tier`/`verb`/`part` how to
//! call it: the model finds a vault five levels down and learns to open it (the logic and the
//! scoring are [`fantastic_e2e::agentic::docs`]). A MODEL runs: the plug `BACKEND` names (no
//! model, endpoint or key is named here).
//!
//! Why whole product: a real model finds a vault five levels down by `reflect` and opens it on a live kernel.

use fantastic_e2e::agentic::common::Env;
use fantastic_e2e::agentic::docs::{self, DocsOpts};
use fantastic_e2e::ai::backends::backend;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;

pub const PROBE: Probe = Probe { id: "docs_mechanics", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

async fn main(ctx: Ctx) -> Result<Outcome> {
    let env = Env::of(&ctx)?;
    let bk = backend(None)?;
    docs::play(&env, &bk, &DocsOpts::from_env()?).await
}
