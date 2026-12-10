//! scenario/E15_mcp — fantastic mcp, the stdio leg, scripted end to end. NO MODEL: a scripted MCP client (protocol 2025-11-25) against the product binary.
//!
//! Why whole product: the product binary's stdio MCP leg is driven by a scripted MCP client as a real process.
//!
//! Every call or key and every expected frame is in `scenario.yaml` beside this
//! file; `fantastic_e2e::mcp` plays it.

use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;

pub const PROBE: Probe = Probe { id: "E15_mcp", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

async fn main(ctx: Ctx) -> Result<Outcome> {
    fantastic_e2e::mcp::run_scenario(&ctx).await
}
