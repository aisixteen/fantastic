//! LIVE TEST — SELF-MANAGED GROUPS (#174): ONE master AI finishes a queue of Exercism python
//! tasks by running up to `MAX_GROUPS` worker groups at once, from its prompt alone. The
//! run, its scoring and its reporting live in [`fantastic_e2e::agentic::self_managed`]
//! (`harness/agentic_new_tool` plays the module against a scripted master); the pure half,
//! the prompt, the queue and the ledger, in [`fantastic_e2e::agentic::groups`].
//!
//! Why whole product: a real master model runs worker groups against Exercism tasks through the product's agents and the work is scored on the files they leave.
//!
//! `MAX_GROUPS`, `EXERCISES` and `MASTER_INPUT_CHARS_MAX` are the operator's to name and
//! never defaulted. Without a ready plug, without the polyglot clone or without `MAX_GROUPS`
//! the probe is a SKIP, never a FAIL.

use fantastic_e2e::agentic::common::Env;
use fantastic_e2e::agentic::groups;
use fantastic_e2e::agentic::self_managed::{self, Required};
use fantastic_e2e::ai::backends::backend;
use fantastic_e2e::probe::{knob, require_env, Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;

pub const PROBE: Probe = Probe { id: "self_managed_groups", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

fn required_int<T: std::str::FromStr>(var: &str) -> Result<T> {
    let v = require_env(var).map_err(|e| format!("{e} (e.g. {var}=1, then {var}=3)"))?;
    v.trim().parse::<T>().map_err(|_| format!("{var}={v:?} is not a number").into())
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    if let Err(why) = fantastic_e2e::fetch::ensure(&ctx.repo, &fantastic_e2e::fetch::POLYGLOT) {
        return Ok(Outcome::Skip(why));
    }
    let bk = match backend(None) {
        Ok(b) => b,
        Err(e) => return Ok(Outcome::Skip(format!("no model plug: {}", e.to_string().lines().next().unwrap_or("")))),
    };
    if let Some(why) = self_managed::skip_reason(&bk, &groups::practice()) {
        return Ok(Outcome::Skip(why));
    }
    if knob("MAX_GROUPS").is_none() {
        return Ok(Outcome::Skip("MAX_GROUPS is unset: the operator names it (e.g. MAX_GROUPS=1, then MAX_GROUPS=3)".into()));
    }
    let max_groups = required_int::<u64>("MAX_GROUPS")?;
    let exercises: Vec<String> = require_env("EXERCISES")
        .map_err(|e| format!("{e}: a comma list of polyglot python exercises (test.yaml names one)"))?
        .split(',')
        .map(|e| e.trim().to_string())
        .filter(|e| !e.is_empty())
        .collect();
    if exercises.is_empty() {
        return Err("EXERCISES is unset: a comma list of polyglot python exercises (test.yaml names one).".into());
    }
    let master_input_chars_max = required_int::<usize>("MASTER_INPUT_CHARS_MAX")?;
    let env = Env::of(&ctx)?;
    self_managed::run(&env, &bk, Required { max_groups, exercises, master_input_chars_max }).await
}
