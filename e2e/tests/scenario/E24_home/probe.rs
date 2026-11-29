//! E24 home — the home kernel, in-process in its test host, managing real `fantastic canvas`
//! processes. No model, no browser.
//!
//! The Rust twin of the Python `runners/home.py` run (#779 wave 5a). `scenario.yaml` still
//! runs the Python runner until the canvas phase validates this one; run it by hand with
//! `fantastic-e2e probe e2e/tests/scenario/E24_home`.

use fantastic_e2e::probe::Probe;

pub const PROBE: Probe = Probe {
    id: "home",
    endpoints: &[],
    roster: &[],
    run: |ctx| Box::pin(async move { fantastic_e2e::browser::home::run_scenario(&ctx.dir.join("scenario.yaml"), "E24").await }),
};
