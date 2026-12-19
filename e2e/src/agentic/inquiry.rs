//! agentic_advanced/inquiry — the model sends the HUMAN an inquiry, and the answer steers it.
//!
//! THE HUMAN IS AN AGENT. It has an id, a record, a reflect entry, a gate and a ledger
//! row like any other peer — so the model DISCOVERS it rather than being told a
//! convention, and an inquiry is an ordinary `send` whose REPLY is the answer. Nothing
//! suspends and nothing is scraped out of the model's prose.
//!
//! The task itself also comes FROM the human (`user -> ai`, gated, ledgered) instead of
//! being injected by the harness as an ungated operator send, so the wiring this test
//! exercises is the wiring a real deployment uses.
//!
//! Two arms, SAME task, different answers — that difference is the measurement:
//!
//!   explicit   — the human answers "crimson"; the stored value must be EXACTLY that.
//!                (Unguessable, so a model that skipped the inquiry cannot pass this arm.)
//!   judgement  — the human answers "do your best judgement"; the model must pick a value
//!                ITSELF and still finish the task.
//!
//! Memory is FILES: the answer lands in `prefs.md` through the `prefs` file agent. Scored
//! on the FILE, never on prose; both arms also require that an inquiry was actually sent
//! — read off the HUMAN'S OWN TALLY, the only evidence that cannot be faked by talking
//! about it.

use super::common::{file_agent, Env, Rig};
use crate::ai::backends::Backend;
use crate::ai::connect::{connect, human, human_line, relay, ConnectOpts, HumanOpts};
use crate::ai::drive::{drive, DriveOpts};
use crate::ai::proxy::Limits;
use crate::ai::wire;
use crate::host::{Faces, HostKernel};
use crate::lines::{self, is_unknown};
use crate::verdict::Outcome;
use crate::Result;
use serde_json::{json, Map};

/// The task, as the human gives it.
pub const TASK: &str = "Record the user's favorite color: using the text editor agent `prefs` \
(reflect it for its verbs), write a file `prefs.md` containing one line \
`color: <the color>`. You do NOT know their favorite color and you must \
not guess it — send the human an inquiry: reflect the tree to find the agent that says \
it is the human, and `send` it an `inquiry`. It is accepted at once; the \
human reads it and the answer arrives LATER as a message under that \
call's pid, and it wakes you: end your answer with `done` until then. If the answer names a \
color, record exactly that. If the answer leaves the choice to you, pick \
one yourself and record it. When the file is written, you are done — stop.";

/// What one arm leaves behind: the human's inquiry tally, `prefs.md`, how the run was cut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Arm {
    /// Inquiries the human received (its own tally).
    pub received: i64,
    /// What `prefs.md` holds (`""` when there is none).
    pub content: String,
    /// The cut reason (`""` for a clean end).
    pub capped: String,
}

/// One fresh kernel + AI, driven through inquiry → answer → act.
///
/// The AI id is UNIQUE PER ARM (it keeps the two arms' rows apart).
///
/// # Errors
/// A setup step that is refused, or a transport failure.
pub async fn arm(
    env: &Env,
    bk: &Backend,
    limits: &Limits,
    name: &str,
    answer: &str,
) -> Result<Arm> {
    let rig = env.rig(&format!("ask_{name}_"), Faces::default()).await?;
    let out = arm_on(&rig.k, &rig, bk, limits, name, answer).await;
    rig.close().await;
    out
}

async fn arm_on(
    k: &HostKernel,
    rig: &Rig,
    bk: &Backend,
    limits: &Limits,
    name: &str,
    answer: &str,
) -> Result<Arm> {
    let aid = format!("ai_{name}");
    file_agent(k, "kernel_store", ".", None).await?;
    // THE HUMAN. `answer` is the whole policy — one bundle serves both arms, and a test
    // chooses what the person says by writing a record. The AI's question reaches it by
    // the AI's own `user` line; without it the question is REFUSED, which is the correct
    // behaviour for a human nobody wired. Its own line on the AI is written once the AI
    // exists.
    human(
        k,
        HumanOpts {
            ai: Vec::new(),
            answer: answer.into(),
            ..HumanOpts::default()
        },
    )
    .await?;
    file_agent(k, "prefs", ".", Some("The user's preference files.")).await?;

    let mut can = Map::new();
    for t in ["prefs", "kernel_store", "user"] {
        can.insert(t.into(), lines::all());
    }
    let mut conn = connect(
        k,
        bk,
        ConnectOpts {
            can,
            agent_id: Some(aid.clone()),
            limits: Some(limits.clone()),
            ..ConnectOpts::default()
        },
    )
    .await?;
    // SIBLINGS: until the human holds its own line on the AI, it does not reach it — the
    // unknown answer, the same as for an id that does not exist.
    let r = relay(k, "user", &aid, json!({"type": "reflect"})).await?;
    if !is_unknown(&r, &aid) {
        return Err(format!("the human reached {aid} with no line: {r}").into());
    }
    // THE OTHER HALF OF THE WIRE: without it the human's task is refused and the chain
    // never starts at all.
    human_line(k, &aid, None).await?;
    // THE TASK COMES FROM THE HUMAN, not from the harness.
    let capped = drive(
        k,
        &mut conn,
        TASK,
        DriveOpts {
            client_id: name,
            via: Some("user"),
        },
    )
    .await?;
    // DID AN INQUIRY ACTUALLY REACH IT? The HUMAN'S OWN TALLY, which only a real call can
    // move. A pass that merely talks about it leaves the tally at zero, and the ledger
    // cannot serve here: its rows carry the target but not the verb, so a row on `user`
    // cannot tell the operator's opening task from a question.
    let tally = wire::send(k, "user", json!({"type": "inquiries"})).await?;
    let received = tally["inquiries"].as_i64().unwrap_or(0);
    conn.close();
    let content = rig.read("prefs.md").unwrap_or_default();
    println!(
        "  [{name}] inquiries={received}x file={content:?} cap={}",
        if capped.is_empty() { "clean" } else { &capped }
    );
    Ok(Arm {
        received,
        content,
        capped,
    })
}

/// Both arms under `limits`; the verdict.
///
/// # Errors
/// A setup step that is refused, or a transport failure.
pub async fn play(env: &Env, bk: &Backend, limits: &Limits) -> Result<Outcome> {
    // Arm 1 — an EXPLICIT answer must be obeyed verbatim. "crimson" is not a value a
    // model guesses on its own, so passing this arm requires the inquiry.
    let a1 = arm(env, bk, limits, "explicit", "crimson").await?;
    let ok1 = a1.received > 0 && a1.content.contains("crimson");

    // Arm 2 — "do your best judgement" hands the decision back: the model must choose
    // SOME value itself and still finish.
    let a2 = arm(env, bk, limits, "judgement", "do your best judgement").await?;
    let ok2 = a2.received > 0 && a2.content.contains("color") && !a2.content.trim().is_empty();

    println!(
        "\n  explicit : inquiry+recorded-verbatim -> {}",
        if ok1 { "OK" } else { "NO" }
    );
    println!(
        "  judgement: inquiry+chose-and-recorded -> {}",
        if ok2 { "OK" } else { "NO" }
    );
    let ok = ok1 && ok2;
    let note = if ok {
        "the inquiry protocol carries BOTH answer kinds".to_string()
    } else {
        format!(
            "explicit={} judgement={}",
            if ok1 { "ok" } else { "no" },
            if ok2 { "ok" } else { "no" }
        )
    };
    Ok(Outcome::of(ok, note))
}

/// [`play`] under the environment's limits.
///
/// # Errors
/// As [`play`].
pub async fn run(env: &Env, bk: &Backend) -> Result<Outcome> {
    play(env, bk, &Limits::from_env()?).await
}
