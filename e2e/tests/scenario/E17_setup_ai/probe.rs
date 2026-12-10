//! scenario/E17_setup_ai — the set-up page writes the configured AI agent, stores its key, and it answers. LIVE: the operator's vLLM (`VLLM_ENDPOINT`, the model, the sizing and the key from the environment); needs a real model run.
//!
//! Why whole product: the set-up page writes the AI agent and its key, and the agent answers from the operator's real vLLM.
//!
//! Every call or key and every expected frame is in `scenario.yaml` beside this
//! file; `fantastic_e2e::tui` plays it.

use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;

pub const PROBE: Probe = Probe { id: "E17_setup_ai", endpoints: &["VLLM_ENDPOINT"], roster: &[], run: |ctx| Box::pin(main(ctx)) };

async fn main(ctx: Ctx) -> Result<Outcome> {
    fantastic_e2e::tui::run_scenario(&ctx).await
}
