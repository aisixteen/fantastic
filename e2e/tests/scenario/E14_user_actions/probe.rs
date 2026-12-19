//! scenario/user_actions — played by the shared scenario runner ([`fantastic_e2e::ai::scenario`]).
//!
//! Why whole product: the scenario runner boots the packaged kernel, builds the roster and scores the kernel's own state after a real model acts as the user.
//!
//! The task, the roster, the grants and what must become true are `scenario.yaml`, beside
//! this file; the runner boots the packaged kernel, builds the roster, wires the AI and
//! scores the scenario's own falsifiable state — never the model's prose. A MODEL runs:
//! the plug `BACKEND` names (no model, endpoint or key is named here).

use fantastic_e2e::ai::scenario;
use fantastic_e2e::probe::Probe;

/// The scenario runner on this dir's `scenario.yaml`.
pub const PROBE: Probe = Probe { id: "user_actions", endpoints: &[], roster: &[], run: |ctx| Box::pin(scenario::run(ctx)) };
