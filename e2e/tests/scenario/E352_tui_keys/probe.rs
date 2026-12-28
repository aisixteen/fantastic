//! scenario/E352_tui_keys — the terminal UI's keys, a view of an agent's own, an answer drawn as it is written. NO MODEL: a scripted keyboard, and a scripted vLLM server for the chat.
//!
//! Why whole product: the keys, the panels, the agents' reads and the chat's stream meet only in the shell on a real PTY.
//!
//! Every call or key and every expected frame is in `scenario.yaml` beside this
//! file; `fantastic_e2e::tui` plays it.

use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;

pub const PROBE: Probe = Probe {
    id: "E352_tui_keys",
    endpoints: &[],
    roster: &[],
    run: |ctx| Box::pin(main(ctx)),
};

async fn main(ctx: Ctx) -> Result<Outcome> {
    fantastic_e2e::tui::run_scenario(&ctx).await
}
