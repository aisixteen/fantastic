//! agentic_advanced/new_tool_twin — an AI writes a NEW agent and uses it as a tool. NO MODEL.
//!
//! The free twin of `new_tool` (E160): a local OpenAI-compatible mock plays the model from
//! a fixed script, and the kernel's own `ai_chat.tools` chat, completing through a
//! `vllm_backend` provider, runs the chain on the PACKAGED rust host, every test call
//! through `web_rest`. The script is the call sequence a model has to find on its own in
//! E160, one answer per request:
//!
//!   1. three `write`s to the `bundles` file agent (rooted at `.fantastic/bundles/`):
//!      `sha_tool/bundle.yaml` (`base: py_agent`, one verb `sha256` in the `{doc, schema}`
//!      form), `sha_tool/agent.py` (the program), and the reference helper
//!      `fantastic_agent.py` beside it;
//!   2. `kernel` `reload_bundle name=sha_tool` — the folder written after boot loads (the
//!      AI's line on the root names the root loader's verb);
//!   3. `kernel` `create_agent handler_module=sha_tool parent_id=ai id=sha`, with no line
//!      field: the AI's `create` line on itself names `sha_tool`, and the new agent is in
//!      its tree, reached by position;
//!   4. `kernel` `update_agent id=ai` — the AI widening its OWN `can` with a line on
//!      `sha`: refused, `not_allowed` naming `can` (an agent never writes its own `can`);
//!   5. `sha` `reflect part=schema` (#719);
//!   6. `sha` `sha256 text=<token>` — the new verb, called;
//!   7. the answer, carrying the digest, and `done`.
//!
//! CHECKS — each request carries the reply its answer asked for, and: the files landed
//! verbatim and the folder is listed as a py_agent bundle with no error; the agent record
//! exists; the self-widening is `not_allowed` naming `can` and the AI's `can` is unchanged;
//! the verb is declared (`reflect sha part=schema`) and the reflect reply the AI got
//! carries that schema; the verb's reply carries the SHA-256 the harness computes; the
//! AI's stored answer carries the digest; no request follows `done`; the lines are exact
//! (E160's `grant_faults`, which also flags a `*` planted on `sha` and a widened line on
//! the AI); E160's own `score` passes this run.

use fantastic_e2e::agentic::common::Env;
use fantastic_e2e::agentic::new_tool;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;

pub const PROBE: Probe = Probe { id: "new_tool_twin", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

async fn main(ctx: Ctx) -> Result<Outcome> {
    let env = Env::of(&ctx)?;
    new_tool::twin(&env).await
}
