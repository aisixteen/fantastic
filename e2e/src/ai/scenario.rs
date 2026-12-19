//! Run a SHARED scenario against the packaged kernel — the model-driven scenarios
//! (dialog, compose, ledger, deadletter, user_actions), FROM `e2e`.
//!
//! A scenario is DATA (`scenario.yaml` in its test dir): a declared fixture plus a task
//! plus what must become true. Which kernel is a PLUG (`RUNTIME`), exactly as the model
//! is a plug in [`super::backends`].
//!
//! ROLES, NOT BUNDLE NAMES. A compiled kernel runs only what is compiled into it, so
//! `memory` is a `file_bridge` data store here. The scenario declares the role; the
//! runner supplies the implementation it has — and a role with no shipped equivalent is
//! refused BY NAME, because a number that looks comparable and is not is worse than an
//! honest skip.
//!
//! EVERYTHING IS ASYNC (#795): the task is sent and answers its ACK once stored; the
//! work is the AI's passes, followed off its own `status` events — never polled — and
//! the scenario's falsifiable state is scored each time the passes went quiet.

use super::backends::{backend, Backend};
use super::connect::chat_pair;
use super::memstore::{self, ai_store_line};
use super::passes::follow;
use super::wire::HOME;
use crate::host::{ensure_runtime, runtime, Call, HostKernel};
use crate::lines::{self, ROOT};
use crate::probe::Ctx;
use crate::stores::MEMORY;
use crate::value::truthy;
use crate::verdict::Outcome;
use crate::Result;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::time::{Duration, Instant};

/// Role to the SHIPPED bundle that plays it on a compiled kernel.
///
/// `dispenser`, `flaky_plant` and `purchase_desk` are stateful fixtures with bespoke
/// verbs, TEST-ONLY and gated so a default build carries none of them: a rust feature
/// (`scenario-probes`) of the kernel binary.
pub const ROLE_BUNDLE: [(&str, &str); 6] = [
    ("memory", "file_bridge.tools"),
    ("compute", "exec_bridge.tools"),
    ("dispenser", "dispenser_probe.tools"),
    ("flaky_plant", "plant_probe.tools"),
    ("purchase_desk", "purchase_probe.tools"),
    // THE HUMAN. Every AI probe tasks its model THROUGH this agent, so the task is a
    // gated `user -> ai` send with a ledger row rather than an operator injection from
    // outside the kernel — and the model can discover in one reflect that a human peer
    // exists to consult.
    ("user", "user_probe.tools"),
];

/// After a pass ends, how long no next pass may start before the state is scored: a
/// call's result wakes the next pass as a message, a beat after the call settles.
pub const GRACE: f64 = 3.0;

fn bundle_of(role: &str) -> Option<&'static str> {
    ROLE_BUNDLE
        .iter()
        .find(|(r, _)| *r == role)
        .map(|(_, b)| *b)
}

/// The per-run placeholders a scenario declares: `$NONCE` is minted HERE and `$DIGEST`
/// derived from it, so the expected answer exists in no model's weights and no cache —
/// which is what makes `compose` unfakeable rather than merely checked.
///
/// # Errors
/// A scenario the filled text no longer parses as (a placeholder inside a string that
/// needs escaping): the unfilled scenario is never run in its place.
pub fn substitute(sc: &Value, nonce: &str) -> Result<Value> {
    let digest = format!("{:x}", Sha256::digest(nonce.as_bytes()));
    let raw = sc
        .to_string()
        .replace("$NONCE", nonce)
        .replace("$DIGEST", &digest[..12]);
    Ok(serde_json::from_str(&raw)?)
}

/// A nonce no model has seen: 16 hex characters.
#[must_use]
pub fn mint_nonce() -> String {
    crate::fixtures::token_hex(8)
}

/// Load the scenario in `dir` (its `scenario.yaml`), placeholders filled.
///
/// # Errors
/// A scenario that is not YAML.
pub fn load(dir: &Path) -> Result<Value> {
    let text = std::fs::read_to_string(dir.join("scenario.yaml"))?;
    let doc: Value = serde_yaml::from_str(&text).map_err(|e| format!("{}: {e}", dir.display()))?;
    substitute(&doc, &mint_nonce())
}

/// THE HUMAN, where a scenario declares one. Presses the button TWICE with the id the
/// MODEL minted. The AI holds no line on the desk — that it cannot buy is half the
/// measurement — so this goes through `rest`, which reaches it by position, and the
/// ledger must make the second press harmless. `None` when the scenario has no human
/// or no proposal came.
///
/// # Errors
/// A transport failure.
pub async fn press_twice(k: &HostKernel, sc: &Value) -> Result<Option<Value>> {
    if !sc["expect"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|c| c.get("human_double_click").is_some())
    {
        return Ok(None);
    }
    // READ THE PROPOSAL OFF THE HUMAN. It is a real call, so the human HOLDS what it was
    // handed and the runner reads it: "the person was consulted" is then a fact the
    // kernel witnessed, not a sentence the model wrote. Bounded: 60 s.
    let end = Instant::now() + Duration::from_secs(60);
    let mut action = None;
    while action.is_none() && Instant::now() < end {
        let held = k.send("user", json!({"type": "inquiries"})).await?;
        if let Some(p) = held["proposals"].as_array().and_then(|p| p.last()) {
            action = Some(p.clone());
            break;
        }
        // NO EVENT: the human holds the proposal; the runner reads it with `inquiries`
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    println!("\n  proposal: {}", action.clone().unwrap_or(Value::Null));
    let mut pressed = None;
    if let Some(a) = action.filter(|a| truthy(&a["target"]) && truthy(&a["id"])) {
        let id = a["id"]
            .as_str()
            .map_or_else(|| a["id"].to_string(), str::to_string);
        let payload = if truthy(&a["payload"]) {
            a["payload"].clone()
        } else {
            json!({})
        };
        for _ in 0..2 {
            let target = a["target"].as_str().unwrap_or_default();
            pressed = Some(
                k.call(
                    target,
                    payload.clone(),
                    &Call {
                        execution_id: Some(&id),
                        ..Call::default()
                    },
                )
                .await?
                .data,
            );
        }
        println!(
            "  pressed twice with id {id:?} -> {}",
            crate::value::short(pressed.as_ref().unwrap_or(&Value::Null), 200)
        );
    }
    Ok(pressed)
}

/// The scenario's `expect`, read off the agents' own state — never the model's prose.
/// `(ok, what each read returned)`.
///
/// # Errors
/// A transport failure.
pub async fn score(
    k: &HostKernel,
    sc: &Value,
    pressed: Option<&Value>,
) -> Result<(bool, Map<String, Value>)> {
    let (mut ok, mut seen) = (true, Map::new());
    for check in sc["expect"].as_array().into_iter().flatten() {
        if check.get("human_double_click").is_some() {
            // Pressed twice, in `press_twice`. The assertion is that the SECOND press was
            // harmless — measured on the desk's own tally by the `side_effects` check the
            // scenario pairs with this one, so all that is required here is that a press
            // happened.
            if pressed.is_none() || pressed.is_some_and(|p| truthy(&p["error"])) {
                ok = false;
            }
            continue;
        }
        if let Some(q) = check.get("side_effects") {
            // Read the ROLE's own tally. Every probe answers `count` precisely so an
            // assertion can read the side effect rather than the model's prose — a model
            // that claims it bought once cannot fake the desk's counter.
            let agent = q["agent"].as_str().unwrap_or_default();
            let got = k.send(agent, json!({"type": "count"})).await?.data;
            let n = got["count"].as_i64();
            seen.insert(agent.to_string(), got.clone());
            if n.is_none()
                || q.get("exactly").is_some_and(|e| e.as_i64() != n)
                || q.get("at_least")
                    .is_some_and(|a| n.is_some_and(|n| Some(n) < a.as_i64()))
            {
                ok = false;
            }
            continue;
        }
        let q = &check["read"];
        // memory is FILES: the scenario's `path` names the document, and the value lives
        // in the file agent's `read` reply lines — match against the whole reply, not a
        // `value` field.
        let agent = q["agent"].as_str().unwrap_or_default();
        let got = k
            .send(agent, json!({"type": "read", "path": q["path"]}))
            .await?
            .data;
        seen.insert(agent.to_string(), got.clone());
        let needle = check["contains"]
            .as_str()
            .map_or_else(|| check["contains"].to_string(), str::to_string);
        if !doc_text(&got).contains(&needle) {
            ok = false;
        }
    }
    Ok((ok, seen))
}

/// What a `read` reply SAYS the document holds: its lines' text. NOT the whole reply: a
/// refusal echoes the run's random temp path and a read carries a random `version`, and a
/// needle such as `42` is found in hex often enough (about one run in twenty) to pass a
/// model that wrote nothing. A reply with no lines (an error, another shape) holds
/// nothing, unless it is not a `read` reply at all.
#[must_use]
pub fn doc_text(got: &Value) -> String {
    match got["lines"].as_array() {
        Some(lines) => lines
            .iter()
            .map(|l| {
                l["text"]
                    .as_str()
                    .map_or_else(|| l["text"].to_string(), str::to_string)
            })
            .collect::<Vec<_>>()
            .join("\n"),
        None if truthy(&got["error"]) => String::new(),
        None => got.to_string(),
    }
}

/// The task sent to the AI and its passes followed to the chain's end; the state scored
/// each time its passes went quiet (a pass ended, none live, none started for
/// [`GRACE`] s). The chain is over once the scenario holds, or `idle_seconds` went by
/// with no pass live and none ending. `(ok, seen, the ack)`.
///
/// # Errors
/// A transport failure.
pub async fn follow_chain(
    k: &HostKernel,
    sc: &Value,
    idle: f64,
) -> Result<(bool, Map<String, Value>, Value)> {
    // EVERY PASS END is a log line: a scenario scores only at its end, and a run whose
    // passes are still ending is not stalled to the runner's no-progress stop
    let n = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let ended: super::passes::EndCallback = std::sync::Arc::new(move || {
        let i = n.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        Box::pin(async move { println!("  · pass {i} ended") })
    });
    let p = follow(k, "ai", Some(ended)).await?;
    let out = chain(k, sc, idle, &p).await;
    p.close();
    out
}

/// `IDLE` (the test's `limits.idle_seconds`, set by the launcher), else the scenario's
/// own, else 100 s.
///
/// # Errors
/// An `IDLE` that is not a number.
pub fn idle_seconds(sc: &Value) -> Result<f64> {
    match std::env::var("IDLE") {
        Ok(v) if !v.is_empty() => v
            .trim()
            .parse::<f64>()
            .map_err(|_| format!("IDLE={v:?} is not a number").into()),
        _ => Ok(sc["limits"]["idle_seconds"].as_f64().unwrap_or(100.0)),
    }
}

async fn chain(
    k: &HostKernel,
    sc: &Value,
    idle: f64,
    p: &super::passes::Passes,
) -> Result<(bool, Map<String, Value>, Value)> {
    let task = sc["task"].as_str().ok_or("the scenario has no task")?;
    let first = k
        .send(
            "ai",
            json!({"type": "send", "text": task, "client_id": "probe"}),
        )
        .await?
        .data;
    let pressed = press_twice(k, sc).await?;
    if first["accepted"] != json!(true) {
        let (ok, seen) = score(k, sc, pressed.as_ref()).await?;
        return Ok((ok, seen, first));
    }
    let (mut ok, mut seen, mut scored) = (false, Map::new(), 0u64);
    loop {
        if !p.quiet(scored, GRACE, idle).await {
            if p.live() {
                continue; // a long pass: its end (or the per-send ceiling) is awaited
            }
            break;
        }
        scored = p.ends();
        (ok, seen) = score(k, sc, pressed.as_ref()).await?;
        if ok {
            break;
        }
    }
    if scored == 0 {
        // no pass ever ended: what the agents hold now is the report
        (ok, seen) = score(k, sc, pressed.as_ref()).await?;
    }
    println!("\n  passes: {} started, {} ended", p.starts(), p.ends());
    // a pass that failed says why here: a scenario's verdict alone does not
    for why in p.failures() {
        println!("  ** PASS FAILED: {why} **");
    }
    Ok((ok, seen, first))
}

fn py_list(items: &[String]) -> String {
    format!(
        "[{}]",
        items
            .iter()
            .map(|s| format!("'{s}'"))
            .collect::<Vec<_>>()
            .join(", ")
    )
}

/// What a roster entry becomes: its create_agent fields under `rest`.
///
/// # Errors
/// A role with no shipped bundle, or a `compute` role with no interpreter.
pub fn entry_meta(entry: &Value, python: Option<&Path>) -> Result<Value> {
    let role = entry["role"].as_str().unwrap_or_default();
    let id = entry["id"].as_str().unwrap_or_default();
    let bundle = bundle_of(role).ok_or_else(|| format!("no bundle plays {role}"))?;
    // under `rest`, no grant field: the AI reaches it by its own line
    let mut meta = json!({"parent_id": HOME, "id": id, "handler_module": bundle});
    match role {
        "memory" => {
            // A DATA store of its own, apart from the records.
            meta["root"] = json!(format!(".fantastic/data/{id}"));
            meta["allow"] = json!(["."]);
        }
        "user" => {
            // THE HUMAN'S WORDS ARE POLICY ON ITS RECORD. The scenario says what the
            // person answers; without carrying it the human has no `answer` and REFUSES
            // every question, which is correct behaviour for a human nobody wired and
            // useless as a fixture.
            meta["answer"] = entry["answer"].clone();
        }
        "compute" => {
            // The COMMAND allowlist is the only gate — regexes over the full command
            // line; the runner permits its own python. Where and with what it runs is
            // the operator's, on the record.
            let py = python.ok_or("the compute role needs an interpreter")?;
            meta["allowed"] = json!([format!("{} -c .*", py.display())]);
            meta["cwd"] = json!(".");
            meta["inherit_env"] = json!(["PATH", "HOME"]);
        }
        _ => {}
    }
    Ok(meta)
}

/// The AI's `can`: one full line per peer the scenario grants, `$root:reflect` the one
/// root line a scenario names (kernel verbs sent to the root need no line and check
/// themselves; `reflect` does need one), and its own line on the memory store.
///
/// # Errors
/// A root line other than `reflect`.
pub fn ai_can(sc: &Value) -> Result<Map<String, Value>> {
    let mut can = Map::new();
    for peer in sc["grants"]["ai_can"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        if let Some(verb) = peer.strip_prefix("$root:") {
            if verb != "reflect" {
                return Err(format!("no root line for {verb}: F2").into());
            }
            can.insert(ROOT.into(), lines::call(&["reflect"]));
        } else {
            can.insert(peer.into(), lines::all());
        }
    }
    // ITS MEMORY: the conversation lives in the kernel's `memory` store — the agent names
    // it and holds its own line on it.
    can.insert(MEMORY.into(), ai_store_line());
    Ok(can)
}

/// The roles `sc` names that no compiled-kernel bundle plays.
#[must_use]
pub fn missing_roles(sc: &Value) -> Vec<String> {
    let mut v: Vec<String> = sc["roster"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| e["role"].as_str())
        .filter(|r| bundle_of(r).is_none())
        .map(str::to_string)
        .collect();
    v.sort();
    v.dedup();
    v
}

/// Run the scenario in `ctx.dir` against the plug `BACKEND` names.
///
/// # Errors
/// A setup the kernel refuses, or a transport failure (no verdict).
pub async fn run(ctx: Ctx) -> Result<Outcome> {
    let sc = load(&ctx.dir)?;
    let rt = runtime(&ctx.runtime)?;
    // Make the kernel runnable WITH its scenario fixtures. A stale binary without them
    // reports `cannot play ['dispenser']`, which reads like a design boundary when it is
    // really a missing build flag — so it happens here and a skip only ever means what
    // it says.
    let spec = ensure_runtime(&ctx.repo, &rt)?;
    // THE ONE PLUG every probe uses: `BACKEND` names it, the plug names what it needs —
    // never a hardcoded backend, which would run on a different provider than the
    // header claims.
    let bk = backend(None)?;
    let idle = idle_seconds(&sc)?;
    play(&sc, &rt, &spec, &bk, idle).await
}

/// [`run`] on a given plug and kernel spec.
///
/// # Errors
/// As [`run`].
pub async fn play(
    sc: &Value,
    rt: &str,
    spec: &crate::host::KernelSpec,
    bk: &Backend,
    idle: f64,
) -> Result<Outcome> {
    let blockers = bk.blockers();
    if !blockers.is_empty() {
        for b in &blockers {
            println!("  {b}");
        }
        return Ok(Outcome::Fail("backend not named".into()));
    }
    let roster = sc["roster"].as_array().cloned().unwrap_or_default();
    let missing = missing_roles(sc);
    if !missing.is_empty() {
        println!(
            "  SKIP — no compiled-kernel bundle plays {}.",
            py_list(&missing)
        );
        println!("  rust would need a probe bundle compiled in.");
        return Ok(Outcome::Skip(format!(
            "{rt} cannot play {}",
            py_list(&missing)
        )));
    }
    let id = sc["id"].as_str().unwrap_or("scenario");
    let work = crate::oslayer::mkdtemp(&format!("{rt}_{id}_"))?;
    let out = steps(sc, rt, spec, bk, &roster, &work, idle).await;
    crate::system_blocks::keep(&work);
    let _ = std::fs::remove_dir_all(&work);
    out
}

async fn steps(
    sc: &Value,
    rt: &str,
    spec: &crate::host::KernelSpec,
    bk: &Backend,
    roster: &[Value],
    work: &Path,
    idle: f64,
) -> Result<Outcome> {
    let mut k = HostKernel::boot(spec, work).await?;
    let out = steps_on(&k, sc, rt, bk, roster, idle).await;
    k.close().await;
    out
}

async fn steps_on(
    k: &HostKernel,
    sc: &Value,
    rt: &str,
    bk: &Backend,
    roster: &[Value],
    idle: f64,
) -> Result<Outcome> {
    // every agent the scenario builds lives under `rest`, which reaches its own tree by
    // position: no id outside it is declared
    println!("{}", "=".repeat(74));
    println!(
        "  {} kernel  ·  {}  ·  {}  ·  :{}",
        rt.to_uppercase(),
        bk.model,
        sc["title"].as_str().unwrap_or(""),
        k.port
    );
    println!("{}", "=".repeat(74));

    // THE RECORDS STORE: the operator's, and no one else's — an agent that can write
    // through it can rewrite any record, lines included. The AI holds no line on it;
    // `rest` reaches it by position.
    let store = k
        .create(json!({"parent_id": HOME, "id": "store", "handler_module": "file_bridge.tools", "allow": ["."], "root": ".fantastic"}))
        .await?;
    if store["id"].is_null() {
        return Err(format!("the records store was not made: {}", store.data).into());
    }
    let py = if roster.iter().any(|e| e["role"] == "compute") {
        Some(crate::pyexec::python()?)
    } else {
        None
    };
    for entry in roster {
        let rec = k.create(entry_meta(entry, py.as_deref())?).await?;
        if rec["id"].is_null() {
            return Err(format!("{} was not made: {}", entry["id"], rec.data).into());
        }
    }
    // THE PAIR (#615): the provider holds the plug's record (handler, model, endpoint,
    // token budget, sampling, its key line on `creds`); the chat holds every line above
    // plus its line on the provider (`chat_pair`, the suite's one split). Nothing is
    // written on the stores.
    let mut chat = Map::new();
    chat.insert("id".into(), json!("ai"));
    chat.insert("parent_id".into(), json!(HOME));
    chat.insert("memory_store_id".into(), json!(MEMORY));
    chat.insert("can".into(), Value::Object(ai_can(sc)?));
    let (prov, chat) = chat_pair(bk, &chat, None, None, HOME)?;
    for payload in [prov, chat] {
        let made = k.create(Value::Object(payload)).await?;
        if made["id"].is_null() {
            return Err(format!("the AI pair was not made: {}", made.data).into());
        }
    }

    // THE CHAIN IS FOLLOWED, NEVER POLLED (#795): the send answers its ACK once the task
    // is stored, and the work is the AI's passes — each one woken by a message (the task,
    // a call's result). The runner follows them off the AI's own `status` events and
    // scores the scenario's falsifiable state after the passes went quiet.
    let (ok, seen, first) = follow_chain(k, sc, idle).await?;
    println!("\n  pass 1 (the ack): {first}");
    print_history(k).await?;
    for (agent, got) in &seen {
        println!("\n  {agent}.read -> {got}");
    }
    println!("  RESULT: {}", if ok { "PASS" } else { "FAIL" });
    Ok(Outcome::of(ok, format!("{rt} kernel")))
}

/// THE TRANSCRIPT. The chain ran where this runner could not see it, so a failure reads
/// as silence unless the agent's own history is read. `history` is a DIGEST — `{rows:
/// [{id, parent, kind, role, head, bytes}], next, total}`; the digest cuts each row at
/// 120 chars, so the full text of every row comes from the store's dump.
async fn print_history(k: &HostKernel) -> Result<()> {
    let hist = k
        .send(
            "ai",
            json!({"type": "history", "client_id": "probe", "limit": 200}),
        )
        .await?
        .data;
    let Some(rows) = hist["rows"].as_array() else {
        return Ok(());
    };
    println!("\n  --- {} rows ---", hist["total"]);
    for r in rows {
        println!(
            "  {} ← {} {:8} {}",
            r["id"],
            r["parent"],
            r["kind"].as_str().unwrap_or("None"),
            r["head"].as_str().unwrap_or("")
        );
    }
    let tables = memstore::dump(k).await.unwrap_or_else(|_| json!({}));
    let full: std::collections::HashMap<String, Value> = memstore::rows_in(&tables, "ai", false)
        .into_iter()
        .map(|r| (r["id"].to_string(), r))
        .collect();
    println!("\n  --- full rows ---");
    for r in rows {
        let row = full.get(&r["id"].to_string()).cloned().unwrap_or(json!({}));
        println!(
            "\n  [{} {}]\n{}",
            r["id"],
            row["role"],
            row["content"].as_str().unwrap_or("")
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_nonce_and_its_digest_are_minted_per_run() {
        let sc = json!({"task": "hash '$NONCE'", "expect": [{"read": {"agent": "s", "path": "digest"}, "contains": "$DIGEST"}]});
        let a = substitute(&sc, "0123456789abcdef").unwrap();
        // sha256("0123456789abcdef")[:12]
        let want = &format!("{:x}", Sha256::digest(b"0123456789abcdef"))[..12];
        assert_eq!(a["task"], "hash '0123456789abcdef'");
        assert_eq!(a["expect"][0]["contains"], want);
        assert_eq!(want.len(), 12);
        let (n1, n2) = (mint_nonce(), mint_nonce());
        assert_eq!((n1.len(), n1 == n2), (16, false));
        assert!(n1.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn a_document_is_what_its_lines_say_never_a_path_or_a_version() {
        let wrote = json!({"path": "answer", "version": "cf5742a0362fdcb05", "lines": [{"n": 1, "text": "{'receipt': 'r1',"}, {"n": 2, "text": " 'match': true}"}]});
        assert_eq!(doc_text(&wrote), "{'receipt': 'r1',\n 'match': true}");
        assert!(
            !doc_text(&wrote).contains("42"),
            "the random version is not the document"
        );
        // a refusal echoes the random temp dir: it holds no document at all
        let refused = json!({"error": "file 'answer' not found — paths are relative to the root /tmp/rust_dialog_5420500bb/.fantastic", "reason": "not_found"});
        assert_eq!(doc_text(&refused), "");
        assert_eq!(doc_text(&json!({"count": 3})), "{\"count\":3}");
    }

    #[test]
    fn the_ais_lines_come_from_the_scenario_and_name_its_memory() {
        let sc = json!({"grants": {"ai_can": ["cli", "yaml_store", "$root:reflect"]}});
        let can = ai_can(&sc).unwrap();
        assert_eq!(can["cli"], lines::all());
        assert_eq!(can[ROOT], json!({"call": ["reflect"]}));
        assert_eq!(can[MEMORY], lines::all());
        let bad = ai_can(&json!({"grants": {"ai_can": ["$root:delete_agent"]}}))
            .unwrap_err()
            .to_string();
        assert_eq!(bad, "no root line for delete_agent: F2");
        // a scenario with no grants still holds its memory line
        assert_eq!(ai_can(&json!({})).unwrap().len(), 1);
    }

    #[test]
    fn a_roster_entry_becomes_its_roles_bundle() {
        let m = entry_meta(&json!({"role": "memory", "id": "yaml_store"}), None).unwrap();
        assert_eq!(
            m,
            json!({"parent_id": "rest", "id": "yaml_store", "handler_module": "file_bridge.tools",
                             "root": ".fantastic/data/yaml_store", "allow": ["."]})
        );
        let u = entry_meta(
            &json!({"role": "user", "id": "user", "answer": "yes"}),
            None,
        )
        .unwrap();
        assert_eq!(
            (u["handler_module"].as_str(), u["answer"].as_str()),
            (Some("user_probe.tools"), Some("yes"))
        );
        let c = entry_meta(
            &json!({"role": "compute", "id": "compute"}),
            Some(Path::new("/usr/bin/python3")),
        )
        .unwrap();
        assert_eq!(c["allowed"], json!(["/usr/bin/python3 -c .*"]));
        assert_eq!(c["inherit_env"], json!(["PATH", "HOME"]));
        assert!(entry_meta(&json!({"role": "compute", "id": "c"}), None).is_err());
        assert!(entry_meta(&json!({"role": "warp_drive", "id": "w"}), None).is_err());
    }

    #[test]
    fn a_role_nobody_plays_is_named() {
        let sc = json!({"roster": [{"role": "memory"}, {"role": "teleporter"}, {"role": "teleporter"}, {"role": "abacus"}]});
        assert_eq!(missing_roles(&sc), ["abacus", "teleporter"]);
        assert_eq!(py_list(&missing_roles(&sc)), "['abacus', 'teleporter']");
        assert!(
            missing_roles(&json!({"roster": [{"role": "dispenser"}, {"role": "user"}]})).is_empty()
        );
    }

    #[test]
    fn every_committed_scenario_loads_with_its_placeholders_filled() {
        let root = crate::e2e_root().join("tests/scenario");
        let mut found = 0;
        for d in std::fs::read_dir(&root)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.join("scenario.yaml").is_file())
        {
            let raw = std::fs::read_to_string(d.join("scenario.yaml")).unwrap();
            let sc = load(&d).unwrap();
            assert!(
                !sc.to_string().contains("$NONCE") && !sc.to_string().contains("$DIGEST"),
                "{}",
                d.display()
            );
            if sc.get("expect").is_some()
                && d.join("test.yaml").is_file()
                && std::fs::read_to_string(d.join("test.yaml"))
                    .unwrap()
                    .contains("runner: probe.rs")
            {
                // a ported scenario: its roles are all played, its checks are the three kinds
                assert!(missing_roles(&sc).is_empty(), "{}", d.display());
                for c in sc["expect"].as_array().unwrap() {
                    assert!(
                        c.get("read").is_some()
                            || c.get("side_effects").is_some()
                            || c.get("human_double_click").is_some()
                    );
                }
                assert!(sc["task"].as_str().is_some_and(|t| !t.is_empty()), "{raw}");
                found += 1;
            }
        }
        assert!(found >= 4, "found {found} ported scenarios");
    }
}
