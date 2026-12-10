//! scenario/E16_tui — the shell's init on launch, blueprint and rehydration, keyboard-driven. NO MODEL: a scripted keyboard in the shell's own PTY rig.
//!
//! Why whole product: the shell is driven by keystrokes in a real PTY and frames are read as drawn; a terminal program is not reachable from a crate unit.
//!
//! Every call or key and every expected frame is in `scenario.yaml` beside this
//! file; `fantastic_e2e::tui` plays it.

use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;

pub const PROBE: Probe = Probe { id: "E16_tui", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

async fn main(ctx: Ctx) -> Result<Outcome> {
    fantastic_e2e::tui::run_scenario(&ctx).await
}
