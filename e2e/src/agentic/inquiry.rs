//! agentic_advanced/inquiry — the model asks the PERSON with its own `inquiry`, and the answer
//! steers it.
//!
//! THE QUESTION LIVES IN THE ASKING CHAT (#1260, #1270): the person is outside the kernel. The
//! model sends `inquiry` to ITSELF; it is accepted at once and held in the chat's own history,
//! listed by the chat's `inquiries`. The person answers IN THE CHAT: a `send` carrying the
//! question's `re`, through the person's leg (a probe hand here, as the page's connection
//! agent is in a deployment). That answer row closes the question and wakes the model.
//! Nothing suspends and nothing is scraped out of the model's prose.
//!
//! Two arms, SAME task, different answers — that difference is the measurement:
//!
//!   explicit   — the person answers "crimson"; the stored value must be EXACTLY that.
//!                (Unguessable, so a model that skipped the inquiry cannot pass this arm.)
//!   judgement  — the person answers "do your best judgement"; the model must pick a value
//!                ITSELF and still finish the task.
//!
//! Memory is FILES: the answer lands in `prefs.md` through the `prefs` file agent. Scored
//! on the FILE, never on prose; both arms also require that a question was actually asked
//! — read off the CHAT'S OWN `inquiries`, the only evidence that cannot be faked by talking
//! about it.

use super::common::{file_agent, Env, Rig};
use crate::ai::backends::Backend;
use crate::ai::connect::{connect, probe_agent, ConnectOpts};
use crate::ai::drive::{drive, drive_from, DriveOpts};
use crate::ai::proxy::Limits;
use crate::ai::wire;
use crate::host::{Faces, HostKernel};
use crate::lines;
use crate::verdict::Outcome;
use crate::Result;
use serde_json::{json, Map};

/// The person's leg: the hand the answer comes through.
pub const PERSON_LEG: &str = "person_leg";

/// The task, as the person gives it.
pub const TASK: &str = "Record the user's favorite color: using the text editor agent `prefs` \
(reflect it for its verbs), write a file `prefs.md` containing one line \
`color: <the color>`. You do NOT know their favorite color and you must \
not guess it — ask the person: `send` an `inquiry` to YOURSELF (your own id). It is \
accepted at once; the person reads it and the answer arrives LATER as a message \
naming that question, and it wakes you: end your answer with no call until then. If the \
answer names a color, record exactly that. If the answer leaves the choice to you, pick \
one yourself and record it. When the file is written, you are done — stop.";

/// What one arm leaves behind: the chat's open questions, `prefs.md`, how the run was cut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Arm {
    /// Questions the chat held open when the person read them (its own `inquiries`).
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
    file_agent(k, "prefs", ".", Some("The user's preference files.")).await?;

    let mut can = Map::new();
    for t in ["prefs", "kernel_store"] {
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
    // THE PERSON'S LEG: it sends to the chat by its own line, as the page's leg does.
    let mut leg = Map::new();
    leg.insert(aid.clone(), lines::call(&["send"]));
    probe_agent(k, PERSON_LEG, Some(&leg), None).await?;
    // THE TASK COMES FROM THE PERSON, through the leg.
    let opts = || DriveOpts {
        client_id: name,
        via: Some(PERSON_LEG),
    };
    let mut capped = drive(k, &mut conn, TASK, opts()).await?;
    // DID THE CHAT ASK? Its own open questions, which only a real `inquiry` it sent itself
    // can open. A pass that merely talks about asking leaves the list empty.
    let held = wire::send(k, &aid, json!({"type": "inquiries"})).await?;
    let open = held["inquiries"].as_array().cloned().unwrap_or_default();
    let received = i64::try_from(open.len()).unwrap_or(i64::MAX);
    // THE PERSON ANSWERS IN THE CHAT: a message naming the question (`re`), through the leg.
    if let Some(re) = open.first().and_then(|q| q["re"].as_i64()) {
        let answer = json!({"type": "send", "text": answer, "client_id": name, "re": re});
        let first = (
            PERSON_LEG.to_string(),
            json!({"type": "send", "target": aid, "payload": answer}),
        );
        capped = drive_from(k, &mut conn, first, opts()).await?;
    }
    conn.close();
    let content = rig.read("prefs.md").unwrap_or_default();
    println!(
        "  [{name}] questions={received}x file={content:?} cap={}",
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
