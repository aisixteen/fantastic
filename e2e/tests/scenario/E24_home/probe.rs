//! E24 home — the home kernel, in-process in its test host, managing real `fantastic canvas`
//! processes. No model, no browser.

use fantastic_e2e::probe::Probe;

pub const PROBE: Probe = Probe {
    id: "home",
    endpoints: &[],
    roster: &[],
    run: |ctx| Box::pin(async move { fantastic_e2e::browser::home::run_scenario(&ctx.dir.join("scenario.yaml"), "E24").await }),
};
