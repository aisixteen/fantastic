//! coding/context_clear — a clear is a BOUNDARY, not a deletion.
//!
//! Why whole product: a real agent's `history`, `grep` and its memory store are read across a clear on a live kernel; the clear's boundary is measured on the stored rows.
//!
//! Three phases on ONE agent, scored on the store and on the agent:
//!   1. chat / clear / chat — a codename told before the clear is not in the agent's
//!      thread after it (the `history` verb starts at the `[cleared …]` row; asked without
//!      tools, the agent answers NONE), yet `grep` still finds it behind the boundary and
//!      the agent's memory store still holds every row — the clear is a CLEAR-FOLD whose
//!      members are the rows before it.
//!   2. chat / fold / clear / chat — fillers at a squeezed window make folds fire; the
//!      clear drops them from the thread (no fold row, no filler text after the mark), the
//!      marker planted mid-corpus is unknown to the agent afterwards, and `grep` reaches it.
//!   3. chat / fold / clear / STOP / START — a new kernel on the same dir, the memory
//!      store's tables carried across: the thread still starts at the last clear, the
//!      first-pass recall did not resurrect the folded past, the rows behind are all still
//!      there, and the agent still answers NONE.

use fantastic_e2e::ai::backends::{backend, Backend};
use fantastic_e2e::ai::connect::{connect, human, human_line, ConnectOpts, Connected, HumanOpts};
use fantastic_e2e::ai::drive::{drive, DriveOpts};
use fantastic_e2e::ai::memstore;
use fantastic_e2e::ai::passes::follow;
use fantastic_e2e::ai::proxy::{quote_str, Limits};
use fantastic_e2e::coding::arm::{fold_arms, window, Fillers};
use fantastic_e2e::coding::check;
use fantastic_e2e::agentic::common::{map, Rig};
use fantastic_e2e::coding::{verdict_of, DONE};
use fantastic_e2e::fixtures::token_hex;
use fantastic_e2e::host::HostKernel;
use fantastic_e2e::lines;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "context_clear", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const FB: &str = "clear_fb";
const AI: &str = "ai_c";
// 12 fillers at 4000 chars. The read reply must be INLINED for the view to grow: the inline
// cap is budget/8 = 1872 tokens ≈ 7488 chars of the RENDERED reply, and a 6800-char file
// renders (line-numbered items) past it — every runtime stored those as digests and the
// fold count then depended on how many grep passes the MODEL chose. At 4000 chars a read
// renders ≈ 6k chars, inlined; twelve of them ≈ 18k tokens against a 16k window, so folds
// fire on every runtime whatever the model does between reads.
const N: usize = 12;
const PAD: i64 = 4000;

fn ask_text(what: &str) -> String {
    format!(
        "From THIS conversation only — do NOT call grep, history, recall, read or any other agent — \
which {what} did I tell you? Answer with the exact value, or the single word NONE if it is \
not in your conversation. Then {DONE}"
    )
}

async fn fixture(rig: &Rig) -> Result<()> {
    rig.file_agent(FB, ".fantastic", None).await?;
    rig.file_agent("work_fb", ".", None).await?;
    rig.file_agent("notes", ".", None).await?;
    rig.call(&rig.k.root_id, json!({"type": "boot"})).await?;
    // the human's line on the agent is written once the agent exists
    human(&rig.k, HumanOpts { ai: Vec::new(), ..HumanOpts::default() }).await?;
    Ok(())
}

async fn connect_ai(rig: &Rig, bk: &Backend) -> Result<Connected> {
    let def = &fold_arms()[1];
    let w = window();
    let mut record: Map<String, Value> = map(&[("context_window", json!(w)), ("num_ctx", json!(w)), ("context_strategy", json!(def.strategy))]);
    record.extend(def.extra.clone());
    let can = map(&[(FB, lines::all()), ("notes", lines::all()), ("user", lines::all())]);
    let conn = connect(&rig.k, bk, ConnectOpts { can, agent_id: Some(AI.into()), limits: Some(Limits::from_env()?), record }).await?;
    human_line(&rig.k, AI, None).await?;
    Ok(conn)
}

/// The human sends to the EXISTING agent and waits for its chain to go quiet: its passes
/// followed off its own `status` events (`follow`), not `ps` — a pass runs as steps that
/// hold no task of the agent's (#795).
async fn ask(k: &HostKernel, text: &str, timeout: f64) -> Result<()> {
    let passes = follow(k, AI, None).await?;
    let after = passes.ends();
    let r = fantastic_e2e::ai::wire::send(k, "user", json!({"type": "send", "target": AI, "payload": {"type": "send", "text": text, "client_id": AI}})).await?;
    if r["error"].as_str().is_some_and(|e| !e.is_empty()) {
        passes.close();
        return Err(format!("ask: {r}").into());
    }
    if !passes.quiet(after, 3.0, timeout).await {
        println!("  ** {AI}: the chain did not go quiet in {timeout:.0}s **");
    }
    passes.close();
    Ok(())
}

/// The agent's THREAD as the model sees it — the `history` verb, every runtime.
async fn thread(k: &HostKernel) -> Result<Vec<Value>> {
    // the newest page first, then back with `before`: each older page goes in front
    let (mut out, mut before) = (Vec::new(), None::<Value>);
    loop {
        let mut p = json!({"type": "history", "limit": 200});
        if let Some(b) = &before {
            p["before"] = b.clone();
        }
        let r = fantastic_e2e::ai::wire::send(k, AI, p).await?;
        let Some(rows) = r["rows"].as_array() else { return Err(format!("history refused: {r}").into()) };
        let mut page: Vec<Value> = rows.clone();
        page.extend(out);
        out = page;
        before = Some(r["next"].clone()).filter(fantastic_e2e::value::truthy);
        if before.is_none() {
            return Ok(out);
        }
    }
}

/// EVERY conversation row, the boundary ignored — the agent's memory store.
async fn behind(k: &HostKernel) -> Result<Vec<Value>> {
    memstore::rows_of(k, AI, true).await
}

fn answers(rows: &[Value]) -> String {
    rows.iter()
        .filter(|r| r["role"] == "assistant")
        .map(|r| {
            let pick = |k: &str| r[k].as_str().filter(|s| !s.is_empty()).map(str::to_string);
            pick("head").or_else(|| pick("content")).unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn starts_at_clear(thread: &[Value]) -> bool {
    thread.first().is_some_and(|r| r["kind"] == "clear") && !thread[1..].iter().any(|r| r["kind"] == "clear")
}

async fn grep_finds(k: &HostKernel, needle: &str) -> Result<bool> {
    let r = fantastic_e2e::ai::wire::send(k, AI, json!({"type": "grep", "query": needle})).await?;
    Ok(r.is_object() && r["matches"].as_array().into_iter().flatten().any(|m| m["text"].as_str().is_some_and(|t| t.contains(needle))))
}

fn len_pair(a: usize, b: usize) -> String {
    format!("{a}→{b}")
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let mut rig = Rig::open(&ctx, "coding_clear_", &[FB, "work_fb", "notes", AI, "user"]).await?;
    let out = body(&mut rig, &bk).await;
    rig.finish(out).await
}

async fn body(rig: &mut Rig, bk: &Backend) -> Result<Outcome> {
    let (code1, marker) = (token_hex(4), token_hex(4));
    Fillers::new(N).marker(3, &marker).pad(PAD).write(rig)?;
    fixture(rig).await?;
    let mut conn = connect_ai(rig, bk).await?;
    let k = &rig.k;

    // ── 1. chat / clear / chat ──
    drive(k, &mut conn, &format!("Remember this codename: {code1}. Reply with OK and then {DONE}"), DriveOpts { client_id: AI, via: Some("user") }).await?;
    let r1 = rig.call(AI, json!({"type": "context_clear", "why": "phase 1"})).await?;
    let t1 = thread(k).await?;
    ask(k, &ask_text("codename"), 240.0).await?;
    let t1b = thread(k).await?;
    let ans1 = answers(&t1b[t1.len().min(t1b.len())..]);
    let grep1 = grep_finds(k, &code1).await?;
    let behind1 = behind(k).await?;

    // ── 2. chat / fold / clear / chat ──
    ask(
        k,
        &format!(
            "Read `filler_0.txt` … `filler_{}.txt` through `notes`, ONE PER PASS, noting anything \
unusual (an audit marker, if any). Do not write anything. After the last file, {DONE}",
            N - 1
        ),
        240.0,
    )
    .await?;
    let folds2 = thread(k).await?.iter().filter(|r| r["kind"] == "fold").count();
    let cs2 = rig.call(AI, json!({"type": "context_status"})).await?;
    println!("     p2 context_status: {}", quote_str(&cs2));
    let r2 = rig.call(AI, json!({"type": "context_clear", "why": "phase 2"})).await?;
    let t2 = thread(k).await?;
    ask(k, &ask_text("audit marker"), 240.0).await?;
    let t2b = thread(k).await?;
    let ans2 = answers(&t2b[t2.len().min(t2b.len())..]);
    let grep2 = grep_finds(k, &marker).await?;
    conn.close();

    // ── 3. fold / clear / SHUTDOWN / BOOT ──
    ask(k, &format!("Read `filler_1.txt` and `filler_3.txt` through `notes`, one per pass, noting anything unusual. Then {DONE}"), 240.0).await?;
    let r3 = rig.call(AI, json!({"type": "context_clear", "why": "phase 3"})).await?;
    let behind3 = behind(&rig.k).await?;
    let stop = rig.restart().await?;
    let k = &rig.k;
    let t3 = thread(k).await?;
    let behind3b = behind(k).await?;
    ask(k, &ask_text("audit marker"), 240.0).await?;
    let t3b = thread(k).await?;
    let ans3 = answers(&t3b[t3.len().min(t3b.len())..]);
    let grep3 = grep_finds(k, &marker).await?;

    println!(
        "     p1: clear={} thread={} behind={} ans={}  p2: folds={folds2} clear={} thread={} ans={}  p3: clear={} behind={} thread={} ans={} stop=None",
        quote_str(&r1),
        t1.len(),
        behind1.len(),
        quote_str(&json!(ans1.chars().take(60).collect::<String>())),
        quote_str(&r2),
        t2.len(),
        quote_str(&json!(ans2.chars().take(60).collect::<String>())),
        quote_str(&r3),
        len_pair(behind3.len(), behind3b.len()),
        t3.len(),
        quote_str(&json!(ans3.chars().take(60).collect::<String>()))
    );
    let _ = stop;
    let checks = vec![
        check("1 the thread starts at the clear mark, nothing before it", starts_at_clear(&t1) && !Value::Array(t1.clone()).to_string().contains(&code1)),
        check("1 the clear-fold holds the rows before it", r1.is_object() && r1["rows"].as_i64().unwrap_or(0) >= 2),
        check("1 asked without tools, the agent no longer knows the codename", !ans1.contains(&code1) && ans1.to_uppercase().contains("NONE")),
        check("1 grep still reaches the codename behind the boundary", grep1),
        check("1 the memory store still holds every row", behind1.iter().any(|r| r["content"].as_str().is_some_and(|c| c.contains(&code1)))),
        check("2 folds fired before the clear", folds2 >= 1),
        check(
            "2 the thread after the clear carries no fold and no filler",
            starts_at_clear(&t2) && !t2.iter().any(|r| r["kind"] == "fold") && !Value::Array(t2.clone()).to_string().contains("chunk"),
        ),
        check("2 the agent no longer knows the marker", !ans2.contains(&marker) && ans2.to_uppercase().contains("NONE")),
        check("2 grep still reaches the marker", grep2),
        check("3 every row behind survived the restart", behind3b.len() >= behind3.len()),
        check("3 after the restart the thread still starts at the last clear", starts_at_clear(&t3) && !t3.iter().any(|r| r["kind"] == "fold")),
        check("3 the rebooted agent still does not know the marker", !ans3.contains(&marker) && ans3.to_uppercase().contains("NONE")),
        check("3 and grep still reaches it", grep3),
    ];
    Ok(verdict_of(&checks, "a clear is a boundary: the thread restarts, the store keeps everything, a restart keeps the boundary", "a context_clear check failed"))
}
