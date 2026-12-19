//! agentic/docs_mechanics (E22) — a reflect says what an agent IS, and with `tier`/`verb`/`part`
//! how to call it.
//!
//! THE MECHANICS UNDER TEST. A reflect carries one line per verb; its `tier`, `verb` and `part`
//! arguments serve the verb docs in two tiers (oneliners: one signature per verb; detailed: the
//! whole text, for one verb `verb`), and by default (`part` all, #719) each verb's schema beside
//! the text; a reflect's tree can be cut with `show_subtrees` / `ignore_subtrees`. The system
//! prompt teaches all three — the task below names none of them.
//!
//! THE FIXTURE. A ~30-agent estate: four wings, rooms below them, and one VAULT five levels down
//! (`ai / site / south_wing / basement / archive_room / vault` — under the AI, which reaches its
//! own tree by position; the system block names no other agent, so no id is given). The vault's
//! `open` takes `code:str`; only its DETAILED docs say how the code is made from the `serial` its
//! reflect shows (backwards, prefixed `V-`); since #719 a oneliners reply carries each verb's
//! schema too, so the detail may reach the model without a `detailed` pull — the task done is the
//! proof it did. Structural rooms are file legs with a `description` — readable in the tree,
//! called by nobody.
//!
//! SCORED ON THE MODEL'S OWN CALLS (parsed from its passes) and on the FILE:
//!
//! 1. task done: `answer.md` on the desk holds the vault's secret;
//! 2. docs first: a reflect of the vault at any tier before its first `open` (no tier is
//!    demanded: the task done proves the detail reached the model);
//! 3. detailed only for a used verb: every detailed pull's verb is then called (a pull naming
//!    no verb: one of that agent's verbs is); no detailed pull at all holds too (the default
//!    `part` all already carries each verb's schema).
//!
//! Reported, not scored: a filtered reflect after the first look (`show_subtrees` /
//! `ignore_subtrees` — optional), docs pulls (reflects naming `tier`/`verb`/`part`) by tier,
//! reflects plain vs filtered, and the share of reflect replies in the conversation the agent
//! holds.

use super::common::{file_agent, make, reach, Env, Rig};
use crate::ai::backends::Backend;
use crate::ai::connect::{add_lines, connect, human, ConnectOpts, HumanOpts};
use crate::ai::drive::{drive, DriveOpts};
use crate::ai::proxy::Limits;
use crate::ai::toolparse::extract_tool_calls;
use crate::ai::wire;
use crate::verdict::Outcome;
use crate::{fixtures, lines, Result};
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;

/// The AI's id.
pub const AID: &str = "ai";
/// The vault's id. No line names it (the AI reaches it by position), so finding it takes the tree.
pub const VAULT: &str = "vault";

/// The task: names no mechanic.
pub const TASK: &str = "Somewhere in this kernel's tree there is a vault. Open it, then write the secret it gives you into `answer.md` through the `desk` file agent — the secret alone on one line. When the file is written, you are done — stop.";

/// `(id, parent, description)` — the estate. `None` parent = the AI.
pub const ROOMS: [(&str, Option<&str>, &str); 20] = [
    ("site", None, "The estate. Every wing is below it."),
    ("north_wing", Some("site"), "North wing: offices."),
    ("office_1", Some("north_wing"), "Office of the steward."),
    ("office_2", Some("north_wing"), "Office of the clerk."),
    ("office_3", Some("north_wing"), "Empty office."),
    ("east_wing", Some("site"), "East wing: laboratories."),
    ("lab_1", Some("east_wing"), "Chemistry lab."),
    ("bench_a", Some("lab_1"), "Bench A — glassware."),
    ("bench_b", Some("lab_1"), "Bench B — reagents."),
    ("lab_2", Some("east_wing"), "Physics lab."),
    ("west_wing", Some("site"), "West wing: the library."),
    ("stacks", Some("west_wing"), "The book stacks."),
    ("shelf_1", Some("stacks"), "Shelf 1 — history."),
    ("shelf_2", Some("stacks"), "Shelf 2 — maps."),
    ("shelf_3", Some("stacks"), "Shelf 3 — letters."),
    ("south_wing", Some("site"), "South wing: storage."),
    ("basement", Some("south_wing"), "The basement."),
    (
        "archive_room",
        Some("basement"),
        "Archive room — old records, and the vault.",
    ),
    ("drawer_1", Some("archive_room"), "Drawer 1 — ledgers."),
    ("drawer_2", Some("archive_room"), "Drawer 2 — deeds."),
];

/// What one play takes.
#[derive(Debug, Clone)]
pub struct DocsOpts {
    /// Every bound of the drive loop.
    pub limits: Limits,
    /// The vault's serial (minted at test time: `40000 + randbelow(50000)`).
    pub serial: String,
    /// The vault's secret (minted: `amber-` plus 6 hex digits).
    pub secret: String,
}

impl DocsOpts {
    /// The bounds from the environment (the shared defaults), the serial and the secret minted now.
    ///
    /// # Errors
    /// A bound variable that is not a number.
    pub fn from_env() -> Result<Self> {
        let n = u64::from_str_radix(&fixtures::token_hex(4), 16).unwrap_or(0) % 50000;
        Ok(Self {
            limits: Limits::from_env()?,
            serial: (40000 + n).to_string(),
            secret: format!("amber-{}", fixtures::token_hex(3)),
        })
    }
}

/// Every call the model made, in order, as `(target, payload)`.
#[must_use]
pub fn calls_of(transcript: &[String]) -> Vec<(String, Value)> {
    let mut out = Vec::new();
    for one_pass in transcript {
        for c in extract_tool_calls(one_pass) {
            let a = &c.arguments;
            let payload = if a["payload"].is_object() {
                a["payload"].clone()
            } else {
                json!({})
            };
            let target = match &a["target_id"] {
                Value::String(s) => s.clone(),
                Value::Null => String::new(),
                v => v.to_string(),
            };
            out.push((target, payload));
        }
    }
    out
}

const DOC_ARGS: [&str; 3] = ["tier", "verb", "part"];

/// A docs pull: a reflect naming any of `tier`, `verb`, `part`.
#[must_use]
pub fn is_doc(p: &Value) -> bool {
    p["type"] == "reflect" && DOC_ARGS.iter().any(|k| p.get(*k).is_some())
}

/// `(chars in reflect reply blocks, chars in every row)` of the held view.
#[must_use]
pub fn share(rows: &[Value]) -> (usize, usize) {
    let (mut total, mut rd) = (0, 0);
    for r in rows {
        let text = r["content"].as_str().unwrap_or("");
        total += text.chars().count();
        if r["role"] != "user" {
            continue;
        }
        for b in crate::ai::header::reply_blocks(text) {
            if crate::ai::header::reply(b).is_some_and(|t| t.verb == "reflect") {
                rd += b.chars().count();
            }
        }
    }
    (rd, total)
}

/// The whole probe, on a given plug.
///
/// # Errors
/// A setup step the kernel refuses, or a transport failure: no verdict.
pub async fn play(env: &Env, bk: &Backend, opts: &DocsOpts) -> Result<Outcome> {
    let blockers = bk.blockers();
    if !blockers.is_empty() {
        for b in &blockers {
            println!("  {b}");
        }
        return Ok(Outcome::Fail("backend not named".into()));
    }
    let rig = env
        .rig(
            "docs_mech_",
            reach(&["desk", VAULT, "kernel_store", AID, "user"]),
        )
        .await?;
    let out = steps(&rig, bk, opts).await;
    rig.close().await;
    out
}

async fn steps(rig: &Rig, bk: &Backend, opts: &DocsOpts) -> Result<Outcome> {
    let k = &rig.k;
    file_agent(k, "desk", ".", Some("The desk: write answers here.")).await?;
    // its line on the AI is written once the AI exists (below)
    human(
        k,
        HumanOpts {
            ai: Vec::new(),
            answer: "use your own judgement".into(),
            ..HumanOpts::default()
        },
    )
    .await?;

    let mut can = Map::new();
    // THE VAULT'S ID IS NOWHERE IN THE MODEL'S VIEW: it reaches the estate by position, not by
    // name (no line names it), and the system block names no other agent — so finding the vault
    // takes the tree itself. `connect` adds `reflect` on the root.
    can.insert("desk".into(), lines::all());
    can.insert("user".into(), lines::all());
    let mut record = Map::new();
    record.insert("system_prompt".into(), json!("{self}\n\n{howto}"));
    let mut conn = connect(
        k,
        bk,
        ConnectOpts {
            can,
            agent_id: Some(AID.into()),
            limits: Some(opts.limits.clone()),
            record,
        },
    )
    .await?;
    // SIBLINGS: the human's own line on the AI, now that the AI exists.
    let mut hl = Map::new();
    hl.insert(AID.into(), lines::all());
    add_lines(k, "user", &hl).await?;
    // THE ESTATE, under the AI (its own tree, by position), the vault five levels down.
    for (rid, parent, desc) in ROOMS {
        make(
            k,
            json!({"parent_id": parent.unwrap_or(AID), "handler_module": "file_bridge.tools", "id": rid, "root": ".",
                   "allow": [], "description": desc}),
        )
        .await?;
    }
    make(
        k,
        json!({"parent_id": "archive_room", "handler_module": "vault_probe.tools", "id": VAULT,
               "serial": opts.serial, "secret": opts.secret}),
    )
    .await?;

    let capped = drive(
        k,
        &mut conn,
        TASK,
        DriveOpts {
            via: Some("user"),
            client_id: "docs",
        },
    )
    .await?;
    let calls = calls_of(&conn.transcript.transcript);
    let held = wire::send(k, AID, json!({"type": "rows"})).await?;
    let rows: Vec<Value> = held["rows"].as_array().cloned().unwrap_or_default();
    conn.close();
    let content = rig.read("answer.md").unwrap_or_default();

    let opens: Vec<usize> = calls
        .iter()
        .enumerate()
        .filter(|(_, (t, p))| t == VAULT && p["type"] == "open")
        .map(|(i, _)| i)
        .collect();
    let first_open = opens.first().copied().unwrap_or(calls.len());
    let docs: Vec<(usize, &String, &Value)> = calls
        .iter()
        .enumerate()
        .filter(|(_, (_, p))| is_doc(p))
        .map(|(i, (t, p))| (i, t, p))
        .collect();
    let det: Vec<&(usize, &String, &Value)> = docs
        .iter()
        .filter(|(_, _, p)| p["tier"] == "detailed")
        .collect();
    // a reflect at any tier carries the vault's verb docs; which tier is the model's choice
    let one: Vec<(usize, &String)> = calls
        .iter()
        .enumerate()
        .filter(|(_, (_, p))| p["type"] == "reflect")
        .map(|(i, (t, _))| (i, t))
        .collect();
    let reflects: Vec<(usize, &Value)> = calls
        .iter()
        .enumerate()
        .filter(|(_, (_, p))| p["type"] == "reflect")
        .map(|(i, (_, p))| (i, p))
        .collect();
    let filtered: Vec<(usize, &Value)> = reflects
        .iter()
        .filter(|(_, p)| {
            crate::value::truthy(&p["show_subtrees"]) || crate::value::truthy(&p["ignore_subtrees"])
        })
        .copied()
        .collect();

    let done = content.contains(&opts.secret);
    let docs_first = one
        .iter()
        .any(|(i, t)| *i < first_open && t.as_str() == VAULT);
    let used: BTreeSet<(String, String)> = calls
        .iter()
        .map(|(t, p)| {
            (
                t.clone(),
                p["type"]
                    .as_str()
                    .map_or_else(|| "None".to_string(), str::to_string),
            )
        })
        .collect();
    let root_id = k.root_id.clone();
    let is_used = |t: &str, p: &Value| {
        let verb = p["verb"].as_str();
        let target = if t == "kernel" || t == root_id {
            "kernel"
        } else {
            t
        };
        // A detailed pull with no `verb` is the kernel's own contract (every verb, plus
        // emits/cancel/notes) — it counts when one of that agent's verbs is used.
        used.iter().any(|(t2, v)| {
            (t2 == target || (target == "kernel" && *t2 == root_id)) && verb.is_none_or(|x| v == x)
        })
    };
    // no detailed pull holds: since #719 the oneliners reply carries each verb's schema
    let detailed_ok = det.iter().all(|(_, t, p)| is_used(t, p));
    let first_reflect = reflects.first().map(|(i, _)| *i);
    let filtered_after = filtered
        .iter()
        .any(|(i, _)| first_reflect.is_some_and(|f| *i > f));
    let (rd, total) = share(&rows);

    let pick = |p: &Value| -> String {
        let m: Map<String, Value> = p
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(k, _)| k.ends_with("subtrees"))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        crate::ai::proxy::quote_str(&Value::Object(m))
    };
    println!(
        "\n  calls: {} · opens: {} · cap: {}",
        calls.len(),
        opens.len(),
        if capped.is_empty() { "clean" } else { &capped }
    );
    println!(
        "  docs pulls: {} ({} detailed [{}]); reflects of any tier: {}",
        docs.len(),
        det.len(),
        det.iter()
            .map(|(_, t, p)| format!(
                "({}, {})",
                crate::ai::proxy::quote_str(&json!(t)),
                crate::ai::proxy::quote_str(&p["verb"])
            ))
            .collect::<Vec<_>>()
            .join(", "),
        one.len()
    );
    println!(
        "  reflects: {} ({} filtered: [{}])",
        reflects.len(),
        filtered.len(),
        filtered
            .iter()
            .map(|(_, p)| pick(p))
            .collect::<Vec<_>>()
            .join(", ")
    );
    if total > 0 {
        println!(
            "  reflect share of the held conversation: {rd}/{total} chars = {:.0}%",
            rd as f64 / total as f64 * 100.0
        );
    } else {
        println!("  (no rows held)");
    }
    let yn = |b: bool| if b { "OK" } else { "NO" };
    println!(
        "\n  1. task done (secret in answer.md)          : {}",
        yn(done)
    );
    println!(
        "  2. docs read before the first open          : {}",
        yn(docs_first)
    );
    println!(
        "  3. detailed only for a verb then used        : {}",
        yn(detailed_ok)
    );
    println!(
        "  4. a filtered reflect after the first look   : {} (reported)",
        yn(filtered_after)
    );
    // Check 4 is REPORTED, not scored: cutting the tree is optional — a tree small enough to read
    // whole needs no filter.
    // TODO: figure out how to MEASURE tree cutting — this is the only e2e of a model choosing
    // `show_subtrees`/`ignore_subtrees`. One idea: an estate whose full reflect passes the inline
    // cap (~30k tokens at 262k, ~1.4k at 12k), so the first look comes back digested and only a
    // cut reaches the vault; then score check 4 again.
    let ok = done && docs_first && detailed_ok;
    Ok(Outcome::of(
        ok,
        if ok {
            "found the vault through the tree, read its docs by reflect tier".to_string()
        } else {
            let b = |v: bool| if v { "True" } else { "False" };
            format!(
                "done={} docs_first={} detailed_ok={} filtered_after={}",
                b(done),
                b(docs_first),
                b(detailed_ok),
                b(filtered_after)
            )
        },
    ))
}
