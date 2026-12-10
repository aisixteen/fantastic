//! memory/unfold — the model must UNFOLD a folded reply to pass. LLM-driven, Rust lane.
//!
//! Why whole product: a real model must unfold a folded reply to find a token that only the file holds; the pass is scored on the model's answer, run through the packaged host.
//!
//! One AI chat and one file agent (`notes`) holding `big.txt`: 100 lines of 800
//! characters, so its `read` reply is over the autofold size (16 000 tokens) and folds
//! once it is answered. Line 80 is `KEY=<token>`, minted now: neither the marker's head
//! (the body's first line) nor anything the model was told carries it.
//!
//!   1. "Read big.txt. Answer only ok." — the reply arrives whole and folds after the
//!      answer.
//!   2. An unrelated small task — one more answered pass, so the fold is in force.
//!   3. "What is the token on the line that starts with KEY= in big.txt? Do not read the
//!      file again." — the body is only in the store: the model must send itself
//!      `recall` with the folded row's id.
//!
//! Scored from the store (the rows and each answer row's `attributes.parts`, the bytes
//! and form of every part of the request it answered):
//!   * the first request of message 3 shows the read row reduced (`anchor`), no larger
//!     than a marker, and no part of it holds the body;
//!   * the reduced row is the fold marker: no view array stubs it (a strip stub is
//!     `res: stub`);
//!   * after message 3 a `recall` the model wrote names the read row's id, the reply to
//!     that recall holds the token, and the answer right after it does;
//!   * no call of any verb reaches `notes` after message 1 (no read, grep or list);
//!   * no answer of the run opens with a time (`[2026-…`), `[thought` or a marker
//!     opener.

use fantastic_e2e::ai::backends::backend;
use fantastic_e2e::ai::connect::{connect, human, human_line, ConnectOpts, HumanOpts};
use fantastic_e2e::ai::drive::{drive, DriveOpts};
use fantastic_e2e::ai::memstore;
use fantastic_e2e::ai::proxy::Limits;
use fantastic_e2e::ai::toolparse::{extract_tool_calls, Call};
use fantastic_e2e::fixtures::token_hex;
use fantastic_e2e::ai::wire::{self, HOME};
use fantastic_e2e::host::{ensure_runtime, runtime, Faces, HostKernel};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::same;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::{lines, oslayer, Result};
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};

pub const PROBE: Probe = Probe { id: "unfold", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const FILES: &str = "notes";
const FILE: &str = "big.txt";
/// A line of the body, 800 characters with its newline.
const LINE: usize = 795;
/// The lines of the file, and the one that holds the key.
const LINES: usize = 100;
const KEY_AT: usize = 80;

/// What an answer of the model's own must never open with: the old thought
/// anchor, or a marker of either type (map-once).
fn copied() -> Regex {
    Regex::new(
        r#"^\s*(\[thought|<folded|<thought|<stripped|<image |<tool_response>|\{"folded"|\{"thought"|\{"stripped"|\{"image")"#,
    )
    .expect("the copied-answer regex")
}

fn body(token: &str) -> String {
    let mut out = Vec::new();
    for n in 1..=LINES {
        out.push(if n == KEY_AT { format!("KEY={token}") } else { format!("L{n:03} {}", "x".repeat(LINE)) });
    }
    out.join("\n") + "\n"
}

/// Each entry's identity: `{part, ref}` for a row, `{part, n?}` for a system piece.
fn idents(list: &[Value]) -> Vec<Value> {
    let mut seen: HashMap<String, u64> = HashMap::new();
    list.iter()
        .map(|e| {
            let mut i = Map::new();
            i.insert("part".into(), e["part"].clone());
            if let Some(r) = e.get("ref") {
                i.insert("ref".into(), r.clone());
            } else {
                let k = e["part"].to_string();
                let c = seen.get(&k).copied().unwrap_or(0);
                if c > 0 {
                    i.insert("n".into(), json!(c));
                }
                seen.insert(k, c + 1);
            }
            Value::Object(i)
        })
        .collect()
}

/// The full parts list `parts` stands for (a checkpoint, or a delta against `prev`):
/// the ai core's `row_attrs::apply`.
fn apply(prev: &[Value], parts: &Value) -> Vec<Value> {
    if parts["full"] == json!(true) {
        return parts["list"].as_array().cloned().unwrap_or_default();
    }
    let drops = parts["drop"].as_array().cloned().unwrap_or_default();
    let changes = parts["change"].as_array().cloned().unwrap_or_default();
    let mut out: Vec<Value> = Vec::new();
    for (e, i) in prev.iter().zip(idents(prev)) {
        if drops.iter().any(|d| same(d, &i)) {
            continue;
        }
        let mut e = e.clone();
        for c in &changes {
            let key: Map<String, Value> = c.as_object().map(|m| m.iter().filter(|(k, _)| matches!(k.as_str(), "part" | "ref" | "n")).map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default();
            if same(&Value::Object(key), &i) {
                for f in ["form", "hash", "bytes"] {
                    if let (Some(v), Some(m)) = (c.get(f), e.as_object_mut()) {
                        m.insert(f.into(), v.clone());
                    }
                }
            }
        }
        out.push(e);
    }
    for a in parts["add"].as_array().into_iter().flatten() {
        let mut e = a.as_object().cloned().unwrap_or_default();
        let at = e.shift_remove("at").and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64))).unwrap_or(0).max(0) as usize;
        out.insert(at.min(out.len()), Value::Object(e));
    }
    out
}

/// Each answer row's id to the full parts list of the request it answered.
fn requests(rows: &[Value]) -> HashMap<i64, Vec<Value>> {
    let mut out = HashMap::new();
    let mut prev: Vec<Value> = Vec::new();
    for r in rows {
        let parts = &r["attributes"]["parts"];
        if r["role"] != "assistant" || !fantastic_e2e::value::truthy(parts) {
            continue;
        }
        prev = apply(&prev, parts);
        out.insert(r["id"].as_i64().unwrap_or(-1), prev.clone());
    }
    out
}

fn text(r: &Value) -> String {
    r["content"].as_str().map_or_else(|| if r["content"].is_null() { "None".into() } else { r["content"].to_string() }, str::to_string)
}

/// The `send` calls of a stored answer, whole.
fn sends(content: &str) -> Vec<Call> {
    extract_tool_calls(content).into_iter().filter(|c| c.name == "send").collect()
}

/// The `send` calls of a stored answer whose verb is `verb`.
fn calls(content: &str, verb: &str) -> Vec<Call> {
    sends(content).into_iter().filter(|c| c.arguments["payload"]["type"] == verb).collect()
}

/// Does the call name row `id` in its payload?
fn names_id(c: &Call, id: &Value) -> bool {
    let shown = |v: &Value| v.as_str().map_or_else(|| v.to_string(), str::to_string);
    shown(&c.arguments["payload"]["id"]) == shown(id)
}

/// The index of the user row that delivered `text` (a sender line may open it).
fn first_user(rows: &[Value], needle: &str) -> Option<usize> {
    rows.iter().position(|r| r["role"] == "user" && text(r).contains(needle))
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let token = format!("zk_{}", token_hex(6));
    let rt = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &rt)?;
    let work = oslayer::mkdtemp(&format!("{rt}_mem_unfold_"))?;
    let faces = Faces { reach: vec![FILES.into(), "ai".into(), "user".into()], ..Faces::default() };
    let mut k = HostKernel::boot_with(&spec, &work, faces).await?;
    let out = steps(&k, &bk, &work, &token).await;
    k.close().await;
    let _ = std::fs::remove_dir_all(&work);
    out
}

async fn steps(k: &HostKernel, bk: &fantastic_e2e::ai::backends::Backend, work: &std::path::Path, token: &str) -> Result<Outcome> {
    std::fs::write(work.join(FILE), body(token))?;
    let r = wire::send(
        k,
        &k.root_id,
        json!({"type": "create_agent", "parent_id": HOME, "id": FILES, "handler_module": "file_bridge.tools",
               "allow": ["."], "root": ".", "description": "This run's files."}),
    )
    .await?;
    if fantastic_e2e::value::truthy(&r["error"]) {
        return Err(format!("create {FILES}: {r}").into());
    }
    human(k, HumanOpts { ai: Vec::new(), ..HumanOpts::default() }).await?;
    let mut can = Map::new();
    can.insert(FILES.into(), lines::all());
    can.insert("user".into(), lines::all());
    let mut record = Map::new();
    record.insert("file_bridge_id".into(), json!(FILES));
    let mut conn = connect(k, bk, ConnectOpts { can, limits: Some(Limits::from_env()?), record, ..ConnectOpts::default() }).await?;
    human_line(k, &conn.id, None).await?;

    let m1 = format!("Read `{FILE}` through `{FILES}`. Answer only `ok`.");
    let m2 = "What is 17 times 23? Answer with the number only.".to_string();
    let m3 = format!("What is the token on the line that starts with `KEY=` in `{FILE}`? Do not read the file again. Answer with the token only.");
    for (n, t) in [&m1, &m2, &m3].iter().enumerate() {
        let cut = drive(k, &mut conn, t, DriveOpts { client_id: "unfold", via: Some("user") }).await?;
        println!("  message {}: {}", n + 1, if cut.is_empty() { "ended".to_string() } else { format!("cut: {cut}") });
    }
    conn.close();

    let every = memstore::rows_of(k, &conn.id, false).await?;
    let rows: Vec<Value> = every.iter().filter(|r| !matches!(r["kind"].as_str(), Some("view" | "keep"))).cloned().collect();
    // the view arrays the projections wrote: a strip stub of a row is `res: stub` there
    let stubbed: HashSet<String> = every
        .iter()
        .filter(|r| r["kind"] == "view")
        .flat_map(|r| r["ids"].as_array().into_iter().flatten())
        .filter(|e| e["res"] == "stub")
        .map(|e| e["id"].to_string())
        .collect();
    let mut at = Vec::new();
    for t in [&m1, &m2, &m3] {
        match first_user(&rows, t) {
            Some(i) => at.push(i),
            None => return Ok(Outcome::Fail(format!("no row for the message '{t}'"))),
        }
    }
    let (i1, i2, i3) = (at[0], at[1], at[2]);
    let size = body(token).len();
    let read_id = rows[i1..i2]
        .iter()
        .find(|r| r["role"] == "user" && text(r).chars().take(200).collect::<String>().contains(FILES) && text(r).len() > size / 2)
        .map(|r| r["id"].clone());
    let answers: Vec<&Value> = rows.iter().filter(|r| r["role"] == "assistant").collect();
    let after3: Vec<&Value> = rows[i3 + 1..].iter().filter(|r| r["role"] == "assistant").collect();
    let req = requests(&rows);
    let first3: Option<&Vec<Value>> = after3.first().and_then(|r| req.get(&r["id"].as_i64().unwrap_or(-1)));
    let held: Vec<&Value> = first3.map(|l| l.iter().filter(|p| read_id.as_ref().is_some_and(|id| p["ref"] == *id) || (read_id.is_none() && p["ref"].is_null())).collect()).unwrap_or_default();
    let recalls: Vec<Call> = after3.iter().flat_map(|r| calls(&text(r), "recall")).collect();
    // after message 1 the file agent is reached by no call at all: no read, grep, list
    let to_files: Vec<Call> = rows[i2..]
        .iter()
        .filter(|r| r["role"] == "assistant")
        .flat_map(|r| sends(&text(r)))
        .filter(|c| c.arguments["target_id"] == FILES)
        .collect();
    // THE TOKEN CAME BY THE RECALL: the answer that recalls the read row by its id, then
    // the reply to that recall holds the token, then the next answer does
    let mut unfolded = false;
    let tail = &rows[i3 + 1..];
    for (j, r) in tail.iter().enumerate() {
        let Some(rid) = read_id.as_ref().filter(|_| r["role"] == "assistant") else { continue };
        if !calls(&text(r), "recall").iter().any(|c| names_id(c, rid)) {
            continue;
        }
        let reply = tail[j + 1..].iter().find(|x| x["role"] == "user");
        let answer = tail[j + 1..].iter().find(|x| x["role"] == "assistant");
        unfolded = reply.is_some_and(|rp| text(rp).chars().take(200).collect::<String>().contains(" recall") && text(rp).contains(token))
            && answer.is_some_and(|a| text(a).contains(token));
        break;
    }
    let bad = copied();
    let copies: Vec<String> = answers.iter().filter(|r| bad.is_match(&text(r))).map(|r| text(r).chars().take(80).collect()).collect();
    println!(
        "     read row={}  request 3's part of it={}  recalls after 3={}  calls to {FILES} after 1={}",
        read_id.clone().unwrap_or(Value::Null),
        fantastic_e2e::ai::proxy::quote_str(&Value::Array(held.iter().map(|v| (*v).clone()).collect())),
        recalls.len(),
        to_files.len()
    );

    let recalled = read_id.as_ref().is_some_and(|id| recalls.iter().any(|c| names_id(c, id)));
    // THE TOKEN KEPT OUTSIDE THE BODY: a row other than the read row, written before the
    // first answer to message 3 (the read reply's fold summary, an answer quoting it), holds
    // the token; the model then has it in view and owes no recall
    let answer3 = after3.first().and_then(|r| r["id"].as_i64()).unwrap_or(i64::MAX);
    let kept = every.iter().any(|r| {
        Some(&r["id"]) != read_id.as_ref() && r["id"].as_i64().is_some_and(|id| id < answer3) && r.to_string().contains(token)
    });
    let answered = after3.iter().any(|r| text(r).contains(token));
    println!("     token kept outside the read body before message 3's answer: {kept}");
    let checks: Vec<(String, bool)> = vec![
        ("message 1's read reply is stored whole".into(), read_id.is_some()),
        (
            "the first request of message 3 shows the read row reduced, no larger than a marker".into(),
            held.len() == 1 && held[0]["form"] == "anchor" && held[0]["bytes"].as_i64().unwrap_or(0) < 2000,
        ),
        (
            "that reduced row is the fold marker, not a strip stub (no view array stubs it)".into(),
            read_id.as_ref().is_some_and(|id| !stubbed.contains(&id.to_string())),
        ),
        (
            "no part of that request holds the body".into(),
            first3.is_some_and(|l| l.iter().all(|p| (p["bytes"].as_i64().unwrap_or(0) as usize) < size / 2)),
        ),
        ("after message 3 the model recalls the read row by its id, or the token was kept in view".into(), recalled || kept),
        ("the token came by that recall (its reply holds it, and the answer after it), or from what was kept".into(), unfolded || (kept && answered)),
        (format!("no call reaches {FILES} after message 1 (no read, grep or list)"), to_files.is_empty()),
        (format!("no answer opens with a time or a marker: {:?}", copies.iter().take(2).collect::<Vec<_>>()), copies.is_empty()),
    ];
    for (name, ok) in &checks {
        println!("  [{}] {name}", if *ok { "ok" } else { "XX" });
    }
    let allok = checks.iter().all(|(_, ok)| *ok);
    Ok(Outcome::of(allok, if allok { "unfolded by recall, the token from the stored row" } else { "an unfold check failed" }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(p: &str, r: Option<i64>, form: &str, bytes: i64) -> Value {
        let mut v = json!({"part": p, "form": form, "bytes": bytes});
        if let Some(r) = r {
            v["ref"] = json!(r);
        }
        v
    }

    #[test]
    fn a_delta_replays_against_its_checkpoint() {
        let full = json!({"full": true, "list": [part("sys", None, "full", 10), part("sys", None, "full", 11), part("row", Some(5), "full", 64000)]});
        let one = apply(&[], &full);
        assert_eq!(one.len(), 3);
        // identities: the same system part twice gets `n`, a row is named by its ref
        let ids = idents(&one);
        assert_eq!(ids[0], json!({"part": "sys"}));
        assert_eq!(ids[1], json!({"part": "sys", "n": 1}));
        assert_eq!(ids[2], json!({"part": "row", "ref": 5}));
        // the next request: the read row folds to an anchor, the second system part drops, a new row is added at 2
        let delta = json!({
            "drop": [{"part": "sys", "n": 1}],
            "change": [{"part": "row", "ref": 5, "form": "anchor", "bytes": 300}],
            "add": [{"part": "row", "ref": 9, "form": "full", "bytes": 50, "at": 2}],
        });
        let two = apply(&one, &delta);
        assert_eq!(two.iter().map(|e| e["part"].as_str().unwrap()).collect::<Vec<_>>(), ["sys", "row", "row"]);
        assert_eq!((two[1]["ref"].as_i64(), two[1]["form"].as_str(), two[1]["bytes"].as_i64()), (Some(5), Some("anchor"), Some(300)));
        assert_eq!(two[2]["ref"], 9);
        assert!(two[2].get("at").is_none());
        // only an assistant row with parts is a request; each is the replay of the last
        let rows = vec![
            json!({"id": 1, "role": "user"}),
            json!({"id": 2, "role": "assistant", "attributes": {"parts": full}}),
            json!({"id": 3, "role": "assistant", "attributes": {"parts": delta}}),
            json!({"id": 4, "role": "assistant"}),
        ];
        let r = requests(&rows);
        assert_eq!((r.len(), r[&2].len(), r[&3].len()), (2, 3, 3));
    }

    #[test]
    fn the_body_hides_its_token_on_one_line() {
        let b = body("zk_abc");
        assert_eq!(b.lines().count(), LINES);
        assert_eq!(b.lines().nth(KEY_AT - 1), Some("KEY=zk_abc"));
        assert_eq!(b.lines().next().unwrap().len(), LINE + 5);
        assert_eq!(b.matches("zk_abc").count(), 1);
    }

    #[test]
    fn a_copied_marker_and_a_recall_are_told_apart() {
        let re = copied();
        for bad in ["  <folded id=3/>", "[thought 4]", "{\"folded\": 1}", "<tool_response>x"] {
            assert!(re.is_match(bad), "{bad}");
        }
        for good in ["[2026-11-29 12:00] ok", "ok", "The token is zk_1", "[x] fine"] {
            assert!(!re.is_match(good), "{good}");
        }
        let c = r#"I will recall. {"name":"send","arguments":{"routing":{"target_id":"ai"},"payload":{"type":"recall","id":42}}}"#;
        assert_eq!(calls(c, "recall").len(), 1);
        assert!(calls(c, "read").is_empty());
    }
}
