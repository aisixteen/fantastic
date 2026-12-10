//! agentic_advanced/subai (E30) — a sub-agentic ROUTINE: a new AI, a new code agent, the
//! clock at the AI, the multiplier in code. The fixture, the task and the scoring live in
//! `fantastic_e2e::agentic::subai` (E31 plays the same module with more asked of it, and
//! the free `harness/E261_agentic_subai` plays it against a scripted model).
//!
//! Why whole product: a real model builds an AI chat, a code agent and a clock on a live kernel, and the scorer reads the running system, not the prose.

use fantastic_e2e::agentic::common::Env;
use fantastic_e2e::agentic::subai::{self, Opts};
use fantastic_e2e::ai::backends::backend;
use fantastic_e2e::probe::{Ctx, Probe, RosterAgent};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;

const fn at(id: &'static str, handler_module: &'static str) -> RosterAgent {
    RosterAgent { id, handler_module, parent_id: "rest" }
}

/// The fixture the probe builds; the providers (`brain_prov`, `ai_prov`) take the plug's own
/// bundle, so they are not declared. What the model builds is not declared either.
pub const PROBE: Probe = Probe {
    id: "subai",
    endpoints: &[],
    roster: &[
        at("kernel_store", "file_bridge.tools"),
        at("readings", "file_bridge.tools"),
        at("totals", "file_bridge.tools"),
        at("user", "user_probe.tools"),
        at("clock", "scheduler.tools"),
        at("runner", "exec_bridge.tools"),
        at("brain", "ai_chat.tools"),
        at("ai", "ai_chat.tools"),
    ],
    run: |ctx| Box::pin(main(ctx)),
};

async fn main(ctx: Ctx) -> Result<Outcome> {
    let env = Env::of(&ctx)?;
    let bk = backend(None)?;
    let blockers = bk.blockers();
    if !blockers.is_empty() {
        for b in &blockers {
            println!("  {b}");
        }
        return Ok(Outcome::Fail("backend not named".into()));
    }
    let opts = Opts::from_env(subai::task(), "build a sub-agentic routine that survives the conversation")?;
    let played = subai::play(&env, &bk, None, &opts).await?;
    Ok(Outcome::of(played.ok, played.note))
}
