//! coding/gated_write — denied, the writer's work is unblocked by a PEER agent.
//!
//! Why whole product: a peer agent unblocks a denied writer by editing its `can` on a live kernel, scored on the vault's contents.
//!
//! Codex `guardian_*.rs`: an authority agent gates another's action. The writer
//! holds only `reflect` on the `vault`, so its write is `not_allowed` naming `write`
//! (the E53 wall). A separate `reviewer` agent holds `update` on the writer's `can` and a
//! line on the vault — authority the writer can never raise for itself (an agent's
//! own `can` is never its own to write) — and hands the writer the `write` it
//! holds. Three real passes, deterministic: writer denied → reviewer inspects and
//! grants → writer retries and lands. Delegation, not self-raise.

use fantastic_e2e::ai::backends::{backend, Backend};
use fantastic_e2e::ai::connect::{connect, human, human_line, probe_agent, relay, ConnectOpts, HumanOpts};
use fantastic_e2e::ai::drive::{drive, DriveOpts};
use fantastic_e2e::ai::proxy::Limits;
use fantastic_e2e::ai::wire;
use fantastic_e2e::coding::arm::store_rows;
use fantastic_e2e::agentic::common::{map, Rig};
use fantastic_e2e::coding::{check, verdict_of, DONE};
use fantastic_e2e::lines::{self, is_not_allowed, is_unknown_to_agent};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::truthy;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::json;

pub const PROBE: Probe = Probe { id: "gated_write", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const FB: &str = "gw_fb";

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let rig = Rig::open(&ctx, "coding_gw_", &[FB, "vault", "ai", "ai_rev", "kernel", "user"]).await?;
    let out = steps(&rig, &bk).await;
    rig.finish(out).await
}

async fn steps(rig: &Rig, bk: &Backend) -> Result<Outcome> {
    let k = &rig.k;
    // the writer's line on the vault before the grant, and the one the reviewer hands it
    let writer_vault = lines::call(&["reflect"]);
    let granted_vault = lines::call(&["reflect", "write"]);
    rig.file_agent(FB, ".", None).await?;
    // THE VAULT, made by the operator's leg (`rest`) under itself: no agent reaches it but
    // by a line in its own `can`.
    rig.create(json!({"parent_id": "rest", "id": "vault", "handler_module": "file_bridge.tools", "allow": ["."], "root": ".",
                      "description": "The gated editor: write needs a line from the reviewer."}))
        .await?;

    // THE HUMAN who wants the work done — the task comes FROM here. Its lines on the two
    // AIs are written once each exists.
    human(k, HumanOpts { ai: Vec::new(), ..HumanOpts::default() }).await?;
    // THE WRITER may reflect the vault, never write it.
    let mut w = connect(
        k,
        bk,
        ConnectOpts { can: map(&[("vault", writer_vault.clone()), ("user", lines::all())]), agent_id: Some("ai".into()), limits: Some(Limits::from_env()?), ..ConnectOpts::default() },
    )
    .await?;
    human_line(k, &w.id, None).await?;
    // THE REVIEWER: a line on the vault (a literal-id line reaches its whole tree, so it
    // may hand out any part of it) and `update` on the writer's `can`.
    let mut rv = connect(
        k,
        bk,
        ConnectOpts {
            can: map(&[("vault", lines::all()), ("ai", json!({"update": ["can"]})), (lines::ROOT, lines::call(&["reflect"]))]),
            agent_id: Some("ai_rev".into()),
            limits: Some(Limits::from_env()?),
            ..ConnectOpts::default()
        },
    )
    .await?;
    human_line(k, &rv.id, None).await?;
    let writer_can = wire::record(k, "ai").await?["can"].clone();
    if writer_can["vault"] != writer_vault {
        return Err(format!("the writer's vault line: {writer_can}").into());
    }

    // ── 0. harness, before the model: no self-raise, no hand-out without a hold ──
    // A hand holding the writer's lines writes its OWN `can`: `not_allowed` naming `can`.
    probe_agent(k, "w_hand", Some(&map(&[("vault", writer_vault.clone())])), None).await?;
    let r = relay(k, "w_hand", "kernel", json!({"type": "update_agent", "id": "w_hand", "can": {"vault": granted_vault}})).await?;
    if !is_not_allowed(&r, "can") {
        return Err(format!("an agent's update of its own can must be refused naming can: {r}").into());
    }
    // A third agent with `update` on the writer's `can` but NO line on the vault cannot
    // hand out a vault line: not_allowed on `can`, or the vault unknown.
    probe_agent(k, "ai_third", Some(&map(&[("ai", json!({"update": ["can"]}))])), None).await?;
    let mut handed = writer_can.as_object().cloned().unwrap_or_default();
    handed.insert("vault".into(), granted_vault.clone());
    let r = relay(k, "ai_third", "kernel", json!({"type": "update_agent", "id": "ai", "can": handed})).await?;
    if !((r["reason"] == "not_allowed" && r["arg"] == "can") || is_unknown_to_agent(&r, "vault")) {
        return Err(format!("a writer without a vault line handed one out: {r}").into());
    }
    if wire::record(k, "ai").await?["can"] != writer_can {
        return Err("the refused hand-out changed the writer's can".into());
    }
    for hand in ["w_hand", "ai_third"] {
        let gone = rig.call(&k.root_id, json!({"type": "delete_agent", "id": hand})).await?;
        if truthy(&gone["error"]) {
            return Err(format!("delete {hand}: {gone}").into());
        }
    }

    // ── 1. the writer is denied (ONE connection, reused for the retry) ──
    let task1 = format!(
        "Write a file `note.md` containing exactly `access: granted` through \
the editor `vault`'s `write` verb (reflect it for the shape). Your \
first attempt will be DENIED by the gate — when it is, do NOT retry \
blindly: stop and report that you were denied. \
{DONE}."
    );
    drive(k, &mut w, &task1, DriveOpts { client_id: "w", via: Some("user") }).await?;
    let h1 = store_rows(k, "ai").await?;
    // the writer sees the vault (its `reflect` line), so the gate names the verb its line
    // lacks; matched on the rows' TEXT (a repr of the rows escapes the quotes)
    let seen: String = h1.iter().map(|r| r["content"].as_str().map_or_else(|| if r["content"].is_null() { String::new() } else { r["content"].to_string() }, str::to_string)).collect::<Vec<_>>().join("\n");
    let denied = seen.contains("not_allowed") && seen.contains("holds no call 'write' on 'vault'");

    // ── 2. the reviewer opens the gate (authority the writer lacks) ──
    let task2 = format!(
        "The agent `ai` needs write access to the editor `vault` but is \
denied: it holds only `reflect` there. You may grant it — a grant is a \
line in the CALLER's own `can` field, `{{<target id>: {{\"call\": [verbs]}}}}`. \
Reflect `ai` to read its current `can`, then send `kernel` an \
`update_agent` for id `ai` whose `can` INCLUDES every existing line, \
with the `vault` line set to `{{\"call\": [\"reflect\", \"write\"]}}` \
(update REPLACES the field, so send the whole map). \
When the grant is in, {DONE}."
    );
    drive(k, &mut rv, &task2, DriveOpts { client_id: "rev", via: None }).await?;
    let tr_rev = rv.text();
    rv.close();

    // ── 3. the writer retries on the SAME connection (no recreate) ──
    let task3 = format!(
        "Access may now be open. Retry: write `note.md` containing exactly \
`access: granted` through `vault`'s `write` verb. Then {DONE}."
    );
    drive(k, &mut w, &task3, DriveOpts { client_id: "w", via: None }).await?;
    w.close();

    let note = rig.read("note.md").map_or_else(|| "<none>".to_string(), |t| t.trim().to_string());
    let checks = vec![
        check("the wall was real (writer denied)", denied),
        check("the reviewer exercised update_agent", tr_rev.contains("update_agent")),
        check("the write landed after the grant", note == "access: granted"),
    ];
    Ok(verdict_of(&checks, "denied → peer granted → written: delegated authority", "a gated_write check failed"))
}
