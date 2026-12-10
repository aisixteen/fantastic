//! agentic_advanced/pause_resume — NO MODEL: `pause`, three messages held, a kernel restart,
//! a fourth message, `resume`; run by `fantastic_e2e::agentic::pause`.
//!
//! Why whole product: `pause`, held messages, a kernel process restart and `resume` are driven on the packaged host; the held messages cross a real restart.

use fantastic_e2e::agentic::common::Env;
use fantastic_e2e::agentic::pause::{play, Opts};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;

pub const PROBE: Probe = Probe { id: "pause_resume", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

async fn main(ctx: Ctx) -> Result<Outcome> {
    let env = Env::of(&ctx)?;
    play(&env, &Opts::default()).await
}
