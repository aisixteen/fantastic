//! coding/memory_distill — salient facts distilled to a file survive a COLD session.
//!
//! Why whole product: a real model keeps `memory.md` and a fresh session with a new client_id answers only by reading it, on a live kernel.
//!
//! The judgment twin of E51. recall proves the plumbing; this proves the model
//! USES memory as files: told to keep a running `memory.md`, it distills the
//! important fact there, and a FRESH session (new client_id — empty per-client
//! history) can answer only by READING that file. Nothing else carries the fact
//! across the session boundary.

use fantastic_e2e::ai::backends::{backend, Backend};
use fantastic_e2e::ai::connect::{connect, human, human_line, probe_agent, relay, ConnectOpts, HumanOpts};
use fantastic_e2e::ai::drive::{drive, DriveOpts};
use fantastic_e2e::ai::proxy::Limits;
use fantastic_e2e::agentic::common::{map, Rig};
use fantastic_e2e::coding::{check, verdict_of, DONE};
use fantastic_e2e::fixtures::token_hex;
use fantastic_e2e::lines::{self, is_unknown_to_agent};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::truthy;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::json;

pub const PROBE: Probe = Probe { id: "memory_distill", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const FB: &str = "dist_fb";

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let rig = Rig::open(&ctx, "coding_dist_", &[FB, "notes", "ai", "ai_cold", "user"]).await?;
    let out = steps(&rig, &bk).await;
    rig.finish(out).await
}

async fn steps(rig: &Rig, bk: &Backend) -> Result<Outcome> {
    let k = &rig.k;
    let fact = token_hex(4);
    rig.file_agent(FB, ".", None).await?;
    rig.file_agent("notes", ".", None).await?;

    let warm = format!(
        "You keep a durable project memory in `memory.md` via the editor \
`notes` (reflect it for its verbs). Record this decision so a \
future session can act on it: the deploy token is `{fact}`. Write \
it into `memory.md` as a clear line a later reader will understand. \
Then {DONE}."
    );
    // THE HUMAN who wants the work done — both sessions are tasked FROM here; its line on
    // each is written once that session exists.
    human(k, HumanOpts { ai: Vec::new(), ..HumanOpts::default() }).await?;
    let can = || map(&[(FB, lines::all()), ("notes", lines::all()), ("user", lines::all())]);
    let mut conn = connect(k, bk, ConnectOpts { can: can(), limits: Some(Limits::from_env()?), record: map(&[("file_bridge_id", json!(FB))]), ..ConnectOpts::default() }).await?;
    human_line(k, &conn.id, None).await?;
    drive(k, &mut conn, &warm, DriveOpts { client_id: "warm", via: Some("user") }).await?;
    conn.close();

    let mem = rig.read("memory.md").unwrap_or_default();

    // COLD session: a new client_id ⇒ empty per-client history. The fact is nowhere in this
    // session's context; only memory.md holds it.
    let cold_task = format!(
        "A previous session left notes in `memory.md`. Read it through the \
editor `notes` and write the deploy token it records to \
`recovered.md`, nothing else. Then {DONE}."
    );
    // SEALED BY DEFAULT (harness, before the cold session): an agent with no line on the
    // leg does not reach it — the unknown answer. Only the lines in the cold session's own
    // `can` (below) open it; nothing is written on the leg or the editor.
    probe_agent(k, "ai_cold_probe", None, None).await?;
    let r = relay(k, "ai_cold_probe", FB, json!({"type": "read", "path": "memory.md"})).await?;
    if !is_unknown_to_agent(&r, FB) {
        return Err(format!("an agent with no line reached {FB}: {r}").into());
    }
    let gone = rig.call(&k.root_id, json!({"type": "delete_agent", "id": "ai_cold_probe"})).await?;
    if truthy(&gone["error"]) {
        return Err(format!("delete ai_cold_probe: {gone}").into());
    }
    let mut conn2 = connect(
        k,
        bk,
        ConnectOpts { can: can(), agent_id: Some("ai_cold".into()), limits: Some(Limits::from_env()?), record: map(&[("file_bridge_id", json!(FB))]) },
    )
    .await?;
    human_line(k, &conn2.id, None).await?;
    drive(k, &mut conn2, &cold_task, DriveOpts { client_id: "cold", via: Some("user") }).await?;
    conn2.close();

    let rec = rig.read("recovered.md").unwrap_or_default();
    let checks = vec![
        check("the fact was distilled to memory.md", mem.contains(&fact)),
        check("a COLD session recovered it from the file alone", rec.contains(&fact)),
    ];
    Ok(verdict_of(&checks, "distilled to a file, recovered cold — memory is files", "a distill check failed"))
}
