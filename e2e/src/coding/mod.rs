//! THE CODING GROUP'S HARNESS (#779 wave 3c) — what `tests/coding/` shares.
//!
//! * [`rig`] — a spawned kernel in a throwaway dir (the Python `open_kernel`), the
//!   one-task run through the human, restart on the same dir;
//! * [`arm`] — the two-arm fact-survival harness (`helpers/facts_arm.py`): same
//!   fixture, same task, same window, same model, `context_strategy` the only variable;
//! * [`plant`] — a conversation written from above into an agent's memory store
//!   (`helpers/memory.py:plant`), the placeholder-id remap, the fit of a planted past
//!   against the fold trigger;
//! * [`measure`] — the numbers the fit needs, read off a real kernel and a scripted
//!   model, and the view arithmetic (anchors, render) the harness copies from the
//!   product (it never links it);
//!
//! The exercises the models work on (sources, pytest files, the worker scripts) are
//! embedded in their probes byte for byte: the exec bridge runs `python -m pytest`
//! on the rig and that stays.
//!
//! EVERYTHING IS ASYNC (#795): a send is acked and the chain is the AI's passes; every
//! wait here ends on an event or a deadline.

pub mod arm;
pub mod measure;
pub mod plant;

/// How the tasks end: the model closes its run with `done`.
pub const DONE: &str = "end your run by calling done — emit <call>{\"name\":\"done\",\"arguments\":{}}</call>";

pub use crate::agentic::common::{Rig, Solo};

/// Print each check as `  [ok] name` / `  [XX] name` and the verdict they make: the
/// ok note when every one holds, the fail note otherwise.
#[must_use]
pub fn verdict_of(checks: &[(String, bool)], ok_note: &str, fail_note: &str) -> crate::verdict::Outcome {
    for (name, ok) in checks {
        println!("  [{}] {name}", if *ok { "ok" } else { "XX" });
    }
    let allok = checks.iter().all(|(_, ok)| *ok);
    crate::verdict::Outcome::of(allok, if allok { ok_note } else { fail_note })
}

/// `(name, ok)` from a name and a condition.
#[must_use]
pub fn check(name: impl Into<String>, ok: bool) -> (String, bool) {
    (name.into(), ok)
}
