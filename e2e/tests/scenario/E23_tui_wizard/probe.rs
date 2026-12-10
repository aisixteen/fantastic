//! scenario/E23_tui_wizard — the terminal's two-page AI set-up wizard makes an agent, saves its set-up and key, makes more from it. NO MODEL called.
//!
//! Why whole product: the terminal wizard is driven by keys in a real PTY, and the agent it makes, its saved set-up and its key are read from the state folder.
//!
//! Every call or key and every expected frame is in `scenario.yaml` beside this
//! file; `fantastic_e2e::tui` plays it.

use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;

pub const PROBE: Probe = Probe { id: "E23_tui_wizard", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

async fn main(ctx: Ctx) -> Result<Outcome> {
    fantastic_e2e::tui::run_scenario(&ctx).await
}
