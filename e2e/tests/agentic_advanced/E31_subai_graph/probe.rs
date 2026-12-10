//! agentic_advanced/subai_graph (E31) — SUBAI + GRAPH SHAPE: the sub-agent task of E30 with
//! the state-graph decomposition ask, the `brain` consultation and the key line the builder
//! hands `hour_ai`. The fixture, readings, clock tick, unattended window, idle policy and
//! `score` all come from `fantastic_e2e::agentic::subai` — shared, not copied.
//!
//! Why whole product: a real model wires inference, compute, memory and a clock in one live kernel, and the score reads each of the four from the running system.
//!
//! A pass means one system spanning compute (exec_bridge), inference (the AI agent, by id),
//! memory (the store) and time (the clock) — all wired by the model. A fail is only
//! interesting WHICH of those it dropped.

use fantastic_e2e::agentic::common::Env;
use fantastic_e2e::agentic::subai::{self, Opts};
use fantastic_e2e::ai::backends::backend;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;

pub const PROBE: Probe = Probe { id: "subai_graph", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

async fn main(ctx: Ctx) -> Result<Outcome> {
    let env = Env::of(&ctx)?;
    // `brain` rides the SAME backend as the builder: the plug the run's connection env wires,
    // never a hardcoded default that would reach for a server nobody wired
    let bk = backend(None)?;
    let blockers = bk.blockers();
    if !blockers.is_empty() {
        for b in &blockers {
            println!("  {b}");
        }
        return Ok(Outcome::Fail("backend not named".into()));
    }
    // SAME fixture and SAME interpreter as E30 — only the ask differs
    let mut opts = Opts::from_env(subai::task() + &subai::graph_extra(), "COMBINED — state graph + child workers + clock + an AI agent")?;
    opts.wire_builder = Some(subai::key_wiring);
    opts.handed = Some(subai::key_line());
    let played = subai::play(&env, &bk, None, &opts).await?;
    println!("\n  COMBINED  ->  {}", if played.ok { "PASS" } else { "FAIL" });
    println!(
        "  A pass means one system spanning compute (exec_bridge), inference\n  (the AI agent, by id), memory (the store) and time (the clock) — all wired by\n  the model. A fail is only interesting WHICH of those it dropped."
    );
    Ok(Outcome::of(played.ok, played.note))
}
