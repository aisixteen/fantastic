//! kernel/kill_loop — kill -9 at random points in a loop of runs (#1153). NO MODEL.
//!
//! Why whole product: a SIGKILL of the kernel process at any point of a job, and a new process booted on the sqlite file it left, are not reachable from a crate unit.
//!
//! A local OpenAI-compatible server (`mocks`) plays the model of one chat; the kernel's own
//! `ai_chat` agent over a `vllm_backend` provider runs on the PACKAGED rust host, every call
//! from the test through `web_rest`. An `exec_bridge` agent `ex` runs a short `print`. The
//! kernel's memory store (its ledger and the chat's rows) is a `sqlite_store`
//! (`stores/memory.db`: the `memory` record is rewritten while the kernel is stopped).
//!
//! THE LOOP: `ROUNDS` rounds of the five kill points, each round shuffled from a seed the
//! probe prints. In each life the chat is sent one job (`Job <tk>-<n>`): its model runs
//! `print('out-<tk>-<n>')` on `ex`, then answers with the output and `done`. The kernel's
//! process group is KILLED (SIGKILL: no hook, no drain) at that life's point:
//!   0. right after the send's ack (the message row may not be stored yet);
//!   1. when the job's request reaches the model (a pass in flight);
//!   2. when the run's reply reaches the model (the call settled, a second pass in flight);
//!   3. when the model's answer is served (the answer row being written);
//!   4. once a flush marker landed after the answer (everything stored).
//!
//! Every wait is an event: the mock's request or answer, the flusher's marker.
//!
//! Checks, after every kill, on the new kernel booted on the same folder:
//! - the boot is clean: the kernel comes up, the store says durable at its path, and no
//!   staged `*.tmp.*` record is left under `.fantastic`;
//! - NOTHING STORED IS LOST: every row the store held just before the kill (its dump at
//!   the kill point) is back with the same content;
//! - NOTHING IS STORED TWICE: no `(owner, id)` twice; each job's message in at most one
//!   of the chat's message rows (a recall row, which names the live task with its text, is
//!   no message); no execution with two settles;
//! - every call of the earlier life is settled (a call the kill cut is outcome unknown).

use fantastic_e2e::ai::toolparse::send_text;
use fantastic_e2e::fixtures::provider;
use fantastic_e2e::host::{ensure_runtime, is_ack, runtime, Call, HostKernel, KernelSpec};
use fantastic_e2e::kernel_fx::content_text;
use fantastic_e2e::kernel_fx::pyexec::allowed_dash_c;
use fantastic_e2e::kernel_fx::sqlite_kill::{kill_group_and_wait, make_memory_durable, DB};
use fantastic_e2e::lines::all;
use fantastic_e2e::mocks::{Mock, DONE};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{cut, same, truthy};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "kill_loop", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const BOT: &str = "bot";
const PROV: &str = "bot_prov";
const EX: &str = "ex";
const MODEL: &str = "mock-kill-loop";
const RECALL_MARK: &str = "rebuilding your own working context";
const HEAD_OK: &str = "The head is fine as it is.";
/// The chat's own note under messages that came while it was working: they stand above it.
const LATE_NOTE: &str = "arrived while you were working";
const POINTS: [&str; 5] = [
    "the send acked",
    "the job's request at the model",
    "the run's reply at the model",
    "the answer served",
    "everything stored",
];
const ROUNDS: usize = 2;
const BOUND: Duration = Duration::from_secs(60);

/// One stored row: its owner key and the row.
type Stored = Vec<(String, Value)>;

/// xorshift64: the kill order comes from the printed seed, so a run can be read back.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
}

/// `ROUNDS` shuffles of the kill points: every point is hit, in a seeded order.
fn plan(seed: u64) -> Vec<usize> {
    let mut rng = Rng(seed | 1);
    let mut out = Vec::new();
    for _ in 0..ROUNDS {
        let mut round: Vec<usize> = (0..POINTS.len()).collect();
        for i in (1..round.len()).rev() {
            let j = usize::try_from(rng.next() % (i as u64 + 1)).unwrap_or(0);
            round.swap(i, j);
        }
        out.extend(round);
    }
    out
}

fn job_text(tk: &str, n: usize) -> String {
    format!("Job {tk}-{n}:")
}

fn out_text(tk: &str, n: usize) -> String {
    format!("out-{tk}-{n}")
}

/// The number after the LAST `prefix` in `text`.
fn index_after(text: &str, prefix: &str) -> Option<usize> {
    let at = text.rfind(prefix)? + prefix.len();
    text[at..].chars().take_while(char::is_ascii_digit).collect::<String>().parse().ok()
}

/// The newest user message of a request, past the note that messages came late.
fn newest(req: &Value) -> String {
    req["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .rev()
        .filter(|m| m["role"] == "user")
        .map(|m| content_text(&m["content"]))
        .find(|t| !t.contains(LATE_NOTE))
        .unwrap_or_default()
}

/// The scripted model: the newest user message decides.
fn respond(tk: &str, py: &str, req: &Value) -> String {
    let u = newest(req);
    if u.contains(RECALL_MARK) {
        return HEAD_OK.into();
    }
    if let Some(n) = index_after(&u, &format!("out-{tk}-")) {
        return format!("Job {n} printed {}.\n{DONE}", out_text(tk, n));
    }
    if let Some(n) = index_after(&u, &format!("Job {tk}-")) {
        let program = format!("print('{}')", out_text(tk, n));
        return send_text(EX, &json!({"type": "run", "command": py, "args": ["-c", program]}));
    }
    format!("Noted.\n{DONE}")
}

async fn dump(hk: &HostKernel) -> Result<Stored> {
    let d = hk.send("memory", json!({"type": "dump"})).await?;
    Ok(d["tables"]["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|r| (r["owner"].as_str().unwrap_or("").to_string(), r["row"].clone()))
        .collect())
}

fn is_kernel(owner: &str) -> bool {
    owner.ends_with("|kernel")
}

/// The calls a settle is owed for (as E159 reads them: not internal, dispatched).
fn owed_calls(rows: &Stored) -> Vec<i64> {
    rows.iter()
        .filter(|(o, r)| is_kernel(o) && r["kind"] == "call" && !truthy(&r["internal"]) && r.get("attempts").is_some())
        .filter_map(|(_, r)| r["id"].as_i64())
        .collect()
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &name)?;
    let m = Mock::vllm(MODEL).await?;
    let work = oslayer::mkdtemp("e2e-kill-loop-")?;
    let mut c = Checks::new();
    let mut hk = HostKernel::boot(&spec, &work).await?;
    let out = steps(&spec, &work, &mut hk, &m, &mut c).await;
    hk.close().await;
    m.stop();
    let _ = std::fs::remove_dir_all(&work);
    out?;
    Ok(c.outcome(&ctx.runtime))
}

async fn setup(spec: &KernelSpec, work: &Path, hk: &mut HostKernel, m: &Mock, py: &str, c: &mut Checks) -> Result<()> {
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "exec_bridge.tools", "id": EX, "cwd": work.display().to_string(),
                       "env": {}, "allowed": [allowed_dash_c(py)]}))
        .await?;
    c.need(rec["id"] == EX, format!("create {EX}: {}", cut(&rec.to_string(), 200)));
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "vllm_backend.tools", "max_tokens": 8192, "id": PROV, "endpoint": m.url(),
                       "model": MODEL, "kv_slots": 4, "kv_overflow": "evict", "context_window": 262144,
                       "memory_store_id": "memory", "can": {"memory": all()}}))
        .await?;
    c.need(rec["id"] == PROV, format!("create {PROV}: {}", cut(&rec.to_string(), 200)));
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "ai_chat.tools", "id": BOT, "provider_id": PROV,
                       "model": MODEL, "context_window": 262144, "memory_store_id": "memory",
                       "can": {"memory": all(), EX: all(), PROV: provider()}}))
        .await?;
    c.need(rec["id"] == BOT, format!("create {BOT}: {}", cut(&rec.to_string(), 200)));
    // the kernel's ledger and the chat's rows go to a durable store
    hk.close().await;
    make_memory_durable(work)?;
    *hk = HostKernel::boot(spec, work).await?;
    Ok(())
}

/// A clean boot: the store is durable at its path, and no staged record is left.
async fn clean_boot(hk: &HostKernel, work: &Path, life: usize, c: &mut Checks) -> Result<()> {
    let refl = hk.send("memory", json!({"type": "reflect"})).await?;
    c.need(refl["durable"] == true && refl["path"] == DB, format!("boot {life}: the store is durable at {DB}: {}", cut(&refl.to_string(), 200)));
    let staged: Vec<String> = oslayer::walk(&work.join(".fantastic"))
        .into_iter()
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.contains(".tmp.")))
        .map(|p| p.display().to_string())
        .collect();
    c.need(staged.is_empty(), format!("boot {life}: no staged record is left: {staged:?}"));
    Ok(())
}

/// Wait for the life's kill point; false when the bound ran out first.
async fn reach(point: usize, hk: &HostKernel, m: &Mock, job: &str, out: &str) -> Result<bool> {
    let at = |m: &Mock, needle: &str, answered: bool| {
        m.passes().iter().any(|p| {
            let u = p.body.as_ref().map(newest).unwrap_or_default();
            u.contains(needle) && !u.contains(RECALL_MARK) && (!answered || p.answered != 0)
        })
    };
    Ok(match point {
        0 => true,
        1 => m.until(|m| at(m, job, false), BOUND).await,
        2 => m.until(|m| at(m, out, false), BOUND).await,
        3 => m.until(|m| at(m, out, true), BOUND).await,
        _ => {
            let served = m.until(|m| at(m, out, true), BOUND).await;
            // the flusher's own marker: every row minted before it is in the store
            hk.flushed(Duration::from_secs(10)).await?; // past its 10 s guard the test fails
            served
        }
    })
}

async fn steps(spec: &KernelSpec, work: &Path, hk: &mut HostKernel, m: &Mock, c: &mut Checks) -> Result<()> {
    let tk = fantastic_e2e::ws::token("k");
    let py = fantastic_e2e::pyexec::python()?.display().to_string();
    {
        let (tk, py) = (tk.clone(), py.clone());
        m.set_responder(move |req| Some(respond(&tk, &py, req)));
    }
    setup(spec, work, hk, m, &py, c).await?;
    clean_boot(hk, work, 0, c).await?;

    let seed = u64::from_str_radix(&fantastic_e2e::mocks::hex(16), 16).unwrap_or(1);
    let order = plan(seed);
    println!("  seed {seed:#x}: kill points {order:?}");

    let mut held = dump(hk).await?;
    for (life, &point) in order.iter().enumerate() {
        let (job, out) = (job_text(&tk, life), out_text(&tk, life));
        let ack = hk
            .post(BOT, json!({"type": "send", "client_id": "cli", "text": format!("{job} run it.")}), &Call::default())
            .await?;
        c.need(is_ack(&ack), format!("life {life}: the job is acked: {}", cut(&ack.to_string(), 200)));
        let reached = reach(point, hk, m, &job, &out).await?;
        c.need(reached, format!("life {life}: the kill point is reached: {}", POINTS[point]));
        if point > 0 {
            held = dump(hk).await?;
        }

        // KILL; a new kernel on the same folder
        let dead = kill_group_and_wait(hk).await;
        c.need(dead, format!("life {life}: the kernel is killed at {}", POINTS[point]));
        hk.close().await;
        *hk = HostKernel::boot(spec, work).await?;
        clean_boot(hk, work, life + 1, c).await?;
        // the new kernel's own settles for the cut calls are in the store: the marker
        hk.flushed(Duration::from_secs(10)).await?; // past its 10 s guard the test fails
        let now = dump(hk).await?;
        println!("  life {life}: killed at {} with {} rows held; {} rows after the boot", POINTS[point], held.len(), now.len());

        // nothing stored is lost
        let by_key: HashMap<(&str, i64), &Value> =
            now.iter().filter_map(|(o, r)| r["id"].as_i64().map(|id| ((o.as_str(), id), r))).collect();
        let lost: Vec<(String, i64)> = held
            .iter()
            .filter_map(|(o, r)| {
                let id = r["id"].as_i64()?;
                (!by_key.get(&(o.as_str(), id)).is_some_and(|x| same(x, r))).then(|| (o.clone(), id))
            })
            .collect();
        c.need(lost.is_empty(), format!("life {life}: every row held before the kill is back unchanged; lost or changed: {:?}", &lost[..lost.len().min(10)]));

        // nothing is stored twice
        let mut seen: HashSet<(&str, i64)> = HashSet::new();
        let twice: Vec<i64> =
            now.iter().filter_map(|(o, r)| r["id"].as_i64().filter(|id| !seen.insert((o.as_str(), *id)))).collect();
        c.need(twice.is_empty(), format!("life {life}: no (owner, id) is stored twice: {twice:?}"));
        // message rows only: a recall row names the live task with its text, by design
        let suffix = format!("|{BOT}");
        let msgs_twice: Vec<usize> = (0..=life)
            .filter(|n| {
                let j = job_text(&tk, *n);
                now.iter()
                    .filter(|(o, r)| o.ends_with(&suffix) && r["role"] == "user" && r["kind"] != "recall" && r["content"].to_string().contains(&j))
                    .count()
                    > 1
            })
            .collect();
        c.need(msgs_twice.is_empty(), format!("life {life}: each job's message is stored at most once; twice: {msgs_twice:?}"));
        let mut settles: HashMap<i64, usize> = HashMap::new();
        for (_, r) in now.iter().filter(|(o, r)| is_kernel(o) && r["kind"] == "settle") {
            if let Some(p) = r["parent"].as_i64() {
                *settles.entry(p).or_default() += 1;
            }
        }
        let two: Vec<i64> = settles.iter().filter(|(_, n)| **n > 1).map(|(p, _)| *p).collect();
        c.need(two.is_empty(), format!("life {life}: no execution has two settles: {two:?}"));

        // every call of the earlier life is settled
        let unsettled: Vec<i64> = owed_calls(&held).into_iter().filter(|id| !settles.contains_key(id)).collect();
        c.need(unsettled.is_empty(), format!("life {life}: every call held before the kill is settled; unsettled: {:?}", &unsettled[..unsettled.len().min(10)]));
        held = now;
    }
    Ok(())
}
