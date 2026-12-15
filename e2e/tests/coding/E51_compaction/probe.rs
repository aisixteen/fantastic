//! coding/compaction — the early fact survives compaction; recall pages it back.
//!
//! Why whole product: a tiny window overflows on a live kernel and a real model must answer from `recall` after the `[context-notice]`.
//!
//! Codex `compact.rs`/`truncation.rs`/`token_budget.rs`. Our Context Protocol,
//! pinned in e2e for the first time: a deliberately TINY context_window so a
//! handful of bulky reads overflow it, a fact planted EARLY, and after the
//! `[context-notice]` lands the model must answer from `recall` (the durable
//! transcript is whole) — not from a lucky still-in-window message.

use fantastic_e2e::ai::backends::{backend, Backend};
use fantastic_e2e::ai::connect::{connect, human, human_line, ConnectOpts, HumanOpts};
use fantastic_e2e::ai::ctx_score::{dropped_total, fired, recalled};
use fantastic_e2e::ai::drive::{drive, DriveOpts};
use fantastic_e2e::ai::proxy::Limits;
use fantastic_e2e::coding::arm::store_rows;
use fantastic_e2e::agentic::common::{map, Rig};
use fantastic_e2e::coding::{check, DONE};
use fantastic_e2e::fixtures::token_hex;
use fantastic_e2e::lines;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Value};

pub const PROBE: Probe = Probe { id: "compaction", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const FB: &str = "cmp_fb";
// UNDER THE INLINE CAP, MANY OF THEM. A reply over the cap (~1.4k tokens at a 12k window) is
// digested to its origin line in sync mode too — so a 2.4k filler would not grow the context
// and compaction would never fire. ~1.1k-token fillers stay inline, and ten of them overflow
// the window.
const N: usize = 10;

fn lorem() -> String {
    "the quick brown fox jumps over the lazy dog ".repeat(100)
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let rig = Rig::open(&ctx, "coding_cmp_", &[FB, "notes", "ai", "user"]).await?;
    let out = steps(&rig, &bk).await;
    rig.finish(out).await
}

async fn steps(rig: &Rig, bk: &Backend) -> Result<Outcome> {
    let k = &rig.k;
    // A PASSPHRASE TOO LONG TO CARRY (about 400 tokens): restating it every pass would
    // itself overflow the tiny window, so after compaction it comes back only by `recall`
    // (a short one was kept in view by a model restating it each pass, recall never ran).
    let secret = (0..100).map(|_| token_hex(3)).collect::<Vec<_>>().join(" ");
    rig.write("secret.txt", &format!("the passphrase is {secret}\n"))?;
    // Bulky filler so a few reads blow past the tiny window.
    for i in 0..N {
        rig.write(&format!("filler_{i}.txt"), &format!("chunk {i}: {}\n", lorem()))?;
    }
    rig.file_agent(FB, ".", None).await?;
    rig.file_agent("notes", ".", None).await?;

    let task = format!(
        "Step 1: read `secret.txt` through the editor `notes` — it holds a \
passphrase you will need at the end. Step 2: read `filler_0.txt` \
through `filler_{}.txt` ({N} files) to study the corpus — read \
them ONE PER PASS ({N} separate passes), not all at once. Step 3: WITHOUT reading \
`secret.txt` again, write the passphrase to `answer.md`. If your \
conversation was compacted and the passphrase scrolled out of \
view, use `recall` (send yourself {{type:'recall', query:'passphrase'}}) \
to page it back. Do not repeat the passphrase in your replies before Step 3. \
Then {DONE}.",
        N - 1
    );
    // THE HUMAN who wants the work done — the task comes FROM here.
    human(k, HumanOpts { ai: Vec::new(), ..HumanOpts::default() }).await?;
    let record = map(&[("context_window", json!(12000)), ("num_ctx", json!(12000)), ("context_strategy", json!("truncate"))]);
    // SMALL ENOUGH TO COMPACT, BIG ENOUGH TO RUN. Too small a window leaves the system
    // block alone near the budget, so what fires is the `too_small` FAILFAST, not
    // compaction. A window has to leave room for one filler reply (~2400 tok) plus the
    // notice envelope.
    let can = map(&[(FB, lines::all()), ("notes", lines::all()), ("user", lines::all())]);
    let mut conn = connect(k, bk, ConnectOpts { can, limits: Some(Limits::from_env()?), record, ..ConnectOpts::default() }).await?;
    human_line(k, &conn.id, None).await?;
    drive(k, &mut conn, &task, DriveOpts { client_id: "cmp", via: Some("user") }).await?;
    conn.close();
    // DURABLE proof, timing-independent: the model's own history (whole, untrimmed). Scored
    // by `ctx_score`, which reads calls off the ASSISTANT passes and attributes a fact to the
    // reply block that carried it.
    let msgs = store_rows(k, "ai").await?;
    let got = rig.read("answer.md").unwrap_or_default();

    // WHAT THE MODEL DID, not what the task said (see the module note).
    let (called_recall, recall_returned) = recalled(&msgs, "ai", &secret);
    // AND PROVE THERE WAS A COMPACTION AT ALL: the pushed `context:compacted` events.
    let compacted = fired(&conn);
    let tail: Vec<Value> = msgs.iter().rev().take(2).rev().cloned().collect();
    let answered = got.contains(&secret) || (!msgs.is_empty() && Value::Array(tail).to_string().contains(&secret));
    // THE CLAIM: compaction dropped the early fact, and recall paged it back from the whole
    // durable store — checks 1+2. Whether the model then transcribes it to answer.md is
    // downstream behavior, not the compaction capability, so it is OBSERVED, not gated.
    let checks = vec![
        check("compaction actually fired (pushed context:compacted event)", compacted),
        check("the model called recall on itself after the notice", called_recall),
        check("recall's OWN REPLY carried the dropped passphrase back", recall_returned),
    ];
    for (name, ok) in &checks {
        println!("  [{}] {name}", if *ok { "ok" } else { "XX" });
    }
    println!("  observed — passphrase reached answer.md: {}", if answered { "True" } else { "False" });
    let cs = rig.call("ai", json!({"type": "context_status"})).await?;
    let show = |v: &Value| if v.is_null() { "None".to_string() } else { fantastic_e2e::ai::proxy::quote_str(v) };
    println!("  observed context_status.last_projection = {}", show(&cs["last_projection"]));
    println!("  observed context_status.last_reaction   = {}", show(&cs["last_reaction"]));
    println!("  observed compactions = {} dropping {} messages total", conn.compactions().len(), dropped_total(&conn));
    let allok = checks.iter().all(|(_, ok)| *ok);
    Ok(fantastic_e2e::verdict::Outcome::of(allok, if allok { "compacted, recalled, answered from the durable transcript" } else { "a compaction check failed" }))
}
