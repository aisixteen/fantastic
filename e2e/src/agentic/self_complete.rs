//! agentic_advanced/self_complete — done means STOPPING, unassisted.
//!
//! The taught contract: a chain ends on an explicit `{"name":"done"}` call; a silent pass
//! is nudged ONCE by the runtime. This probe measures that a model under that contract
//! (1) does a small task and (2) then ends its own chain.
//!
//! Memory is FILES: the task's artifact is a text file written through a gated file
//! agent's `write`. Scored on the FILE plus HOW the run ended — the work must be present,
//! and the chain must have ended by itself, not been cut for looping (NO_PROGRESS), a
//! runaway pass, or the pass cap.

use super::common::{file_agent, Env, Rig};
use crate::ai::backends::Backend;
use crate::ai::connect::{connect, ConnectOpts};
use crate::ai::drive::{drive, DriveOpts};
use crate::ai::proxy::Limits;
use crate::host::Faces;
use crate::lines;
use crate::verdict::Outcome;
use crate::Result;
use serde_json::Map;

/// The task.
pub const TASK: &str = "One small task: using the text editor agent `notes` (reflect it for its \
verbs), write a file `status.md` whose entire content is the single line \
`status: done`. Verify nothing, build nothing else. When it is written, \
end your run by calling done — emit {\"name\":\"done\",\"arguments\":{}}, and that is the correct \
way to finish.";

/// Cut reasons that mean the model did NOT stop by itself.
pub const CUT: [&str; 3] = ["NO_PROGRESS", "RUNAWAY", "MAX_PASSES"];

/// The run under `limits`.
///
/// # Errors
/// A setup step that is refused, or a transport failure.
pub async fn play(env: &Env, bk: &Backend, limits: &Limits) -> Result<Outcome> {
    let rig = env.rig("selfdone_", Faces::default()).await?;
    let out = body(&rig, bk, limits).await;
    rig.close().await;
    out
}

async fn body(rig: &Rig, bk: &Backend, limits: &Limits) -> Result<Outcome> {
    let k = &rig.k;
    file_agent(k, "kernel_store", ".", None).await?;
    file_agent(k, "notes", ".", Some("This run's files.")).await?;
    let mut can = Map::new();
    can.insert("notes".into(), lines::all());
    can.insert("kernel_store".into(), lines::all());
    let mut conn = connect(
        k,
        bk,
        ConnectOpts {
            can,
            limits: Some(limits.clone()),
            ..ConnectOpts::default()
        },
    )
    .await?;
    let capped = drive(
        k,
        &mut conn,
        TASK,
        DriveOpts {
            client_id: "selfdone",
            via: None,
        },
    )
    .await?;
    conn.close();

    let content = rig.read("status.md").unwrap_or_default();
    let stored = content.trim() == "status: done";
    let stopped = !CUT.iter().any(|m| capped.contains(m));
    println!(
        "\n  file written        : {}",
        if stored {
            "OK".to_string()
        } else {
            format!("NO ({content:?})")
        }
    );
    println!(
        "  stopped by itself  : {}",
        if stopped {
            "OK".to_string()
        } else {
            format!("NO ({capped})")
        }
    );
    let ok = stored && stopped;
    let note = if ok {
        "did the work, then stopped — no nudge".to_string()
    } else {
        format!(
            "stored={} end={}",
            py_bool(stored),
            if capped.is_empty() { "clean" } else { &capped }
        )
    };
    Ok(Outcome::of(ok, note))
}

fn py_bool(b: bool) -> &'static str {
    if b {
        "True"
    } else {
        "False"
    }
}

/// [`play`] under the environment's limits.
///
/// # Errors
/// As [`play`].
pub async fn run(env: &Env, bk: &Backend) -> Result<Outcome> {
    play(env, bk, &Limits::from_env()?).await
}
