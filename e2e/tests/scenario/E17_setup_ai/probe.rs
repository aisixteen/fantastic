//! scenario/E17_setup_ai — the configured AI agent, made from its records (chat, provider, env-backed key store), answers and recalls. LIVE: the operator's vLLM (`VLLM_ENDPOINT`, the model, the KV overflow and the key from the environment); needs a real model run.
//!
//! Why whole product: the AI agent rehydrates from its records in the built shell and answers from the operator's real vLLM.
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
