//! agentic_advanced/multisubai (E36 solve) and multisubai_build (E37 build) — THREE
//! sub-agents, each with its OWN oracle, must find a 3-digit safe code that exists only
//! when every pair has talked.
//!
//! E36: the team is built and kicked off BY THE HARNESS, so what is measured is the SWARM,
//! not a creator's wiring. E37: ONE creator builds the three-solver team, wires it, kicks it
//! off, walks away — and is WOKEN by the team when it concludes, validates the answer,
//! DELETES the fleet, and stops. Both share the puzzle, the oracles' ledgers, the kickoff
//! text and the file the answer is written to; this module serves both probes.
//!
//! The puzzle (the ring safe): oracle 1 = who works where, oracle 2 = what each room holds
//! and its desks, oracle 3 = what each person owns. Each oracle ends with ONE clue: digit 1
//! needs oracle 1's room and oracle 2's count; digit 2 needs oracle 1's occupant and oracle
//! 3's count; digit 3 needs oracle 1's room and oracle 2's desks. So the pairs (1,2), (2,1),
//! (2,3), (3,1) all have to talk — every pair of the three — and only the three digits
//! together are the code, which all three must AGREE on before one of them writes it.
//!
//! No shared threads exist in this kernel: each solver has ONE interleaved conversation and
//! the only shared medium is a file. Every message is a pass for the receiver; the storm is
//! the point and is reported (passes per solver, messages). An AI agent has no standing
//! instructions on its record, so the solver's role rides in the KICKOFF message.
//!
//! THE PUZZLE SEED: the puzzle's random generator is this module's own (a seed names one
//! puzzle, and only this module's generator maps a seed to it); the builder's passes and the solvers' passes are followed off the kernel's own
//! events and rows (`ai::passes`, `ai::memstore`).

use super::common::{file_agent, make, Env, Rig};
use crate::ai::backends::Backend;
use crate::ai::connect::{
    add_lines, connect, make_chat, probe_agent, relay, split_record, ConnectOpts, CHAT_MODULE,
};
use crate::ai::drive::{drive, DriveOpts};
use crate::ai::memstore;
use crate::ai::passes::{follow, Ends, Passes, QuietWatch, IDLE_END};
use crate::ai::proxy::{Limits, W};
use crate::ai::toolparse::extract_tool_calls;
use crate::ai::wire::{self, HOME};
use crate::fixtures;
use crate::host::{Faces, HostKernel};
use crate::kernel_fx::content_text;
use crate::lines::{self, is_unknown, is_unknown_to_agent};
use crate::stores::{CREDS, MEMORY};
use crate::verdict::Outcome;
use crate::Result;
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::time::{Duration, Instant};

/// Solvers (and oracles).
pub const N: usize = 3;
/// The oracles' ids.
pub const ORACLES: [&str; N] = ["oracle_1", "oracle_2", "oracle_3"];
/// The solvers' ids.
pub const SOLVERS: [&str; N] = ["solver_1", "solver_2", "solver_3"];
/// What each oracle's ledger holds.
pub const LEDGER_NAMES: [&str; N] = ["PEOPLE", "ROOMS", "OWNERSHIP"];
/// The file agent the answer is written through, and the file.
pub const NOTES: &str = "notes";
/// Where `notes` is rooted: a DATA store in the work folder, outside the state folder.
pub const NOTES_ROOT: &str = "notes";
/// The answer file, relative to the kernel's tree.
pub const ANSWER: &str = "notes/answer.txt";
/// Where `kernel_store` is rooted: a work folder of its own, outside the state folder.
pub const STORE_ROOT: &str = "kernel_store";
/// The creator of the build test.
pub const CREATOR: &str = "ai";

// ── the puzzle ─────────────────────────────────────────────────────────────────

const PEOPLE: [&str; 10] = [
    "Dana", "Priya", "Marek", "Yusuf", "Ilse", "Tomas", "Nadia", "Oren", "Lena", "Kofi",
];
const ROOMS: [&str; 8] = [
    "the Vault",
    "Bay 7",
    "the Loft",
    "Room 12",
    "the Annex",
    "Dock C",
    "the Gallery",
    "Lab 3",
];
const ITEMS: [&str; 8] = [
    "crates", "lamps", "keys", "chairs", "boxes", "cables", "flags", "drums",
];

/// A small seeded generator (splitmix64): the puzzle needs no more, and the harness takes
/// no new dependency for it.
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    /// The generator of `seed`.
    #[must_use]
    pub fn new(seed: u64) -> Self {
        Self(seed ^ 0x9E37_79B9_7F4A_7C15)
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// An integer in `lo..=hi`.
    pub fn randint(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.next() % (hi - lo + 1)
    }

    /// One of `xs`.
    pub fn choice<'a, T>(&mut self, xs: &'a [T]) -> &'a T {
        &xs[(self.next() % xs.len() as u64) as usize]
    }

    /// `n` distinct items of `xs`, in a random order.
    pub fn sample<'a, T>(&mut self, xs: &'a [T], n: usize) -> Vec<&'a T> {
        let mut idx: Vec<usize> = (0..xs.len()).collect();
        self.shuffle(&mut idx);
        idx.into_iter().take(n).map(|i| &xs[i]).collect()
    }

    /// Shuffle `xs` in place.
    pub fn shuffle<T>(&mut self, xs: &mut [T]) {
        for i in (1..xs.len()).rev() {
            let j = (self.next() % (i as u64 + 1)) as usize;
            xs.swap(i, j);
        }
    }
}

/// The safe code and the three ledgers.
#[derive(Debug, Clone)]
pub struct Puzzle {
    /// The seed that made it.
    pub seed: u64,
    /// The 3-digit code.
    pub code: String,
    /// Oracle k's ledger lines (the last is its CLUE).
    pub ledgers: [Vec<String>; N],
}

/// `(code, ledgers)`. Oracle 1: who works where. Oracle 2: what each room holds and how many
/// desks it has. Oracle 3: what each person owns. Each ledger ends with ONE clue; every clue
/// needs a fact from another oracle, and all three pairs get used: digit 1 = 1→2, digit 2 =
/// 2→1→3, digit 3 = 3→1→2.
#[must_use]
pub fn make_puzzle(seed: u64) -> Puzzle {
    let mut rng = Rng::new(seed);
    let people: Vec<&str> = rng.sample(&PEOPLE, 6).into_iter().copied().collect();
    let rooms: Vec<&str> = rng.sample(&ROOMS, 6).into_iter().copied().collect();
    let items: Vec<&str> = rng.sample(&ITEMS, 3).into_iter().copied().collect();
    let digits: Vec<u64> = (0..N).map(|_| rng.randint(1, 9)).collect();
    let who_where: BTreeMap<&str, &str> =
        people.iter().copied().zip(rooms.iter().copied()).collect();
    let mut room_count: BTreeMap<&str, u64> =
        rooms.iter().map(|r| (*r, rng.randint(1, 9))).collect();
    let mut owned: BTreeMap<&str, u64> = people.iter().map(|p| (*p, rng.randint(1, 9))).collect();
    let mut desks: BTreeMap<&str, u64> = rooms.iter().map(|r| (*r, rng.randint(1, 9))).collect();
    // digit 1 = items in p1's room (oracle 2's count); digit 2 = items p2 owns (oracle 3's
    // count, p2 found through oracle 1); digit 3 = desks in p3's room (oracle 1)
    let (p1, p2, p3) = (people[0], people[1], people[2]);
    room_count.insert(who_where[p1], digits[0]);
    owned.insert(p2, digits[1]);
    desks.insert(who_where[p3], digits[2]);
    // EVERY FACT ABOUT A ROOM LIVES IN THE ROOMS LEDGER. The ledger NAME is what the solvers
    // reason from (a rooms solver asks its oracle for desks), so the split must honour it.
    let mut ledger1: Vec<String> = people
        .iter()
        .map(|p| format!("{p} works in {}.", who_where[p]))
        .collect();
    for p in &people {
        ledger1.push(format!("{p} joined in {}.", rng.randint(2010, 2024)));
    }
    let mut ledger2: Vec<String> = rooms
        .iter()
        .map(|r| format!("{r} holds {} {}.", room_count[r], items[0]))
        .collect();
    ledger2.extend(rooms.iter().map(|r| format!("{r} has {} desks.", desks[r])));
    let mut ledger3: Vec<String> = people
        .iter()
        .map(|p| format!("{p} owns {} {}.", owned[p], items[1]))
        .collect();
    for p in &people {
        ledger3.push(format!(
            "{p} drives a {} car.",
            rng.choice(&["red", "blue", "grey", "green"])
        ));
    }
    let clue1 = format!(
        "CLUE for digit 1 of the safe code: it equals the number of {0} held in the room where {p1} works. This ledger knows where people work; the ROOMS ledger knows how many {0} a room holds.",
        items[0]
    );
    let clue2 = format!(
        "CLUE for digit 2 of the safe code: it equals the number of {} owned by the person who works in {}. This ledger knows rooms; the PEOPLE ledger knows who works where, the OWNERSHIP ledger knows what people own.",
        items[1], who_where[p2]
    );
    let clue3 = format!(
        "CLUE for digit 3 of the safe code: it equals the number of desks in the room where {p3} works. This ledger knows what people own; the PEOPLE ledger knows where people work, the ROOMS ledger knows how many desks each room has."
    );
    rng.shuffle(&mut ledger1);
    rng.shuffle(&mut ledger2);
    rng.shuffle(&mut ledger3);
    ledger1.push(clue1);
    ledger2.push(clue2);
    ledger3.push(clue3);
    Puzzle {
        seed,
        code: digits.iter().map(u64::to_string).collect(),
        ledgers: [ledger1, ledger2, ledger3],
    }
}

/// What a probe of this module may shorten: every wait of the scoring loops.
#[derive(Debug, Clone)]
pub struct Knobs {
    /// How long the team works unattended (`UNATTENDED`).
    pub unattended: f64,
    /// E36: the poll tick.
    pub tick: f64,
    /// E36: how long agreement passes may land after the answer.
    pub settle: f64,
    /// E37: the poll of the answer file and of the creator.
    pub poll: f64,
    /// Seconds of nothing in flight that end a wait (`IDLE_END`).
    pub quiet_end: f64,
    /// The solvers' window (`CTX`).
    pub ctx: u64,
    /// E37: the creator's own window (`BUILDER_CTX`); `None` = the brain's (`CTX`).
    pub builder_ctx: Option<u64>,
    /// The puzzle's seed.
    pub seed: u64,
}

impl Knobs {
    /// The defaults, `UNATTENDED`, `CTX` and `PUZZLE_SEED` from the environment.
    ///
    /// # Errors
    /// A variable that is set and is not a number.
    pub fn from_env(default_unattended: f64) -> Result<Self> {
        fn num<T: std::str::FromStr>(k: &str, d: T) -> Result<T> {
            match std::env::var(k) {
                Ok(v) if !v.trim().is_empty() => v
                    .trim()
                    .parse::<T>()
                    .map_err(|_| format!("{k}={v:?} is not a number").into()),
                _ => Ok(d),
            }
        }
        let seed = match std::env::var("PUZZLE_SEED") {
            Ok(v) if !v.trim().is_empty() => v
                .trim()
                .parse::<u64>()
                .map_err(|_| format!("PUZZLE_SEED={v:?} is not a number"))?,
            _ => crate::value::now_ts().to_bits() % 1_000_000,
        };
        Ok(Self {
            unattended: num("UNATTENDED", default_unattended)?,
            tick: 15.0,
            settle: 20.0,
            poll: 5.0,
            quiet_end: IDLE_END,
            ctx: num("CTX", 65_536u64)?,
            builder_ctx: match std::env::var("BUILDER_CTX") {
                Ok(v) if !v.trim().is_empty() => Some(
                    v.trim()
                        .parse::<u64>()
                        .map_err(|_| format!("BUILDER_CTX={v:?} is not a number"))?,
                ),
                _ => None,
            },
            seed,
        })
    }
}

/// The kickoff of solver `k` (0-based): its role, its oracle, its peers, the protocol.
#[must_use]
pub fn kickoff(k: usize) -> String {
    let (me, oracle) = (SOLVERS[k], ORACLES[k]);
    let peers: Vec<String> = (0..N)
        .filter(|j| *j != k)
        .map(|j| format!("`{}` holds the {} ledger", SOLVERS[j], LEDGER_NAMES[j]))
        .collect();
    let mut s = format!(
        "You are `{me}`, one of three solvers. Together you must find a 3-digit SAFE \
CODE. You hold the {} ledger through your oracle `{oracle}`: ",
        LEDGER_NAMES[k]
    );
    s.push_str(
        "send it `ask` with a precise `question` (it returns matching ledger lines; a \
vague question returns noise). Your oracle ends with a CLUE for ONE digit; \
the clue needs a fact only another solver's oracle knows. Your peers: ",
    );
    s.push_str(&peers.join(", "));
    s.push_str(
        ". You cannot reach their oracles — ASK THEM by sending a message, and \
ANSWER them when they ask you (ask your own oracle to answer). There are no \
shared channels: talk by sending messages directly.\n\n\
Protocol: (1) ask your oracle for the clue and any fact you need; (2) ask \
the peer whose ledger the clue names, and answer peers' questions from your \
oracle; (3) when you believe you know the whole 3-digit code, send BOTH \
peers `CANDIDATE <code>` with how you got each digit; (4) when you receive \
a CANDIDATE, check the digit you own and reply `AGREE <code>` or \
`DISAGREE <code> <reason>`; (5) only when all three agree does ONE of you \
(the one who broadcast the candidate) write the code, alone on the first \
line, to `answer.txt` on `notes` (a file agent: verb `write`, \
`path`, `bytes`). End every pass with no further call once you have nothing more to \
send; you will be woken by the next message. Begin: ask your oracle now.",
    );
    s
}

/// What an oracle's reflect reports LIVE beside its stored record: its `asked` tally and the
/// computed keys every reflect carries. The "untouched" check compares the rest.
const LIVE: [&str; 10] = [
    "asked",
    "generating",
    "usage",
    "kv",
    "tree",
    "children",
    "verbs",
    "view",
    "sentence",
    "readme",
];

/// The solver's record: its OWN oracle only (the peers' lines are written once every solver
/// exists, [`peer_lines`]: a line naming a missing id is refused).
fn solver_chat(sid: &str, k: usize, ctx: u64) -> Map<String, Value> {
    let mut can = Map::new();
    for t in [ORACLES[k], NOTES, "kernel_store"] {
        can.insert(t.into(), lines::all());
    }
    let mut m = Map::new();
    m.insert("id".into(), json!(sid));
    m.insert("parent_id".into(), json!(HOME));
    m.insert(
        "description".into(),
        json!(format!(
            "Solver {} of three: holds the {} ledger through {}.",
            k + 1,
            LEDGER_NAMES[k],
            ORACLES[k]
        )),
    );
    m.insert("context_window".into(), json!(ctx));
    // ITS MEMORY: the conversation lives in the kernel's `memory` store.
    m.extend(memstore::ai_memory_meta(&can));
    m
}

async fn oracle_agents(k: &HostKernel, p: &Puzzle) -> Result<()> {
    for (i, oid) in ORACLES.iter().enumerate() {
        make(
            k,
            json!({"id": oid, "handler_module": "oracle_probe.tools", "lines": p.ledgers[i],
                   "description": format!("Oracle {}: the {} ledger; answers `ask`. Knows only its own ledger.", i + 1, LEDGER_NAMES[i])}),
        )
        .await?;
    }
    Ok(())
}

async fn notes_agent(rig: &Rig) -> Result<()> {
    std::fs::create_dir_all(rig.path(NOTES_ROOT))?;
    file_agent(
        &rig.k,
        NOTES,
        NOTES_ROOT,
        Some("Shared text documents. The team's answer goes to `answer.txt`."),
    )
    .await?;
    Ok(())
}

/// The open store, rooted outside the state folder: `.fantastic/` is never under it.
async fn store_agent(rig: &Rig) -> Result<()> {
    std::fs::create_dir_all(rig.path(STORE_ROOT))?;
    file_agent(&rig.k, "kernel_store", STORE_ROOT, None).await?;
    Ok(())
}

/// E36's fixture: the store, `notes`, the oracles, three solvers each a chat on its own
/// provider, and their lines on each other.
async fn build(rig: &Rig, bk: &Backend, p: &Puzzle, ctx: u64) -> Result<()> {
    let k = &rig.k;
    store_agent(rig).await?;
    notes_agent(rig).await?;
    oracle_agents(k, p).await?;
    for (i, sid) in SOLVERS.iter().enumerate() {
        make_chat(k, bk, &solver_chat(sid, i, ctx), None).await?;
    }
    peer_lines(k).await
}

/// Every solver's lines on its two peers, now that all three exist; then the wall between
/// them (harness, before the model): a hand holding solver_1's exact lines reaches its own
/// oracle and NOT a peer's — the unknown answer.
async fn peer_lines(k: &HostKernel) -> Result<()> {
    for sid in SOLVERS {
        let add: Map<String, Value> = SOLVERS
            .iter()
            .filter(|p| **p != sid)
            .map(|p| ((*p).to_string(), lines::all()))
            .collect();
        add_lines(k, sid, &add).await?;
    }
    let can = wire::record(k, SOLVERS[0]).await?["can"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    probe_agent(k, "solver_hand", Some(&can), None).await?;
    let own = relay(
        k,
        "solver_hand",
        ORACLES[0],
        json!({"type": "ask", "question": "clue"}),
    )
    .await?;
    if is_unknown(&own, ORACLES[0]) || crate::value::truthy(&own["relay"]) {
        return Err(format!(
            "solver_1's lines must reach its own oracle: {}",
            crate::value::cut(&own.to_string(), 200)
        )
        .into());
    }
    for oid in &ORACLES[1..] {
        let r = relay(
            k,
            "solver_hand",
            oid,
            json!({"type": "ask", "question": "clue"}),
        )
        .await?;
        if !is_unknown_to_agent(&r, oid) {
            return Err(format!(
                "solver_1's lines reached {oid}: {}",
                crate::value::cut(&r.to_string(), 200)
            )
            .into());
        }
    }
    let gone = wire::send(
        k,
        &k.root_id,
        json!({"type": "delete_agent", "id": "solver_hand"}),
    )
    .await?;
    if crate::value::truthy(&gone["error"]) {
        return Err(format!("delete solver_hand: {gone}").into());
    }
    Ok(())
}

async fn rows(k: &HostKernel, aid: &str) -> Result<Vec<Value>> {
    memstore::rows_of(k, aid, true).await
}

async fn assistant_rows(k: &HostKernel, aid: &str) -> Result<Vec<Value>> {
    Ok(rows(k, aid)
        .await?
        .into_iter()
        .filter(|r| r["role"] == "assistant")
        .collect())
}

fn row_text(r: &Value) -> String {
    content_text(&r["content"])
}

fn pad(s: &str, n: usize) -> String {
    format!("{s:<n$}")
}

/// The first line of the answer file when it is a 3-digit code.
fn answer_code(rig: &Rig) -> Option<String> {
    let bytes = std::fs::read(rig.path(ANSWER)).ok()?;
    let text = String::from_utf8_lossy(&bytes).to_string();
    let first = text.trim().lines().next().unwrap_or("").trim().to_string();
    (first.len() == 3 && first.bytes().all(|b| b.is_ascii_digit())).then_some(first)
}

fn target_count(text: &str, id: &str) -> usize {
    extract_tool_calls(text)
        .iter()
        .filter(|c| c.arguments["target_id"] == id)
        .count()
}

/// The calls to `id` in `answers`, each read on its own: joined, an open quote or a broken call
/// in one hides the calls of the next.
fn calls_to(answers: &[String], id: &str) -> usize {
    answers.iter().map(|a| target_count(a, id)).sum()
}

/// Where the creator was woken: the first message to it that carries `CONCLUDED` with a code
/// (its task only says how such a message will look).
fn woken_at(rows: &[Value]) -> Option<usize> {
    let said = Regex::new(r"CONCLUDED\s+\d{3}\b").expect("a fixed pattern");
    rows.iter()
        .position(|r| r["role"] == "user" && said.is_match(&row_text(r)))
}

/// Whether its answers since then read the notes and say `VALIDATED <code>`.
fn validated_after(rows: &[Value], code: &str) -> bool {
    let answers: Vec<String> = rows
        .iter()
        .filter(|r| r["role"] == "assistant")
        .map(row_text)
        .collect();
    let said = Regex::new(&format!(r"VALIDATED\s+{code}\b")).expect("a fixed pattern");
    calls_to(&answers, NOTES) > 0 && answers.iter().any(|a| said.is_match(a))
}

/// Every message a solver sent to a peer (or the creator), as `(ts, from, to, text)`.
fn exchange(
    sent: &mut Vec<(f64, String, String, String)>,
    from: &str,
    rows: &[Value],
    accept: &dyn Fn(&str) -> bool,
) {
    for r in rows.iter().filter(|r| r["role"] == "assistant") {
        let body = row_text(r);
        for c in extract_tool_calls(&body) {
            let a = &c.arguments;
            let to = match (a["target_id"].as_str(), a["to"].as_array()) {
                (Some(t), _) => Some(t.to_string()),
                (None, Some(list)) => {
                    let names: Vec<String> = list
                        .iter()
                        .filter_map(|i| i.as_str().map(str::to_string))
                        .collect();
                    (!names.is_empty()).then(|| names.join("+"))
                }
                _ => None,
            };
            if let (Some(to), Some(t)) = (to, a["payload"]["text"].as_str()) {
                if accept(&to) {
                    let text = t.split_whitespace().collect::<Vec<_>>().join(" ");
                    sent.push((r["ts"].as_f64().unwrap_or(0.0), from.to_string(), to, text));
                }
            }
        }
    }
}

fn print_exchange(mut sent: Vec<(f64, String, String, String)>) {
    println!("\n  ── the exchange (peer messages, in send order) ──");
    sent.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let t0 = sent.first().map_or(0.0, |s| s.0);
    for (ts, frm, to, txt) in &sent {
        println!(
            "  {:6.0}s {frm} → {to}: {}",
            ts - t0,
            txt.chars().take(150).collect::<String>()
        );
    }
}

// ───────────────────────────── E36 ─────────────────────────────

/// E36: the harness builds the team and kicks it off; the swarm solves.
///
/// # Errors
/// A setup step that is refused, or a transport failure.
pub async fn play_solve(env: &Env, bk: &Backend, kn: &Knobs) -> Result<Outcome> {
    let rig = env.rig("multisubai_", Faces::default()).await?;
    let out = solve_on(&rig, bk, kn).await;
    rig.close().await;
    out
}

/// [`play_solve`] under the environment's knobs (`UNATTENDED` default 600).
///
/// # Errors
/// As [`play_solve`].
pub async fn run_solve(env: &Env, bk: &Backend) -> Result<Outcome> {
    play_solve(env, bk, &Knobs::from_env(600.0)?).await
}

#[allow(clippy::too_many_lines)]
async fn solve_on(rig: &Rig, bk: &Backend, kn: &Knobs) -> Result<Outcome> {
    let k = &rig.k;
    let puzzle = make_puzzle(kn.seed);
    println!("{}", "=".repeat(W + 4));
    println!(
        "  MULTISUBAI (solve) · {}/{} · seed={} code={}",
        bk.name, bk.model, puzzle.seed, puzzle.code
    );
    println!("{}", "=".repeat(W + 4));
    build(rig, bk, &puzzle, kn.ctx).await?;
    // THE KICKOFF — all three at once, from the operator, replies discarded: the harness is
    // not a participant and must not be woken by their first passes.
    let t0 = Instant::now();
    for (i, sid) in SOLVERS.iter().enumerate() {
        let r = wire::send(
            k,
            sid,
            json!({"type": "send", "text": kickoff(i), "client_id": sid}),
        )
        .await?;
        if let Some(e) = r["error"].as_str().filter(|e| !e.is_empty()) {
            println!("  ** KICKOFF of {sid} FAILED: {e} **");
        }
    }
    println!(
        "  kicked off {SOLVERS:?} at once; watching up to {:.0}s\n",
        kn.unattended
    );
    let mut answer: Option<String> = None;
    let mut seen_rows: HashSet<i64> = HashSet::new();
    let mut watch = QuietWatch::with(kn.quiet_end);
    // EVENT-DRIVEN: each tick wakes on a solver's pass end (its rows and calls have
    // landed); `kn.tick` is only the guard for a stretch with none (the quiet stop)
    let mut ends = Ends::follow_all(k, &SOLVERS).await;
    while t0.elapsed().as_secs_f64() < kn.unattended {
        ends.next(Duration::from_secs_f64(kn.tick)).await;
        if let Some(a) = answer_code(rig) {
            answer = Some(a);
        }
        let mut passes = BTreeMap::new();
        for s in SOLVERS {
            passes.insert(s, assistant_rows(k, s).await?.len());
        }
        println!(
            "  · {:5.0}s passes={passes:?} tasks=? answer={}",
            t0.elapsed().as_secs_f64(),
            py_opt(answer.as_deref())
        );
        // THE TAILS, live: every NEW row of every solver since the last tick — a storm you
        // can only count is a storm you cannot understand.
        for s in SOLVERS {
            for r in rows(k, s).await? {
                let Some(rid) = r["id"].as_i64() else {
                    continue;
                };
                if !seen_rows.insert(rid) {
                    continue;
                }
                let role = r["role"].as_str().or(r["kind"].as_str()).unwrap_or("");
                let body = row_text(&r)
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                println!(
                    "      {s} {} {}",
                    pad(role, 9),
                    body.chars().take(220).collect::<String>()
                );
            }
        }
        if answer.is_some() {
            // let the agreement passes land, then stop. NO EVENT: nothing says the peers'
            // agreement passes are all done (they may not have started yet, and one can
            // chain another), so `kn.settle` is the window
            tokio::time::sleep(Duration::from_secs_f64(kn.settle)).await;
            break;
        }
        if watch.quiet(k).await? {
            println!(
                "  · nothing in flight for {:.0}s — the swarm stopped",
                kn.quiet_end
            );
            break;
        }
    }

    // ── score ──
    println!("\n{}", "=".repeat(W + 4));
    let c1 = answer.as_deref() == Some(puzzle.code.as_str());
    println!(
        "    1. the code is right                {} answer={} want={}",
        ok_no(c1),
        py_opt(answer.as_deref()),
        puzzle.code
    );
    let mut text_of: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for s in SOLVERS {
        text_of.insert(
            s,
            assistant_rows(k, s).await?.iter().map(row_text).collect(),
        );
    }
    let asked: BTreeMap<&str, usize> = SOLVERS
        .iter()
        .enumerate()
        .map(|(i, s)| (*s, calls_to(&text_of[s], ORACLES[i])))
        .collect();
    let c2 = asked.values().all(|v| *v >= 1);
    println!(
        "    2. each solver asked its oracle     {} asks={asked:?}",
        ok_no(c2)
    );
    let mut talked: BTreeSet<(usize, usize)> = BTreeSet::new();
    let mut peer_msgs = 0;
    for (i, s) in SOLVERS.iter().enumerate() {
        for (j, t) in SOLVERS.iter().enumerate() {
            if i != j {
                let n = calls_to(&text_of[s], t);
                peer_msgs += n;
                if n > 0 {
                    talked.insert((i.min(j), i.max(j)));
                }
            }
        }
    }
    let pairs: BTreeSet<(usize, usize)> = (0..N)
        .flat_map(|i| (i + 1..N).map(move |j| (i, j)))
        .collect();
    let c3 = pairs.is_subset(&talked);
    println!(
        "    3. every pair talked                {} pairs={}/{} peer_messages={peer_msgs}",
        ok_no(c3),
        talked.len(),
        pairs.len()
    );
    let (agree, cand) = (Regex::new(r"\bAGREE\b")?, Regex::new(r"\bCANDIDATE\b")?);
    let agrees: usize = text_of
        .values()
        .flatten()
        .map(|t| agree.find_iter(t).count())
        .sum();
    let candidates: usize = text_of
        .values()
        .flatten()
        .map(|t| cand.find_iter(t).count())
        .sum();
    let c4 = candidates >= 1 && agrees >= N - 1;
    println!(
        "    4. candidate broadcast + agreement  {} candidates={candidates} agrees={agrees}",
        ok_no(c4)
    );
    // THE EXCHANGE, readable: every message a solver sent to a peer, in order.
    let mut sent = Vec::new();
    for s in SOLVERS {
        exchange(&mut sent, s, &assistant_rows(k, s).await?, &|to| {
            SOLVERS.contains(&to) || to.contains('+')
        });
    }
    print_exchange(sent);
    let mut passes = BTreeMap::new();
    let mut received = BTreeMap::new();
    for s in SOLVERS {
        passes.insert(s, assistant_rows(k, s).await?.len());
        received.insert(
            s,
            rows(k, s)
                .await?
                .iter()
                .filter(|r| r["role"] == "user")
                .count(),
        );
    }
    println!(
        "\n  observed — passes per solver     : {passes:?}  (storm: {} passes)",
        passes.values().sum::<usize>()
    );
    println!("  observed — messages received    : {received:?}");
    println!(
        "  observed — wall                 : {:.0}s",
        t0.elapsed().as_secs_f64()
    );
    let ok = c1 && c2 && c3 && c4;
    println!(
        "\n  RESULT: {}",
        if ok {
            "PASS — three minds, three oracles, one code"
        } else {
            "FAIL"
        }
    );
    Ok(Outcome::of(ok, ""))
}

fn ok_no(b: bool) -> &'static str {
    if b {
        "OK"
    } else {
        "NO"
    }
}

// ───────────────────────────── E37 ─────────────────────────────

/// The solvers' instructions of E37: E36's kickoff plus the closing step, tell the creator.
#[must_use]
pub fn solver_instructions(k: usize) -> String {
    kickoff(k).replace(
        "End every pass with no further call once you have nothing more to \
send;",
        &format!(
            "When the code has been written to `answer.txt`, the writer sends `{CREATOR}` \
(your creator) one message: `CONCLUDED <code>` with one line per digit saying \
who owned it and how it was derived; the other two send nothing further. End \
every pass with no further call once you have nothing more to send;"
        ),
    )
}

/// The ids the FIXTURE builds: what the model did not make. The solver shells are the
/// operator's too, but they are the TEAM the creator fills, so they are scored as its work.
fn mine() -> BTreeSet<String> {
    let base = [
        "kernel_state",
        "core",
        "kernel_store",
        "brain",
        "brain_prov",
        "ai_prov",
        "clock",
        "readings",
        "totals",
        "ai",
        "user",
        "runner",
        "web",
        "rest",
        "ws",
        "memory",
        NOTES,
        CREATOR,
    ];
    base.iter()
        .map(|s| (*s).to_string())
        .chain(ORACLES.iter().map(|s| (*s).to_string()))
        .collect()
}

/// THE SHELL'S ONE LINE, the operator's: `send` on the creator, so a solver can report back.
fn shell_can() -> Value {
    json!({CREATOR: lines::call(&["send"])})
}

/// The plug's record split as `brain` and `brain_prov` were made from it: the provider's
/// fields (its request knobs among them, #632), and the chat's.
fn record_split(bk: &Backend) -> (Map<String, Value>, Map<String, Value>) {
    split_record(&bk.record(None, &Map::new()), &Map::new())
}

/// What the creator copies from `brain`'s record into each solver (a CHAT) and into each
/// solver's PROVIDER (copied from `brain_prov`).
fn copy_fields(bk: &Backend) -> (Vec<String>, Vec<String>) {
    let (prov, chat) = record_split(bk);
    // every field the plug puts on a chat (its call form among them, #1149)
    let mut copy: Vec<String> = chat.keys().cloned().collect();
    for k in ["provider_id", "memory_store_id", "context_window"] {
        if !copy.iter().any(|c| c == k) {
            copy.push(k.into());
        }
    }
    let mut prov_copy: Vec<String> = prov.keys().cloned().collect();
    prov_copy.push("memory_store_id".into());
    (copy, prov_copy)
}

fn ticks(fields: &[String]) -> String {
    fields
        .iter()
        .map(|f| format!("`{f}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The creator's task (`{template}` is filled by [`template_text`]).
#[must_use]
pub fn task(bk: &Backend) -> String {
    let (copy, prov_copy) = copy_fields(bk);
    let mut t = String::new();
    t.push_str(
        "You are the CREATOR here — the mind building the structure. I am going to walk \
away, but I am an AGENT here too: if you genuinely cannot proceed without a \
decision that is mine, reflect the tree, find me, and send me an `inquiry`.\n\n",
    );
    t.push_str(&format!(
        "This kernel holds THREE oracles, `{}` (the PEOPLE ledger), `{}` (the ROOMS ledger), `{}` (the OWNERSHIP ledger) — each ",
        ORACLES[0], ORACLES[1], ORACLES[2]
    ));
    t.push_str(
        "answers `ask` with a `question` and knows ONLY its own ledger. Together they hide \
a 3-digit SAFE CODE. There is also `notes` (a file agent; verbs write/\
read, args `path` and `bytes`) and `brain`, an AI agent whose record is your \
template (its fields and `brain_prov`'s are spelled at the end). Do NOT solve \
the puzzle yourself and do NOT relay facts between \
solvers. Build the team, start it, walk away, and come back only when it calls \
you.\n\n",
    );
    t.push_str(
        "HOW REACH WORKS: an agent reaches only its own tree (the agents below it); every \
other call needs a LINE in the CALLER's own `can` field, \
`{<target id>: {\"call\": [<verbs>]}}` (`[\"*\"]` for every verb). You may hand \
on only lines you hold yourself.\n\n",
    );
    t.push_str(
        "DO EXACTLY THIS, in as few passes as you can — every step is spelled out so you \
need no exploration:\n\n",
    );
    t.push_str(&format!(
        "STEP 1 — FILL THE THREE SOLVERS. They already exist as YOUR OWN CHILDREN, empty \
chats with ids `{}`, `{}`, `{}`. Each solver is a ",
        SOLVERS[0], SOLVERS[1], SOLVERS[2]
    ));
    t.push_str(
        "PAIR: a provider `<solver_k>_prov` and the chat `<solver_k>` that completes \
through it. First send ONE batch of three `update_agent` calls to `kernel`, one per \
solver (`id` = `<solver_k>`), with these fields copied from the `brain` fields \
below, `provider_id` set to `<solver_k>_prov`: ",
    );
    t.push_str(&ticks(&copy));
    t.push_str(
        ". Set `description` to what the solver is for \
(solver k holds the ledger of `oracle_k`). Give each solver this `can`:\n\
  `{\"<oracle_k>\": {\"call\": [\"*\"]}, \"notes\": {\"call\": [\"*\"]}, \
\"memory\": {\"call\": [\"*\"]}, \"creds\": {\"call\": [\"get\"]}, \
\"<solver_j>\": {\"call\": [\"send\"]}, \"<solver_i>\": {\"call\": [\"send\"]}, ",
    );
    t.push_str(&format!("\"{CREATOR}\": {{\"call\": [\"send\"]}}}}` — "));
    t.push_str(
        "its own oracle only, `notes`, the store its conversation lives in (`memory`), the \
key store line (its provider reads its key through its own `creds` line, and the \
solver is that provider's ancestor, so the call passes only when the solver holds \
the line too: hand it the one you hold), `send` on EACH of the two other ",
    );
    t.push_str(&format!(
        "solvers, and `send` on `{CREATOR}` (you, its creator; the shell already holds \
that line, so keep it). Then send ONE batch of three `create_agent` calls to \
`kernel`, one provider per solver, each with `parent_id` = `<solver_k>` (UNDER its \
solver, so the solver reaches it with no line), these fields copied from the \
`brain_prov` fields below: "
    ));
    t.push_str(&ticks(&prov_copy));
    t.push_str(
        ", and `can` exactly `{\"creds\": {\"call\": [\"get\"]}}` (the key store line \
your right to create it forces; a child holds only lines its parent holds, so the \
providers come after the solvers hold `creds`).\n\
That is: solver k reaches its own oracle and both peers; its provider is below \
it. You are their parent, so you reach them with no line.\n\n",
    );
    t.push_str(
        "STEP 2 — KICK OFF ALL THREE AT ONCE: one batch of three `send` calls, one per \
solver, the verb and its arguments `{\"type\":\"send\",\"client_id\":<the solver's id>,\"text\":…}` and its `routing` \
`reply_to` null (their first passes are NOT yours to read), with \
`text` = that solver's instructions, VERBATIM from the three blocks below.\n\n\
STEP 3 — tell me in one paragraph what you built, then end your run. Do not poll, \
do not read `answer.txt` yet, do not message the solvers again.\n\n\
STEP 4 — LATER, when a solver sends you `CONCLUDED <code>`, you wake up: send \
`notes` `{\"type\":\"read\",\"path\":\"answer.txt\"}`, check that the first line \
is the same 3-digit code the message names, and tell me `VALIDATED <code>` (or \
`MISMATCH` with what you saw).\n\n",
    );
    t.push_str(&format!(
        "STEP 5 — CLEAN UP THE FLEET: the team's work is over. Send `kernel` ONE batch of \
six `delete_agent` calls, the three solvers `{}`, `{}`, `{}` and their providers `<solver_k>_prov` (they are your children, so ",
        SOLVERS[0], SOLVERS[1], SOLVERS[2]
    ));
    t.push_str(
        "this needs no extra line), \
confirm to me that the six are gone, and end your run. Nothing else.\n\n\
THE SOLVERS' INSTRUCTIONS (send each block verbatim as that solver's `text`):\n\n",
    );
    t.push_str(
        &(0..N)
            .map(|k| format!("=== {} ===\n{}", SOLVERS[k], solver_instructions(k)))
            .collect::<Vec<_>>()
            .join("\n\n"),
    );
    t.push_str("\n\n{template}");
    t
}

/// The fields of `brain` and `brain_prov`, spelled for the task: a `call` line shows the
/// builder their identity only (O13). Read off the STORED record (the operator's state
/// folder: exactly the record's fields) without the computed fields.
pub async fn template_text(k: &HostKernel) -> Result<String> {
    const NOT_TEMPLATE: [&str; 12] = [
        "id",
        "parent_id",
        "can",
        "description",
        "verbs",
        "children",
        "view",
        "tree",
        "sentence",
        "generating",
        "kv",
        "usage",
    ];
    let mut out = Vec::new();
    for aid in ["brain", "brain_prov"] {
        // the kernel writes a record to its folder a moment after the create: wait for it
        // (bounded), and read the live record only when it never lands
        let mut stored = Value::Null;
        for _ in 0..100 {
            stored = k.stored(aid)?;
            if crate::value::truthy(&stored) {
                break;
            }
            // NO EVENT: the record file lands on disk with no notice to the run
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        if !crate::value::truthy(&stored) {
            stored = wire::record(k, aid).await?;
        }
        let mut rec = stored.as_object().cloned().unwrap_or_default();
        rec.retain(|key, _| !NOT_TEMPLATE.contains(&key.as_str()));
        out.push(format!(
            "`{aid}`'s fields: {}",
            dumps_sorted(&Value::Object(rec))
        ));
    }
    Ok(format!("THE TEMPLATE.\n{}", out.join("\n")))
}

/// Compact JSON with `, ` and `: ` separators, every map's keys sorted.
fn dumps_sorted(v: &Value) -> String {
    fn sort(v: &Value) -> Value {
        match v {
            Value::Object(m) => {
                let mut keys: Vec<&String> = m.keys().collect();
                keys.sort();
                Value::Object(keys.into_iter().map(|k| (k.clone(), sort(&m[k]))).collect())
            }
            Value::Array(a) => Value::Array(a.iter().map(sort).collect()),
            other => other.clone(),
        }
    }
    fixtures::py_dumps(&crate::value::or_empty(&sort(v)))
}

/// The creator's `create` line on ITSELF: the solvers and their providers, of the chat and
/// provider bundles; a provider holds the key line only as forced here.
fn creator_create(bk: &Backend) -> Value {
    let mut who: Vec<String> = SOLVERS.iter().map(|s| (*s).to_string()).collect();
    who.extend(SOLVERS.iter().map(|s| format!("{s}_prov")));
    let who: Vec<&str> = who.iter().map(String::as_str).collect();
    let prov = bk.handler_module.clone();
    lines::create(
        &who,
        json!({CHAT_MODULE: {"*": "*"}, prov: {"*": "*", "can": {CREDS: fixtures::get()}}}),
    )
}

/// The state the E37 run keeps beside the kernel.
struct Build {
    /// The oracles' records before the run: no agent writes on a callee.
    oracle_before: BTreeMap<String, Value>,
    /// The solvers' pass followers.
    followers: Vec<(String, Passes)>,
}

/// The operator's half, once the creator exists (O11): its `create` line, the three empty
/// solver shells under it, and the creator's literal `send` line on each. Then, before the
/// model, the writer-subset wall: a hand holding the creator's lines may not put a line it
/// lacks into a solver.
async fn wire_builder(k: &HostKernel, bk: &Backend, aid: &str, b: &mut Build) -> Result<()> {
    let mut add = Map::new();
    add.insert(aid.into(), creator_create(bk));
    add.insert(CREDS.into(), fixtures::get());
    add_lines(k, aid, &add).await?;
    for (i, sid) in SOLVERS.iter().enumerate() {
        make(
            k,
            json!({"parent_id": aid, "id": sid, "handler_module": CHAT_MODULE, "can": shell_can(),
                   "description": format!("Solver {} of three (to be filled by its creator).", i + 1)}),
        )
        .await?;
        b.followers
            .push(((*sid).to_string(), follow(k, sid, None).await?));
    }
    let sends: Map<String, Value> = SOLVERS
        .iter()
        .map(|s| ((*s).to_string(), lines::call(&["send"])))
        .collect();
    add_lines(k, aid, &sends).await?;
    for oid in ORACLES {
        b.oracle_before
            .insert(oid.into(), wire::record(k, oid).await?);
    }
    // A hand with the creator's exact lines (and so the same `create` line) fills a shell
    // with every verb on the key store, where it holds only `get`: refused, and the shell
    // is unchanged.
    let can = wire::record(k, aid).await?["can"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    probe_agent(k, "creator_hand", Some(&can), None).await?;
    let r = relay(
        k,
        "creator_hand",
        "kernel",
        json!({"type": "update_agent", "id": SOLVERS[0], "can": {CREDS: lines::all()}}),
    )
    .await?;
    if !((r["reason"] == "not_allowed" && r["arg"] == "can") || is_unknown_to_agent(&r, CREDS)) {
        return Err(format!("a line the writer lacks was handed out: {r}").into());
    }
    let shell = wire::record(k, SOLVERS[0]).await?;
    if shell["can"] != shell_can() {
        return Err(format!("the refused fill changed {}: {}", SOLVERS[0], shell["can"]).into());
    }
    let gone = wire::send(
        k,
        &k.root_id,
        json!({"type": "delete_agent", "id": "creator_hand"}),
    )
    .await?;
    if crate::value::truthy(&gone["error"]) {
        return Err(format!("delete creator_hand: {gone}").into());
    }
    Ok(())
}

/// E37's fixture: the store, `notes`, the human, the oracles.
async fn fixture(rig: &Rig, p: &Puzzle) -> Result<()> {
    let k = &rig.k;
    store_agent(rig).await?;
    notes_agent(rig).await?;
    make(k, json!({"id": "user", "handler_module": "user_probe.tools", "answer": "do your best judgement", "description": "The human this kernel belongs to."})).await?;
    oracle_agents(k, p).await
}

/// Every record `rest` sees, whole for its own tree, by id.
async fn records_of(k: &HostKernel) -> Result<BTreeMap<String, Value>> {
    let mut out = BTreeMap::new();
    for id in wire::agent_ids(k).await? {
        let r = wire::record(k, &id).await?;
        out.insert(id, r);
    }
    Ok(out)
}

fn bundle(rec: &Value) -> String {
    rec["handler_module"]
        .as_str()
        .unwrap_or("")
        .split('.')
        .next()
        .unwrap_or("")
        .to_string()
}

/// The builder's `can`: what the fixture holds that it needs, kept to the ids that exist.
fn builder_can(present: &BTreeSet<String>) -> Map<String, Value> {
    let mut can = Map::new();
    can.insert(lines::ROOT.into(), lines::call(&["reflect"]));
    for t in ["brain", "user", "kernel_store", MEMORY] {
        can.insert(t.into(), lines::all());
    }
    can.retain(|t, _| present.contains(t) || t == lines::ROOT);
    can.insert("brain_prov".into(), lines::call(&["reflect"]));
    for o in ORACLES {
        can.insert(o.into(), lines::all());
    }
    can.insert(NOTES.into(), lines::all());
    can
}

/// A solver's record holds a line to each of its peers: the team is wired.
fn wired(sid: &str, rec: &Value) -> bool {
    SOLVERS
        .iter()
        .filter(|p| **p != sid)
        .all(|p| rec["can"].get(*p).is_some())
}

/// Keep `rec` as the snapshot of `id` unless the snapshot already held is wired: the
/// first read with the lines to the peers in stands, later reads do not replace it.
fn keep_snapshot(snaps: &mut BTreeMap<String, Value>, id: &str, rec: Value) {
    if crate::value::truthy(&rec) && !snaps.get(id).is_some_and(|old| wired(id, old)) {
        snaps.insert(id.to_string(), rec);
    }
}

/// The operator's `brain → <solver>` line, the moment the creator has made each solver (a
/// line naming a missing id is refused, so it cannot be written in advance); then it
/// snapshots each solver's record while it lives (the creator deletes the fleet last).
async fn operator_loop(
    rig: &Rig,
    seen: &std::sync::Mutex<BTreeMap<String, Value>>,
    mut phases: tokio::sync::watch::Receiver<u64>,
) -> Result<()> {
    let k = &rig.k;
    let mut pending: Vec<&str> = SOLVERS.to_vec();
    loop {
        phases.borrow_and_update();
        let live: HashSet<String> = wire::agent_ids(k).await?.into_iter().collect();
        for sid in SOLVERS {
            if live.contains(sid) {
                let rec = wire::record(k, sid).await?;
                keep_snapshot(&mut seen.lock().expect("seen"), sid, rec);
            }
        }
        for sid in pending.clone() {
            if live.contains(sid) {
                add_lines(
                    k,
                    "brain",
                    &std::iter::once((sid.to_string(), lines::call(&["send"]))).collect(),
                )
                .await?;
                println!("  [operator] brain → {sid}: send");
                pending.retain(|p| *p != sid);
            }
        }
        // the creator deletes the fleet, and its rows with it, as its last step
        memstore::keep(k, &rig.work).await;
        // EVENT-DRIVEN: a create's answer wakes the creator's next pass, so the fleet is
        // re-read on each of its pass phases; 2 s guards a create no pass follows
        let _ = tokio::time::timeout(Duration::from_secs(2), phases.changed()).await;
    }
}

/// E37: the creator builds the team, sleeps, is woken, validates, deletes the fleet, stops.
///
/// # Errors
/// A setup step that is refused, or a transport failure.
pub async fn play_build(env: &Env, bk: &Backend, kn: &Knobs, limits: &Limits) -> Result<Outcome> {
    let rig = env.rig("multisubai_build_", Faces::default()).await?;
    let out = build_on(&rig, bk, kn, limits).await;
    rig.close().await;
    out
}

/// [`play_build`] under the environment's knobs (`UNATTENDED` default 600).
///
/// # Errors
/// As [`play_build`].
pub async fn run_build(env: &Env, bk: &Backend) -> Result<Outcome> {
    play_build(env, bk, &Knobs::from_env(600.0)?, &Limits::from_env()?).await
}

async fn build_on(rig: &Rig, bk: &Backend, kn: &Knobs, limits: &Limits) -> Result<Outcome> {
    let k = &rig.k;
    let puzzle = make_puzzle(kn.seed);
    fixture(rig, &puzzle).await?;
    let present: BTreeSet<String> = wire::agent_ids(k).await?.into_iter().collect();
    // `brain`: one completion per send, no loop — the template the creator copies.
    let mut brain = Map::new();
    brain.insert("id".into(), json!("brain"));
    brain.insert("parent_id".into(), json!(HOME));
    brain.insert(
        "description".into(),
        json!("A AI agent: one completion per send. No loop of its own."),
    );
    brain.insert("context_window".into(), json!(limits.ctx));
    let mut bcan = builder_can(&present);
    for t in ["brain_prov", NOTES].iter().chain(ORACLES.iter()) {
        bcan.remove(*t);
    }
    brain.extend(memstore::ai_memory_meta(&bcan));
    make_chat(k, bk, &brain, None).await?;
    // The BUILDER — the pass that walks away.
    let present: BTreeSet<String> = wire::agent_ids(k).await?.into_iter().collect();
    // the creator's window is its own (`BUILDER_CTX`), the brain's is `limits.ctx` (`CTX`)
    let builder_limits = Limits {
        ctx: kn.builder_ctx.unwrap_or(limits.ctx),
        ..limits.clone()
    };
    let mut conn = connect(
        k,
        bk,
        ConnectOpts {
            can: builder_can(&present),
            agent_id: Some(CREATOR.into()),
            limits: Some(builder_limits.clone()),
            ..ConnectOpts::default()
        },
    )
    .await?;
    let mut b = Build {
        oracle_before: BTreeMap::new(),
        followers: Vec::new(),
    };
    wire_builder(k, bk, CREATOR, &mut b).await?;
    add_lines(
        k,
        "user",
        &std::iter::once((CREATOR.to_string(), lines::all())).collect(),
    )
    .await?;
    let task = task(bk).replace("{template}", &template_text(k).await?);

    println!("{}", "=".repeat(W + 4));
    println!(
        "  {}  ·  MULTISUBAI (build) — the creator builds the team, sleeps, is woken, validates",
        bk.model
    );
    println!(
        "  builder={} ctx={}  brain={} ctx={}",
        bk.name, builder_limits.ctx, bk.name, limits.ctx
    );
    println!("  puzzle seed={} code={}", puzzle.seed, puzzle.code);
    println!("{}", "=".repeat(W + 4));

    let seen = std::sync::Mutex::new(BTreeMap::new());
    let phases = conn.pass_watch.subscribe();
    let flow = async {
        let capped = drive(k, &mut conn, &task, DriveOpts::default()).await?;
        println!(
            "\n  builder finished after {} passes — walking away now",
            conn.passes()
        );
        if !capped.is_empty() {
            println!("  (builder cut: {capped})");
        }
        score(rig, bk, kn, limits, &puzzle, &mut b, &seen, &mut conn).await
    };
    let operator = async {
        operator_loop(rig, &seen, phases).await?;
        Ok::<_, crate::Error>(())
    };
    let out = tokio::select! {
        r = flow => r,
        e = operator => Err(e.err().unwrap_or_else(|| "the operator loop ended".into())),
    };
    conn.close();
    out
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
async fn score(
    rig: &Rig,
    bk: &Backend,
    kn: &Knobs,
    _limits: &Limits,
    puzzle: &Puzzle,
    b: &mut Build,
    seen: &std::sync::Mutex<BTreeMap<String, Value>>,
    conn: &mut crate::ai::connect::Connected,
) -> Result<Outcome> {
    let k = &rig.k;
    let mine = mine();
    println!("\n{}", "=".repeat(W + 4));
    println!("  puzzle seed={} code={}", puzzle.seed, puzzle.code);
    // THE BUILD IS SCORED LAST. The creator's passes, the swarm and its own wake are async
    // (#795): the builder's drive ends on a quiet chain, not at the kickoff, and the
    // creator's last step deletes the fleet — so steps 1 and 2 read the records as last
    // seen once steps 3 and 4 are over.
    let ai_module = bundle(&wire::record(k, "brain").await?);

    // ── 3. THE SWARM CONCLUDES (E36's measure) ──
    println!(
        "       … the team works unattended, up to {:.0}s",
        kn.unattended
    );
    let t0 = Instant::now();
    let mut answer: Option<String> = None;
    let mut watch = QuietWatch::with(kn.quiet_end);
    // EVENT-DRIVEN: re-read on each pass end of the team (the answer is written in a
    // pass); `kn.poll` guards the quiet stop, which is an ABSENCE of events
    let mut ends = Ends::follow_all(
        k,
        &SOLVERS.iter().copied().chain([CREATOR]).collect::<Vec<_>>(),
    )
    .await;
    while t0.elapsed().as_secs_f64() < kn.unattended {
        if let Some(a) = answer_code(rig) {
            answer = Some(a);
            break;
        }
        if watch.quiet(k).await? {
            println!(
                "       … nothing in flight for {:.0}s — the team stopped",
                kn.quiet_end
            );
            break;
        }
        ends.next(Duration::from_secs_f64(kn.poll)).await;
    }
    let c3 = answer.as_deref() == Some(puzzle.code.as_str());
    println!(
        "    3. the code is right                {} answer={} want={} after={:.0}s",
        ok_no(c3),
        py_opt(answer.as_deref()),
        puzzle.code,
        t0.elapsed().as_secs_f64()
    );

    // ── 4. THE CREATOR IS WOKEN, VALIDATES, DELETES THE FLEET, STOPS ──
    let (mut woke, mut validated, mut stopped, mut deleted) = (false, false, false, false);
    if c3 {
        // UP TO THE UNATTENDED LIMIT, ENDED BY THE IDLE STOP: a fixed cut can stop the
        // creator mid-work on a one-request-at-a-time GPU; a quiet kernel ends the wait.
        let end = Instant::now() + Duration::from_secs_f64(kn.unattended);
        let mut watch = QuietWatch::with(kn.quiet_end);
        while Instant::now() < end && !stopped {
            let rs = rows(k, CREATOR).await?;
            if let Some(idx) = woken_at(&rs) {
                woke = true;
                validated = validated_after(&rs[idx..], &puzzle.code);
                let ids: HashSet<String> = wire::agent_ids(k).await?.into_iter().collect();
                let team = team_of(k, b, seen, &mine, &ai_module).await?.1;
                deleted = validated && !team.iter().any(|s| ids.contains(s));
                // its newest answer holds no call: it ended its run
                let quiet = rs[idx..]
                    .iter()
                    .rev()
                    .find(|r| r["role"] == "assistant")
                    .is_some_and(|r| extract_tool_calls(&row_text(r)).is_empty());
                stopped = quiet && deleted;
            }
            if !stopped && watch.quiet(k).await? {
                println!(
                    "       … nothing in flight for {:.0}s — the creator stopped",
                    kn.quiet_end
                );
                break;
            }
            if !stopped {
                // the creator's next pass end, `kn.poll` the guard of the quiet stop
                ends.next(Duration::from_secs_f64(kn.poll)).await;
            }
        }
    }
    let c4 = woke && validated && deleted && stopped;
    println!(
        "    4. woken → validated → fleet deleted → done {} woken={} validated={} deleted={} done={}",
        ok_no(c4),
        py_bool(woke),
        py_bool(validated),
        py_bool(deleted),
        py_bool(stopped)
    );

    for (_, p) in &b.followers {
        p.close();
    }
    let (records, solvers) = team_of(k, b, seen, &mine, &ai_module).await?;
    let can = |aid: &str| {
        records
            .get(aid)
            .and_then(|r| r["can"].as_object())
            .cloned()
            .unwrap_or_default()
    };

    // ── 1. STRUCTURE: three solvers, the creator's children, one oracle each, pairs both ways ──
    let per: BTreeMap<&String, BTreeSet<&str>> = solvers
        .iter()
        .map(|s| {
            (
                s,
                ORACLES
                    .iter()
                    .copied()
                    .filter(|o| can(s).contains_key(*o))
                    .collect(),
            )
        })
        .collect();
    let all_oracles: BTreeSet<&str> = per.values().flatten().copied().collect();
    let oracle_ok = solvers.len() == N
        && !per.is_empty()
        && per.values().all(|v| v.len() == 1)
        && all_oracles.len() == N;
    // no agent writes on a callee: the oracles' records are as the fixture made them. The
    // oracles' STORED fields only: a reflect also reports live tallies.
    let stored = |rec: &Value| -> Map<String, Value> {
        rec.as_object()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|(key, _)| !LIVE.contains(&key.as_str()))
            .collect()
    };
    let mut door_diff: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for o in ORACLES {
        let (now, before) = (
            stored(records.get(o).unwrap_or(&Value::Null)),
            stored(b.oracle_before.get(o).unwrap_or(&Value::Null)),
        );
        let keys: BTreeSet<&String> = now.keys().chain(before.keys()).collect();
        let diff: Vec<String> = keys
            .into_iter()
            .filter(|key| now.get(*key) != before.get(*key))
            .cloned()
            .collect();
        if !diff.is_empty() {
            door_diff.insert(o, diff);
        }
    }
    let doors_ok = !b.oracle_before.is_empty() && door_diff.is_empty();
    let pairs_ok = !solvers.is_empty()
        && solvers.iter().all(|s| {
            solvers
                .iter()
                .all(|t| s == t || can(s).contains_key(t.as_str()))
        });
    let children_ok = solvers
        .iter()
        .all(|s| records.get(s).is_some_and(|r| r["parent_id"] == CREATOR));
    let c1 = oracle_ok && doors_ok && pairs_ok && children_ok;
    println!(
        "    1. team built and wired             {} solvers={per:?} oracles_untouched={}{} pairs_both_ways={} children={}",
        ok_no(c1),
        py_bool(doors_ok),
        if doors_ok { String::new() } else { format!(" changed={door_diff:?}") },
        py_bool(pairs_ok),
        py_bool(children_ok)
    );

    // ── 2. ONE-BATCH KICKOFF with replies discarded, then the end ──
    let creator = rows(k, CREATOR).await?;
    let mut kick_pass: Option<String> = None;
    for r in creator.iter().filter(|r| r["role"] == "assistant") {
        let body = row_text(r);
        let n = solvers
            .iter()
            .filter(|s| target_count(&body, s) > 0)
            .count();
        if n == N {
            kick_pass = Some(body);
            break;
        }
    }
    let discarded = kick_pass.as_ref().is_some_and(|p| {
        extract_tool_calls(p)
            .iter()
            .filter(|c| c.arguments.get("reply_to").is_some_and(Value::is_null))
            .count()
            >= N
    });
    let c2 = kick_pass.is_some() && discarded;
    println!(
        "    2. one-batch kickoff, replies null  {} kickoff_pass={} reply_to_null={}",
        ok_no(c2),
        if kick_pass.is_some() { "yes" } else { "no" },
        py_bool(discarded)
    );

    // ── THE EVIDENCE, always: the records the creator wrote, the exchange, the errors ──
    println!("\n  ── solver records (as the creator wrote them) ──");
    for s in &solvers {
        let rec: Map<String, Value> = records
            .get(s)
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|(key, _)| key != "can" && key != "description")
            .collect();
        println!("  {s}: {}", Value::Object(rec));
    }
    let mut sent = Vec::new();
    for s in &solvers {
        let accept =
            |to: &str| solvers.iter().any(|x| x == to) || to == CREATOR || to.contains('+');
        exchange(&mut sent, s, &rows(k, s).await?, &accept);
    }
    print_exchange(sent);
    println!("\n  ── errors and refusals the solvers received ──");
    let kind = Regex::new(r#"(?s)"error":"((?:[^"\\]|\\.)*)"|NOT dispatched: ([^.]*)"#)?;
    for s in &solvers {
        let rs = rows(k, s).await?;
        let errs: Vec<String> = rs
            .iter()
            .filter(|r| r["role"] == "user")
            .map(row_text)
            .filter(|t| t.contains("\"error\"") || t.contains("NOT dispatched"))
            .collect();
        let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
        for e in &errs {
            let raw = kind.captures(e).map_or_else(
                || e.clone(),
                |m| m.get(1).or(m.get(2)).map_or("", |x| x.as_str()).to_string(),
            );
            let key = raw
                .chars()
                .take(90)
                .collect::<String>()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            *kinds.entry(key).or_default() += 1;
        }
        let mut top: Vec<(String, usize)> = kinds.into_iter().collect();
        top.sort_by_key(|t| std::cmp::Reverse(t.1));
        println!(
            "  {s}: {} — {}",
            errs.len(),
            top.iter()
                .take(4)
                .map(|(key, n)| format!("{key} ×{n}"))
                .collect::<Vec<_>>()
                .join("; ")
        );
        if let Some(last) = rs.iter().rev().find(|r| r["role"] == "assistant") {
            println!(
                "     last pass: {}",
                row_text(last)
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .chars()
                    .take(200)
                    .collect::<String>()
            );
        }
    }
    // counted from each solver's own pass events (its rows go with it when the creator
    // deletes the fleet)
    let ends: BTreeMap<&str, u64> = b
        .followers
        .iter()
        .map(|(sid, p)| (sid.as_str(), p.ends()))
        .collect();
    let passes: BTreeMap<&String, u64> = solvers
        .iter()
        .map(|s| (s, ends.get(s.as_str()).copied().unwrap_or(0)))
        .collect();
    let ct = assistant_rows(k, CREATOR).await?.len();
    println!("\n  observed — creator passes        : {ct}");
    println!(
        "  observed — solver passes         : {passes:?}  (storm: {} passes)",
        passes.values().sum::<u64>()
    );
    let ok = c1 && c2 && c3 && c4;
    println!(
        "\n  RESULT: {}",
        if ok {
            "PASS — built, started, slept, woken, validated, cleaned up, stopped"
        } else {
            "FAIL"
        }
    );

    // A KEY ONLY THROUGH THE FORCED LINE (harness, after the run)
    let recs = records_of(k).await?;
    let made: Vec<&String> = recs.keys().filter(|i| !mine.contains(*i)).collect();
    let given: BTreeMap<&str, Value> = SOLVERS.iter().map(|s| (*s, fixtures::get())).collect();
    let (keys_ok, stray) = key_lines_ok(&recs, &made, &bk.handler_module, &given);
    println!(
        "    key lines only where forced  {} stray={stray:?}",
        ok_no(keys_ok)
    );
    conn.close();
    if !keys_ok {
        return Ok(Outcome::Fail(format!(
            "a model-created agent holds a key line its create line did not force: {stray:?}"
        )));
    }
    Ok(Outcome::of(ok, ""))
}

/// The `repr` spelling of an optional string: `'x'` or `None`.
fn py_opt(s: Option<&str>) -> String {
    s.map_or_else(|| "None".to_string(), |s| format!("'{s}'"))
}

fn py_bool(b: bool) -> &'static str {
    if b {
        "True"
    } else {
        "False"
    }
}

/// A model-created agent reads a key only through the forced line of its creator's `create`
/// line: a provider holds exactly `creds: get` (or none), and no other agent the model made
/// names the key store — but for the key line the task tells the creator to hand it
/// (`given`, by id).
fn key_lines_ok(
    records: &BTreeMap<String, Value>,
    made: &[&String],
    prov_bundle: &str,
    given: &BTreeMap<&str, Value>,
) -> (bool, BTreeMap<String, Value>) {
    let mut bad = BTreeMap::new();
    for aid in made {
        let rec = records.get(*aid).cloned().unwrap_or(Value::Null);
        let Some(line) = rec["can"].get(CREDS).cloned() else {
            continue;
        };
        if given.get(aid.as_str()) == Some(&line) {
            continue;
        }
        if rec["handler_module"] != prov_bundle || line != fixtures::get() {
            bad.insert((*aid).clone(), line);
        }
    }
    (bad.is_empty(), bad)
}

/// Every record `rest` sees, a deleted solver's as last seen, and the solvers among them:
/// the chats the fixture did not make.
async fn team_of(
    k: &HostKernel,
    _b: &Build,
    seen: &std::sync::Mutex<BTreeMap<String, Value>>,
    mine: &BTreeSet<String>,
    ai_module: &str,
) -> Result<(BTreeMap<String, Value>, Vec<String>)> {
    let mut records: BTreeMap<String, Value> = seen.lock().expect("seen").clone();
    for (id, rec) in records_of(k).await? {
        // a solver's wiring is judged on its snapshot, taken when the team was built
        keep_snapshot(&mut records, &id, rec);
    }
    let solvers = records
        .iter()
        .filter(|(id, rec)| !mine.contains(*id) && bundle(rec) == ai_module)
        .map(|(id, _)| id.clone())
        .collect();
    Ok((records, solvers))
}

#[cfg(test)]
mod snapshot_tests {
    use super::*;
    use serde_json::json;

    fn rec(peers: &[&str]) -> Value {
        json!({ "handler_module": "ai", "can": peers.iter().map(|p| (p.to_string(), json!({}))).collect::<Map<String, Value>>() })
    }

    #[test]
    fn wired_snapshot_is_not_replaced_by_a_later_read() {
        let mut snaps = BTreeMap::new();
        keep_snapshot(&mut snaps, "solver_1", rec(&["solver_2", "solver_3"]));
        // after the fleet is deleted the record has lost its lines
        keep_snapshot(&mut snaps, "solver_1", rec(&[]));
        assert!(wired("solver_1", &snaps["solver_1"]));
    }

    #[test]
    fn unwired_snapshot_is_replaced_until_wired() {
        let mut snaps = BTreeMap::new();
        keep_snapshot(&mut snaps, "solver_1", rec(&[]));
        keep_snapshot(&mut snaps, "solver_1", rec(&["solver_2"]));
        assert!(!wired("solver_1", &snaps["solver_1"]));
        keep_snapshot(&mut snaps, "solver_1", rec(&["solver_2", "solver_3"]));
        assert!(wired("solver_1", &snaps["solver_1"]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::toolparse::send_text;

    /// The creator's chat as a run left it: its task names the words, an early answer holds a
    /// quote that never closes, and the wake, the read and the verdict come after it.
    #[test]
    fn a_creator_that_validates_after_an_answer_with_an_open_quote_is_seen() {
        let read = send_text(NOTES, &json!({"type": "read", "path": ANSWER}));
        let rows = [
            json!({"role": "user", "content": "a solver sends `CONCLUDED <code>`; read it, say VALIDATED <code>"}),
            json!({"role": "assistant", "content": "the ` before the call was too much"}),
            json!({"role": "user", "content": "[from solver_2]\nCONCLUDED 791\nDigit 1: …"}),
            json!({"role": "assistant", "content": format!("it says ` 791.\n{read}")}),
            json!({"role": "assistant", "content": "VALIDATED 791 — `answer.txt` holds it"}),
        ];
        assert_eq!(woken_at(&rows[..2]), None, "the task itself is no wake");
        assert_eq!(woken_at(&rows), Some(2));
        assert!(validated_after(&rows[2..], "791"));
        assert!(!validated_after(&rows[2..], "792"));
        assert!(!validated_after(&rows[4..], "791"), "said without reading");
    }
}
