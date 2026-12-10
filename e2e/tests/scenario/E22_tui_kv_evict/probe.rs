//! scenario/E22_tui_kv_evict — three vLLM agents on two KV slots: streamed drafts, LRU eviction, stop. LIVE: the operator's vLLM; needs a real model run.
//!
//! Why whole product: three vLLM agents on two KV slots evict each other on the operator's real vLLM, and the drafts stream through a real PTY.
//!
//! Every call or key and every expected frame is in `scenario.yaml` beside this
//! file; `fantastic_e2e::tui` plays it.

use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;

pub const PROBE: Probe = Probe { id: "E22_tui_kv_evict", endpoints: &["VLLM_ENDPOINT"], roster: &[], run: |ctx| Box::pin(main(ctx)) };

async fn main(ctx: Ctx) -> Result<Outcome> {
    fantastic_e2e::tui::run_scenario(&ctx).await
}
