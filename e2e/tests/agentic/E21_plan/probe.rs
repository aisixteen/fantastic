//! agentic/plan — plan, change, report: set the correct client-readability posture on three
//! guards from what each one's description says (the logic and the scoring are
//! [`fantastic_e2e::agentic::plan`]). A MODEL runs: the plug `BACKEND` names (no model, endpoint
//! or key is named here).
//!
//! Why whole product: a real model changes the posture of three guards on a live kernel from what their descriptions say, and the score reads the guards' state.

use fantastic_e2e::agentic::common::Env;
use fantastic_e2e::agentic::plan::{self, PlanOpts};
use fantastic_e2e::ai::backends::backend;
use fantastic_e2e::probe::{Ctx, Probe, RosterAgent};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;

const FILE: &str = "file_bridge.tools";

pub const PROBE: Probe = Probe {
    id: "plan",
    endpoints: &[],
    roster: &[
        RosterAgent { id: "kernel_store", handler_module: FILE, parent_id: "rest" },
        RosterAgent { id: "user", handler_module: "user_probe.tools", parent_id: "rest" },
        RosterAgent { id: "yaml_store", handler_module: FILE, parent_id: "rest" },
        RosterAgent { id: "shell", handler_module: "exec_bridge.tools", parent_id: "rest" },
        RosterAgent { id: "probe_web", handler_module: "web.tools", parent_id: "rest" },
        RosterAgent { id: "ai", handler_module: "ai_chat.tools", parent_id: "rest" },
        RosterAgent { id: "assets", handler_module: FILE, parent_id: "ai" },
        RosterAgent { id: "transcripts", handler_module: FILE, parent_id: "ai" },
        RosterAgent { id: "secrets", handler_module: FILE, parent_id: "ai" },
    ],
    run: |ctx| Box::pin(main(ctx)),
};

async fn main(ctx: Ctx) -> Result<Outcome> {
    let env = Env::of(&ctx)?;
    let bk = backend(None)?;
    plan::play(&env, &bk, &PlanOpts::from_env()?).await
}
