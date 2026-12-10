//! agentic/build — plan, BUILD a program, and have it actually run (the logic and the
//! scoring are [`fantastic_e2e::agentic::build`], shared with E32). A MODEL runs: the plug
//! `BACKEND` names (no model, endpoint or key is named here).
//!
//! Why whole product: a real model builds a program and has it run on a live kernel; the score is the program's real output.

use fantastic_e2e::agentic::build::{self, BuildOpts};
use fantastic_e2e::agentic::common::Env;
use fantastic_e2e::ai::backends::backend;
use fantastic_e2e::probe::{Ctx, Probe, RosterAgent};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;

const FILE: &str = "file_bridge.tools";

pub const PROBE: Probe = Probe {
    id: "build",
    endpoints: &[],
    roster: &[
        RosterAgent { id: "kernel_store", handler_module: FILE, parent_id: "rest" },
        RosterAgent { id: "readings", handler_module: FILE, parent_id: "rest" },
        RosterAgent { id: "user", handler_module: "user_probe.tools", parent_id: "rest" },
        RosterAgent { id: "totals", handler_module: FILE, parent_id: "rest" },
        RosterAgent { id: "runner", handler_module: "exec_bridge.tools", parent_id: "rest" },
        RosterAgent { id: "ai", handler_module: "ai_chat.tools", parent_id: "rest" },
    ],
    run: |ctx| Box::pin(main(ctx)),
};

async fn main(ctx: Ctx) -> Result<Outcome> {
    let env = Env::of(&ctx)?;
    let bk = backend(None)?;
    build::play(&env, &bk, &BuildOpts::from_env()?).await
}
