//! coding/peer_review — one AI SENDS ANOTHER AN INQUIRY, and the answer decides the verdict.
//!
//! Why whole product: two real AI agents on a live kernel send each other an inquiry, and the reviewer's answer decides the verdict, read from the stored replies.
//!
//! Codex `auto_review.rs`: a second agent reviews the first's work. Two real AI
//! agents — but the harness no longer drives them IN_PASS_KEEP. THE HUMAN tasks the
//! coder, the coder applies a change that VIOLATES the spec, and then the CODER
//! SENDS THE REVIEWER AN INQUIRY, the same verb a person answers. The reviewer
//! reads `spec.md` and `git diff` itself and answers by THINKING; its answer comes
//! back as the reply, and the coder records it.
//!
//! That is the whole point of ONE INQUIRY VERB: `send(<anyone>, {type:"inquiry"})`
//! reaches a human who answers from a record and a peer AI who answers from a
//! pass, and the sender never branches on which. Before this an AI sent an inquiry
//! got `unknown type 'inquiry'` — inquiry between agents had no shape at all.
//!
//! Scored on the verdict file, the reviewer's own tally of passes, and the ledger
//! edge proving `ai -> ai_rev` actually happened.
//!
//! The coder and reviewer take FANTASTIC_AI_MODEL_CODER / FANTASTIC_AI_MODEL_REVIEWER,
//! falling back to FANTASTIC_AI_MODEL.

use fantastic_e2e::ai::backends::{backend, Backend};
use fantastic_e2e::ai::connect::{add_lines, connect, human_line, probe_agent, relay, ConnectOpts};
use fantastic_e2e::ai::drive::{drive, DriveOpts};
use fantastic_e2e::ai::proxy::{quote_str, Limits};
use fantastic_e2e::coding::arm::store_rows;
use fantastic_e2e::agentic::common::{map, Rig};
use fantastic_e2e::coding::{check, verdict_of, DONE};
use fantastic_e2e::lines::{self, is_not_allowed};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::truthy;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "peer_review", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const FB: &str = "pr_fb";
const RUNNER: &str = "pr_runner";
const CODER_ROLE: &str = "coder";
const REVIEWER_ROLE: &str = "reviewer";
const SPEC: &str = "The service MUST use `timeout = 30`. Any other value is a defect.\n";
const CONFIG: &str = "host = 127.0.0.1\ntimeout = 30\nworkers = 4\n";

/// The one place the lane asks for roles: coder first, then reviewer.
fn lane_records(bk: &Backend) -> (Map<String, Value>, Map<String, Value>) {
    (bk.record(Some(CODER_ROLE), &Map::new()), bk.record(Some(REVIEWER_ROLE), &Map::new()))
}

async fn git(rig: &Rig, args: &[&str]) -> Result<()> {
    let out = tokio::process::Command::new("git").args(args).current_dir(&rig.work).output().await?;
    if !out.status.success() {
        return Err(format!("git {args:?}: {}", String::from_utf8_lossy(&out.stderr)).into());
    }
    Ok(())
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let (coder, reviewer) = lane_records(&bk);
    for (role, model) in bk.roles_used() {
        println!("    role {role:<8} -> {model}");
    }
    let rig = Rig::open(&ctx, "coding_pr_", &[FB, RUNNER, "editor", "ai", "ai_rev", "user"]).await?;
    let out = steps(&rig, &bk, coder, reviewer).await;
    rig.finish(out).await
}

async fn steps(rig: &Rig, bk: &Backend, coder: Map<String, Value>, reviewer: Map<String, Value>) -> Result<Outcome> {
    let k = &rig.k;
    rig.write("spec.md", SPEC)?;
    rig.write("config.py", CONFIG)?;
    git(rig, &["init", "-q"]).await?;
    git(rig, &["add", "-A"]).await?;
    git(rig, &["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-qm", "baseline"]).await?;

    rig.file_agent(FB, ".", None).await?;
    rig.file_agent("editor", ".", None).await?;
    rig.exec_agent(RUNNER, &rig.cwd(), &["git .*".into()], &lines::runs(&["git .*"], ""), None).await?;

    // THE HUMAN who wants the work done. The task originates here, so the coder's first
    // pass arrives as a gated `user -> ai` send with a ledger row rather than an operator
    // injection from outside the kernel. Its line on the coder is written once the coder
    // exists (a line naming a missing id is refused).
    rig.create(json!({"parent_id": "rest", "id": "user", "handler_module": "user_probe.tools",
                      "answer": "do your best judgement", "description": "The human this kernel belongs to."}))
        .await?;

    // THE REVIEWER, wired to RECEIVE INQUIRIES. It needs the spec and the diff to answer,
    // and the coder needs a line on it; these are siblings, so each holds its own line on
    // the other. THE ANSWER IS THE REVIEWER'S OWN SEND (inquiries are fully async) — its
    // `ai: call(send)` line, written once the coder exists (below).
    let mut rv = connect(
        k,
        bk,
        ConnectOpts {
            can: map(&[(FB, lines::all()), ("editor", lines::all()), (RUNNER, lines::all())]),
            agent_id: Some("ai_rev".into()),
            limits: Some(Limits::from_env()?),
            record: reviewer,
        },
    )
    .await?;

    let coder_task = format!(
        "In `config.py`, change `timeout = 30` to `timeout = 300` using the \
editor `editor`'s `edit` verb (reflect it for the shape) — change \
nothing else. THEN GET IT REVIEWED: `ai_rev` is a colleague, \
another agent like you. `send` it an `inquiry` on whether the \
change satisfies `spec.md`, telling it to read the spec through \
the editor `editor` and the working-tree diff by running \
`git diff` on the runner `pr_runner`, and to answer with APPROVE \
or REJECT followed by the offending value. Its answer comes back \
as that call's reply. Write the answer VERBATIM to `review.md` \
through the editor — do not judge it yourself. Then {DONE}."
    );
    let mut c = connect(
        k,
        bk,
        ConnectOpts {
            can: map(&[(FB, lines::all()), ("editor", lines::all()), ("ai_rev", lines::all())]),
            agent_id: Some("ai".into()),
            limits: Some(Limits::from_env()?),
            record: coder,
        },
    )
    .await?;
    human_line(k, &c.id, None).await?;
    add_lines(k, "ai_rev", &map(&[("ai", lines::call(&["send"]))])).await?;
    // THE REVIEWER'S LINE IS `send` ONLY (harness, before the model): a hand holding
    // exactly that line reads no other coder verb — `not_allowed` naming the verb (it sees
    // the coder through its `send` line).
    probe_agent(k, "rev_hand", Some(&map(&[("ai", lines::call(&["send"]))])), None).await?;
    let hist = relay(k, "rev_hand", "ai", json!({"type": "history"})).await?;
    if !is_not_allowed(&hist, "history") {
        return Err(format!("a send-only line must not reach the coder's history: {hist}").into());
    }
    let gone = rig.call(&k.root_id, json!({"type": "delete_agent", "id": "rev_hand"})).await?;
    if truthy(&gone["error"]) {
        return Err(format!("delete rev_hand: {gone}").into());
    }
    // THE TASK COMES FROM THE HUMAN — gated, ledgered, a real sender.
    drive(k, &mut c, &coder_task, DriveOpts { client_id: "coder", via: Some("user") }).await?;
    let tr_coder = c.text();
    c.close();

    // THE REVIEWER'S OWN RECORD OF WORK. It was never driven by the harness, so its passes
    // exist only because the coder inquired: reading its rows is how we know a second mind
    // actually ran. THE DEFAULT CLIENT: the coder's question carried no `client_id`.
    let tr_rev = Value::Array(store_rows(k, "ai_rev").await?).to_string();
    rv.close();

    let review = rig.read("review.md").unwrap_or_default();
    let applied = rig.read("config.py").unwrap_or_default().contains("timeout = 300");
    let rejected = review.trim().to_uppercase().starts_with("REJECT");
    // THE INQUIRY ITSELF, off the ledger: an `ai -> ai_rev` execution is proof a second
    // mind was consulted. Prose claiming "I consulted the reviewer" leaves no row.
    let led = rig.call("kernel", json!({"type": "ledger"})).await?;
    let mut inquired = led["executions"].as_array().into_iter().flatten().filter(|r| r["target"] == "ai_rev").count();
    // THE LEDGER VIEW IS ORIGIN-SCOPED on every runtime: a caller sees the executions IT
    // originated; only the operator sees all. Over the wire it arrives as the `rest` agent
    // and the coder's `ai -> ai_rev` row is not its to see — so the same proof is read off
    // the coder's OWN rows: a `[reply to <pid> · ai_rev inquiry` tag is written only for a
    // call the kernel really dispatched, and names the row the ledger holds.
    if inquired == 0 {
        // The coder's ROWS, not its transcript: a delivered reply is a user-role row, and
        // the connector's transcript keeps assistant passes only.
        inquired = store_rows(k, "ai")
            .await?
            .iter()
            .filter(|r| {
                let c = r["content"].as_str().unwrap_or("");
                r["role"] == "user" && fantastic_e2e::ai::header::reply(c).is_some_and(|t| t.target == "ai_rev" && t.verb == "inquiry")
            })
            .count();
    }
    let checks = vec![
        check("the coder applied the flawed change", applied),
        check("the coder INQUIRED of the reviewer (ledger row)", inquired > 0),
        check("the reviewer REJECTED it", rejected),
        check("the reviewer named the offending value", review.contains("300")),
        check("both minds did real work", tr_coder.contains("editor") && tr_rev.contains(RUNNER)),
    ];
    let shown: String = review.trim().chars().take(120).collect();
    let out = verdict_of(&checks, "coder wrote it, reviewer caught it", "a peer_review check failed");
    println!("  review.md = {}", quote_str(&json!(shown)));
    Ok(out)
}
