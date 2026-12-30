//! THE AI CONNECTOR — create the agent, wire it, watch it, stop it.
//!
//! Creating a live AI agent is never one call: it is a record with a backend-shaped
//! meta, its own `can` lines (the one grant table), a provider carrying the key by
//! reference, a transcript read from the agent's rows, and a watch on its status
//! events that sees a dead chain — once, instead of a copy per probe.
//!
//! The failure modes it handles:
//!
//! * `ps`/`cancel` are KERNEL verbs. Addressed to the AI agent they come back
//!   `not_here`, and a harness that discards the reply cancels NOTHING;
//! * a dead chain announces itself as `status(reason=error)` on the AI's own stream.
//!   With no subscriber it goes nowhere and a chain that died mid-flight reads as a
//!   model that chose to stop;
//! * the kernel RETURNS `{"error": …}` rather than raising, so a first send that timed
//!   out would score as "the model produced nothing";
//! * a fixed pass budget cannot tell "slower" from "worse": the cap counts passes
//!   since the last NEW call instead ([`super::drive`]).
//!
//! `can` is a REQUIRED argument (deny-all posture: a new agent holds no lines and
//! reaches only its own tree): a silent default is exactly how a probe would stop
//! measuring what it claims to measure.
//!
//! THE CHAT/PROVIDER SPLIT (#615, #632). An AI is TWO agents: the PROVIDER (`<id>_prov`,
//! the backend record: endpoint, model, key, KV slots, and the request knobs it sends with
//! every request: sampling, max_tokens) completes passes and holds no conversation; the
//! CHAT (`ai_chat.tools`) holds the conversation and every line, and completes through the
//! provider its `provider_id` names, by its own line on it.
//! [`make_chat`] is the ONE place the suite builds an AI.

use super::backends::Backend;
use super::memstore::{self, ai_memory_meta};
use super::passes::{errored_status, register, Passes};
use super::proxy::{quote_str, Limits};
use super::transcript::Transcript;
use super::wire::{self, HOME};
use crate::fixtures;
use crate::host::HostKernel;
use crate::lines::{self, ROOT};
use crate::stores::{CREDS, MEMORY};
use crate::Result;
use serde_json::{json, Map, Value};
use std::sync::{Arc, Mutex};

/// The chat's bundle.
pub const CHAT_MODULE: &str = "ai_chat.tools";
/// Record fields the CHAT takes too (it sizes its own context).
pub const CHAT_SHARED: [&str; 3] = ["model", "context_window", "caching"];
/// The request knobs: the PROVIDER's alone (#632), wherever a backend record or a probe
/// puts them.
pub const KNOBS: [&str; 12] = [
    "temperature",
    "top_p",
    "top_k",
    "min_p",
    "effort",
    "presence_penalty",
    "frequency_penalty",
    "repetition_penalty",
    "no_repeat_ngram_size",
    "seed",
    "stop",
    "max_tokens",
];
/// The fields every chat takes (the kernel's `ai_core` record): the CHAT's alone too.
pub const CHAT_ONLY_EXTRA: [&str; 13] = [
    "call_form",
    "repeat_check",
    "output_reserve",
    "context_strategy",
    "recent_n",
    "cache_primer_until",
    "transport_retries",
    "system_prompt",
    "file_bridge_id",
    "system_prompt_file",
    "pre_system_prompt",
    "post_system_prompt",
    "image_max_bytes",
];
/// Record fields that are the PROVIDER's only, wherever a probe puts them.
pub const PROVIDER_ONLY: [&str; 7] = [
    "handler_module",
    "endpoint",
    "credentials",
    "num_ctx",
    "kv_slots",
    "kv_overflow",
    "thinking_display",
];

fn chat_only(k: &str) -> bool {
    CHAT_ONLY_EXTRA.contains(&k) || k == "image_max_pixels"
}

/// `(provider fields, chat fields)` from a backend record and a probe's extra fields.
#[must_use]
pub fn split_record(
    backend_record: &Map<String, Value>,
    extra: &Map<String, Value>,
) -> (Map<String, Value>, Map<String, Value>) {
    let mut prov = backend_record.clone();
    let mut chat = Map::new();
    for k in CHAT_SHARED {
        if let Some(v) = prov.get(k) {
            chat.insert(k.into(), v.clone());
        }
    }
    let moved: Vec<String> = prov.keys().filter(|k| chat_only(k)).cloned().collect();
    for k in moved {
        if let Some(v) = prov.shift_remove(&k) {
            chat.insert(k, v);
        }
    }
    for (k, v) in extra {
        if k == "num_ctx"
            && !prov
                .get("handler_module")
                .and_then(Value::as_str)
                .is_some_and(|h| h.starts_with("ollama"))
        {
            continue; // the window ollama LOADS the model with; no other provider has the field
        }
        if PROVIDER_ONLY.contains(&k.as_str()) || KNOBS.contains(&k.as_str()) {
            prov.insert(k.clone(), v.clone());
        } else {
            chat.insert(k.clone(), v.clone());
            if CHAT_SHARED.contains(&k.as_str()) {
                prov.insert(k.clone(), v.clone());
            }
        }
    }
    (prov, chat)
}

/// The two create_agent payloads `(provider, chat)` for one AI. `chat` is the payload a
/// probe would write for ONE agent (id, parent_id, can, memory, and any record
/// fields); the chat's `can` gets its line on the provider; backend fields and the request
/// knobs in it go to the provider. Pure.
///
/// # Errors
/// A chat with no `id`.
pub fn chat_pair(
    backend: &Backend,
    chat: &Map<String, Value>,
    provider_id: Option<&str>,
    parent: &str,
) -> Result<(Map<String, Value>, Map<String, Value>)> {
    let mut chat = chat.clone();
    chat.shift_remove("type");
    let cid = chat
        .get("id")
        .and_then(Value::as_str)
        .ok_or("chat_pair: the chat names no id")?
        .to_string();
    let pid = provider_id.map_or_else(|| format!("{cid}_prov"), str::to_string);
    let (mut prov_fields, mut chat_fields) =
        split_record(&backend.record(Some(&cid), &Map::new()), &chat);
    prov_fields.shift_remove("id");
    for k in ["can", "parent_id", "memory_store_id", "description"] {
        prov_fields.shift_remove(k);
    }
    let mut prov_can = Map::new();
    prov_can.insert(MEMORY.into(), lines::all());
    if backend.key_ref.is_some() {
        prov_can.insert(CREDS.into(), fixtures::get());
    }
    let mut prov = Map::new();
    prov.insert("type".into(), json!("create_agent"));
    prov.insert(
        "parent_id".into(),
        json!(chat
            .get("parent_id")
            .and_then(Value::as_str)
            .unwrap_or(parent)),
    );
    prov.insert("id".into(), json!(pid));
    prov.extend(prov_fields);
    prov.insert("memory_store_id".into(), json!(MEMORY));
    prov.insert("can".into(), Value::Object(prov_can));
    let mut can = chat_fields
        .get("can")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    can.insert(pid.clone(), fixtures::provider());
    // the KEY is the provider's: the chat names no credentials and reads no `creds`
    chat_fields.shift_remove("credentials");
    can.shift_remove(CREDS);
    chat_fields.insert("can".into(), Value::Object(can));
    let mut payload = Map::new();
    payload.insert("type".into(), json!("create_agent"));
    payload.extend(chat_fields);
    payload.insert("handler_module".into(), json!(CHAT_MODULE));
    payload.insert("provider_id".into(), json!(pid));
    Ok((prov, payload))
}

/// Create the chat, and the provider it names. THE CALLER NAMES THE PROVIDER (#632):
/// `provider_id` is a provider that is already there — the chat is made on it, its own
/// `can` carrying the line on it; none given, a new provider is made from the plug
/// ([`chat_pair`]) first, so the chat's line names an id that exists. A REBOOTED
/// kernel hydrates the pair from its state folder, so only a missing half is created.
/// Returns `(chat_id, provider_id)`.
///
/// # Errors
/// A refused create, or a named provider that is not there.
pub async fn make_chat(
    k: &HostKernel,
    backend: &Backend,
    chat: &Map<String, Value>,
    provider_id: Option<&str>,
) -> Result<(String, String)> {
    let (prov, payload) = chat_pair(backend, chat, provider_id, HOME)?;
    let pid = prov["id"].as_str().unwrap_or_default().to_string();
    let live: std::collections::HashSet<String> = wire::agent_ids(k).await?.into_iter().collect();
    if provider_id.is_some() {
        if !live.contains(&pid) {
            return Err(format!("make_chat: the provider {pid} it names is not there").into());
        }
    } else if !live.contains(&pid) {
        k.create(Value::Object(prov))
            .await
            .map_err(|e| format!("create_agent({pid}) refused: {e}"))?;
    }
    let cid = payload["id"].as_str().unwrap_or_default().to_string();
    if live.contains(&cid) {
        return Ok((cid, pid));
    }
    let made = k
        .create(Value::Object(payload))
        .await
        .map_err(|e| format!("create_agent({cid}) refused: {e}"))?;
    Ok((made["id"].as_str().unwrap_or(&cid).to_string(), pid))
}

/// A live, wired AI agent plus everything needed to watch and stop it.
pub struct Connected {
    /// The chat's id.
    pub id: String,
    /// The bounds the drive loop keeps.
    pub limits: Limits,
    /// What cuts the run: a failed pass, a context too small, a runaway pass. Shared
    /// with the transcript's own tripwires.
    pub trips: Arc<Mutex<Vec<String>>>,
    /// How many of the trips an earlier task ended with: the next task on this connection is
    /// not cut by them.
    pub past_trips: usize,
    /// Every `context:compacted` event this agent pushed, in order — the ONLY non-racy
    /// record that compaction actually happened. `context_status` reports the LAST
    /// projection, overwritten every pass: a run that compacted five times and then
    /// ended on a pass that fit reads `fired: false` there.
    pub compactions: Arc<Mutex<Vec<Value>>>,
    /// Its passes, followed off its own `status` events.
    pub pass_watch: Passes,
    /// What it said, read from its rows.
    pub transcript: Transcript,
    /// The chat's provider: its `usage` verb is the app's own token, cache and cost count.
    pub provider_id: String,
    spy: Option<crate::fixtures::passes::Watch>,
}

impl Connected {
    /// Passes that have landed.
    #[must_use]
    pub fn passes(&self) -> usize {
        self.transcript.n
    }

    /// Every pass joined.
    #[must_use]
    pub fn text(&self) -> String {
        self.transcript.text()
    }

    /// The trips so far.
    #[must_use]
    pub fn trips(&self) -> Vec<String> {
        self.trips.lock().expect("trips").clone()
    }

    /// The compaction events so far.
    #[must_use]
    pub fn compactions(&self) -> Vec<Value> {
        self.compactions.lock().expect("compactions").clone()
    }

    /// Read the rows once more NOW (the drive loop's own poll is throttled to 1 s) and
    /// return what the model said.
    ///
    /// # Errors
    /// A failed store dump.
    pub async fn said(&mut self, k: &HostKernel) -> Result<String> {
        self.transcript.refresh(k, true).await?;
        Ok(self.transcript.text())
    }

    /// Stop watching.
    pub fn close(&mut self) {
        self.spy.take();
        self.pass_watch.close();
    }
}

impl Drop for Connected {
    fn drop(&mut self) {
        self.close();
    }
}

/// What [`connect`] takes beyond the kernel and the plug.
#[derive(Debug, Clone, Default)]
pub struct ConnectOpts {
    /// The chat's own `can` lines (REQUIRED in meaning: nothing is defaulted).
    pub can: Map<String, Value>,
    /// The chat's id (default `ai`).
    pub agent_id: Option<String>,
    /// The bounds (default: the environment's).
    pub limits: Option<Limits>,
    /// Record fields beyond the wiring.
    pub record: Map<String, Value>,
}

/// A call that ENDED for any reason but `ok` (#714 phases). `failed` is an error, the
/// per-send ceiling (`timeout`, NO error key) or retries run out (`gave_up`);
/// `done{reason:"cancelled"}` is a cancel. `detail.error` alone is not enough: without
/// this, a chain that died at the ceiling and a model that chose to stop write the
/// identical transcript. An answer with no call ends the pass `done` with reason `ok`.
#[must_use]
pub fn died(ev: &Value) -> bool {
    if ev["type"] != "status" {
        return false;
    }
    let reason = &ev["detail"]["reason"];
    ev["phase"] == "failed" || (ev["phase"] == "done" && !(reason.is_null() || reason == "ok"))
}

fn ended(ev: &Value) -> bool {
    ev["type"] == "status" && matches!(ev["phase"].as_str(), Some("done" | "failed"))
}

fn show(v: &Value) -> String {
    v.as_str().map_or_else(|| quote_str(v), str::to_string)
}

fn failed(trips: &Mutex<Vec<String>>, msg: &str) {
    println!("\n  ** PASS FAILED: {msg} **\n");
    trips
        .lock()
        .expect("trips")
        .push(format!("pass failed: {msg}"));
}

/// Take one event of the AI's own stream: what a watcher of a connected AI trips on.
pub fn spy_event(
    ev: &Value,
    passes: &Passes,
    trips: &Mutex<Vec<String>>,
    compactions: &Mutex<Vec<Value>>,
) {
    passes.note(ev);
    let det = &ev["detail"];
    if errored_status(ev) {
        failed(trips, &show(&det["error"]));
    }
    if died(ev) {
        failed(trips, &format!("pass ended: {}", show(&det["reason"])));
    } else if ended(ev) {
        // EVERY CALL'S END, not only a failed one, so a chain that stopped after a
        // clean end says HOW it ended.
        println!("  · pass ended: {}", det["reason"].as_str().unwrap_or("ok"));
    }
    if ev["type"] == "context" && ev["phase"] == "too_small" {
        failed(trips, &format!("context too_small: {}", quote_str(det)));
    }
    if ev["type"] == "context" && ev["phase"] == "compacted" {
        compactions.lock().expect("compactions").push(det.clone());
    }
}

/// Create the AI agent with its own `can` lines and install the watch.
///
/// `rest` (the leg) reaches the AI by position, `ws` by its seeded `rest` line;
/// nothing is written on any target.
///
/// # Errors
/// A refused create, or a limits variable that is not a number.
pub async fn connect(k: &HostKernel, backend: &Backend, opts: ConnectOpts) -> Result<Connected> {
    let limits = match opts.limits {
        Some(l) => l,
        None => Limits::from_env()?,
    };
    let mut can = opts.can;
    // `docs` IS `reflect` on the root (`tier`, `verb`, `part`): every AI the suite
    // connects reads docs by a `reflect` line on the root, merged into whatever the
    // fixture already gives the root. A higher level already includes `call`.
    let have = can.get(ROOT).cloned().unwrap_or(json!({}));
    if have.get("update").is_none() && have.get("create").is_none() {
        let mut verbs: Vec<String> = have["call"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect();
        verbs.push("reflect".into());
        verbs.sort();
        verbs.dedup();
        can.insert(ROOT.into(), json!({"call": verbs}));
    }
    let aid = opts.agent_id.unwrap_or_else(|| "ai".into());
    let mut meta = Map::new();
    meta.insert("type".into(), json!("create_agent"));
    meta.insert("parent_id".into(), json!(HOME));
    meta.insert("id".into(), json!(aid));
    meta.insert("context_window".into(), json!(limits.ctx));
    meta.insert("num_ctx".into(), json!(limits.ctx));
    // ITS MEMORY — the conversation lives in the kernel's `memory` store, named on the
    // record and reached by the AI's own line on it.
    meta.extend(ai_memory_meta(&can));
    meta.extend(opts.record);
    // THE PAIR: the provider from the backend record, the chat from the rest.
    let (aid, provider_id) = make_chat(k, backend, &meta, None).await?;

    let pass_watch = Passes::new();
    register(&aid, &pass_watch);
    let mut transcript = Transcript::new(&aid);
    // what the agent already holds (a planted past, a kept store) is not this run's passes
    // BOUNDED; a dump that fails or stalls is an empty baseline
    match tokio::time::timeout(
        super::transcript::POLL_BOUND,
        memstore::rows_of(k, &aid, false),
    )
    .await
    {
        Ok(Ok(rows)) => transcript.baseline(&rows),
        Ok(Err(e)) => println!("  ** baseline dump failed (empty baseline): {e} **"),
        Err(_) => println!(
            "  ** baseline dump took over {}s (empty baseline) **",
            super::transcript::POLL_BOUND.as_secs()
        ),
    }
    let trips = transcript.trips.clone();
    let compactions: Arc<Mutex<Vec<Value>>> = Arc::default();
    let mut conn = Connected {
        id: aid.clone(),
        limits,
        trips,
        past_trips: 0,
        compactions,
        pass_watch,
        transcript,
        provider_id,
        spy: None,
    };

    // SEE A DEAD CHAIN — over the socket. A failed pass announces itself as a `status`
    // carrying `detail.error`; with nobody listening a chain that died mid-flight looks
    // exactly like a model that chose to stop. LIVE BEFORE THE FIRST SEND: the pass
    // that send starts is followed too.
    let (passes, trips, compactions) = (
        conn.pass_watch.clone(),
        conn.trips.clone(),
        conn.compactions.clone(),
    );
    match fixtures::passes::Watch::start_tapped(k.port, &aid, move |ev| {
        spy_event(ev, &passes, &trips, &compactions)
    })
    .await
    {
        Ok(w) => conn.spy = Some(w),
        Err(e) => println!("  ** event watch unavailable: {e} **"),
    }
    Ok(conn)
}

/// Merge `add` into `aid`'s own `can` and write it back (`update_agent` replaces the
/// whole field), as `rest`: every target `add` names must exist. Returns the `can`
/// written.
///
/// # Errors
/// An agent that is not reachable, or an update the kernel refuses.
pub async fn add_lines(
    k: &HostKernel,
    aid: &str,
    add: &Map<String, Value>,
) -> Result<Map<String, Value>> {
    let rec = wire::record(k, aid).await?;
    if !crate::value::truthy(&rec) {
        return Err(format!("add_lines: {aid} is not reachable from {HOME}").into());
    }
    let mut can = rec["can"].as_object().cloned().unwrap_or_default();
    can.extend(add.clone());
    let r = wire::send(
        k,
        &k.root_id,
        json!({"type": "update_agent", "id": aid, "can": can}),
    )
    .await?;
    if r["updated"] != json!(true) {
        return Err(format!(
            "add_lines: update_agent {aid}.can={} refused: {r}",
            Value::Object(can)
        )
        .into());
    }
    Ok(can)
}

/// The human's line on `aid` (`human(ai=[])` made it with none), written once `aid`
/// exists: a line on a missing id is refused. Returns the human's `can`.
///
/// # Errors
/// As [`add_lines`].
pub async fn human_line(
    k: &HostKernel,
    aid: &str,
    human_id: Option<&str>,
) -> Result<Map<String, Value>> {
    let mut add = Map::new();
    add.insert(aid.into(), lines::all());
    add_lines(k, human_id.unwrap_or("user"), &add).await
}

/// The bundle of a probe hand: `user_probe`'s `send` dispatches any payload AS the
/// hand, so a call through it is gated on the hand's own lines and position.
pub const HAND_MODULE: &str = "user_probe.tools";

/// Create a HAND: a `user_probe` agent `aid` under `parent` (the home when none),
/// holding exactly the lines `can` (none when absent). A probe sends through it with
/// [`relay`] to see what those lines and that position reach, before any model runs;
/// the probe deletes it when done.
///
/// # Errors
/// A refused create.
pub async fn probe_agent(
    k: &HostKernel,
    aid: &str,
    can: Option<&Map<String, Value>>,
    parent: Option<&str>,
) -> Result<Value> {
    let mut payload = json!({"type": "create_agent", "parent_id": parent.unwrap_or(HOME), "id": aid, "handler_module": HAND_MODULE});
    if let Some(c) = can.filter(|c| !c.is_empty()) {
        payload["can"] = Value::Object(c.clone());
    }
    let r = wire::send(k, &k.root_id, payload).await?;
    if !r.is_object() || crate::value::truthy(&r["error"]) {
        return Err(format!("probe_agent: create {aid} refused: {r}").into());
    }
    Ok(r)
}

/// Send `payload` to `target` AS `via` (a hand or the human: `user_probe`'s `send`) and
/// return the target's answer. When the hop to `via` itself fails (no `{sent,
/// result}`), the answer is `{"error", "relay": <that reply>}`, so a refusal of the hop
/// never reads as the target's answer.
///
/// # Errors
/// A transport failure.
pub async fn relay(k: &HostKernel, via: &str, target: &str, payload: Value) -> Result<Value> {
    let out = wire::send(
        k,
        via,
        json!({"type": "send", "target": target, "payload": payload}),
    )
    .await?;
    if out["sent"] == target && out.get("result").is_some() {
        return Ok(out["result"].clone());
    }
    Ok(json!({"error": format!("relay: the send through {via} failed"), "relay": out}))
}

/// What the fixture human answers. One string, so no probe invents its own — a test
/// that needs a DIFFERENT answer writes that agent's `answer` field.
pub const HUMAN_ANSWER: &str = "do your best judgement";

/// What [`human`] takes.
#[derive(Debug, Clone)]
pub struct HumanOpts {
    /// The human's id (default `user`).
    pub agent_id: String,
    /// Every AI it may task: its line on each.
    pub ai: Vec<String>,
    /// What it answers.
    pub answer: String,
    /// More record fields.
    pub meta: Map<String, Value>,
}

impl Default for HumanOpts {
    fn default() -> Self {
        Self {
            agent_id: "user".into(),
            ai: vec!["ai".into()],
            answer: HUMAN_ANSWER.into(),
            meta: Map::new(),
        }
    }
}

/// Create THE HUMAN as an ordinary agent, with its line on each AI.
///
/// ONE definition: the wiring is the part that is easy to get wrong. The AI and the
/// human are SIBLINGS, so neither reaches the other by position and siblings need a
/// line each way, or the first task is refused and the chain never starts. The AI's
/// `user` line comes from [`connect`]`(can)`. Every AI named here must already exist:
/// a probe whose AI names the human makes the human first (`ai: []`) and adds its line
/// once the AI exists ([`human_line`]).
///
/// # Errors
/// A refused create.
pub async fn human(k: &HostKernel, opts: HumanOpts) -> Result<Value> {
    let can: Map<String, Value> = opts.ai.iter().map(|a| (a.clone(), lines::all())).collect();
    let mut payload = json!({
        "type": "create_agent",
        "parent_id": HOME,
        "handler_module": "user_probe.tools",
        "id": opts.agent_id,
        "answer": opts.answer,
        "description": "The human this kernel belongs to.",
        "can": can,
    });
    if let Some(p) = payload.as_object_mut() {
        p.extend(opts.meta);
    }
    let r = wire::send(k, &k.root_id, payload).await?;
    if crate::value::truthy(&r["error"]) {
        return Err(format!("create {}: {r}", opts.agent_id).into());
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::backends::backend_in;

    fn plug(pairs: &[(&str, &str)]) -> Backend {
        let m: std::collections::BTreeMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).into(), (*v).into()))
            .collect();
        backend_in(
            "vllm",
            &|k| m.get(k).cloned(),
            &crate::crate_root().join("backends"),
        )
        .unwrap()
    }

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap()
    }

    #[test]
    fn a_record_splits_into_provider_identity_and_chat_knobs() {
        let b = plug(&[
            ("FANTASTIC_AI_MODEL", "m"),
            ("VLLM_ENDPOINT", "http://h:1/v1"),
            ("VLLM_KV_SLOTS", "4"),
            ("VLLM_KV_OVERFLOW", "evict"),
            ("VLLM_API_KEY", "k"),
        ]);
        let chat = obj(json!({
            "id": "ai", "parent_id": "rest", "memory_store_id": "memory", "context_window": 32000, "num_ctx": 32000,
            "can": {"notes": {"call": ["*"]}, "creds": {"call": ["get"]}}, "max_tokens": 99, "context_strategy": "fold",
        }));
        let (prov, c) = chat_pair(&b, &chat, None, "rest").unwrap();
        assert_eq!(
            (prov["id"].as_str(), prov["parent_id"].as_str()),
            (Some("ai_prov"), Some("rest"))
        );
        assert_eq!(prov["handler_module"], "vllm_backend.tools");
        assert_eq!(
            (prov["endpoint"].as_str(), prov["kv_slots"].as_i64()),
            (Some("http://h:1/v1"), Some(4))
        );
        // `num_ctx` is the OLLAMA window only: a vllm provider does not take it; the knobs
        // are the provider's (#632)
        assert!(prov.get("num_ctx").is_none());
        assert_eq!(prov["max_tokens"], json!(99));
        assert_eq!(
            prov["credentials"],
            json!({"store": "creds", "ref": "vllm"})
        );
        assert_eq!(
            prov["can"],
            json!({"memory": {"call": ["*"]}, "creds": {"call": ["get"]}})
        );
        assert_eq!(prov["model"], "m");
        // the chat: its own lines plus ONE on the provider, no creds, no knobs, the pair link
        assert_eq!(c["handler_module"], CHAT_MODULE);
        assert_eq!(c["provider_id"], "ai_prov");
        assert_eq!(
            c["can"],
            json!({"notes": {"call": ["*"]}, "ai_prov": {"call": ["complete", "watch", "capabilities"]}})
        );
        assert_eq!(
            (c["context_strategy"].as_str(), c["context_window"].as_i64()),
            (Some("fold"), Some(32000))
        );
        assert!(
            c.get("max_tokens").is_none()
                && c.get("credentials").is_none()
                && c.get("endpoint").is_none()
                && c.get("kv_slots").is_none()
        );
        assert_eq!(c["model"], "m");
        // a chat on a provider that is already there names it, makes no second
        let (p2, c2) = chat_pair(&b, &chat, Some("shared"), "rest").unwrap();
        assert_eq!(
            (p2["id"].as_str(), c2["provider_id"].as_str()),
            (Some("shared"), Some("shared"))
        );
        // a keyless run gives the provider no line on `creds`
        let keyless = plug(&[("FANTASTIC_AI_MODEL", "m")]);
        let (p3, _) = chat_pair(&keyless, &chat, None, "rest").unwrap();
        assert_eq!(p3["can"], json!({"memory": {"call": ["*"]}}));
        assert!(chat_pair(&keyless, &obj(json!({})), None, "rest").is_err());
    }

    #[test]
    fn an_ollama_chat_hands_its_window_to_the_provider() {
        let m = |k: &str| match k {
            "FANTASTIC_AI_MODEL" => Some("m".to_string()),
            "CTX" => Some("8192".to_string()),
            _ => None,
        };
        let b = backend_in("ollama", &m, &crate::crate_root().join("backends")).unwrap();
        let (prov, chat) = chat_pair(
            &b,
            &obj(json!({"id": "ai", "num_ctx": 4096, "context_window": 4096})),
            None,
            "rest",
        )
        .unwrap();
        assert_eq!(prov["num_ctx"], 4096);
        assert_eq!(
            (
                prov["context_window"].as_i64(),
                chat["context_window"].as_i64()
            ),
            (Some(4096), Some(4096))
        );
    }

    #[test]
    fn a_pass_that_ended_any_way_but_ok_is_a_death() {
        let st = |phase: &str, reason: Option<&str>| json!({"type": "status", "phase": phase, "detail": {"reason": reason}});
        assert!(died(&st("failed", Some("timeout"))));
        assert!(died(&st("done", Some("cancelled"))));
        assert!(!died(&st("done", Some("ok"))));
        assert!(!died(&st("done", None)));
        assert!(!died(&st("thinking", None)));
        assert!(!died(&json!({"type": "token", "phase": "failed"})));
    }

    #[test]
    fn the_event_spy_trips_on_errors_deaths_and_a_small_context() {
        let (passes, trips, comp) = (
            Passes::new(),
            Mutex::new(Vec::new()),
            Mutex::new(Vec::new()),
        );
        spy_event(
            &json!({"type": "status", "phase": "thinking"}),
            &passes,
            &trips,
            &comp,
        );
        spy_event(
            &json!({"type": "status", "phase": "done", "detail": {"reason": "ok"}}),
            &passes,
            &trips,
            &comp,
        );
        assert!(trips.lock().unwrap().is_empty());
        spy_event(
            &json!({"type": "status", "phase": "retrying", "detail": {"error": "bad call"}}),
            &passes,
            &trips,
            &comp,
        );
        assert!(
            trips.lock().unwrap().is_empty(),
            "a retry is the call still live"
        );
        spy_event(
            &json!({"type": "status", "phase": "failed", "detail": {"error": "boom", "reason": "error"}}),
            &passes,
            &trips,
            &comp,
        );
        assert_eq!(
            *trips.lock().unwrap(),
            ["pass failed: boom", "pass failed: pass ended: error"]
        );
        spy_event(
            &json!({"type": "context", "phase": "too_small", "detail": {"n": 1}}),
            &passes,
            &trips,
            &comp,
        );
        assert_eq!(
            trips.lock().unwrap()[2],
            "pass failed: context too_small: {'n': 1}"
        );
        spy_event(
            &json!({"type": "context", "phase": "compacted", "detail": {"dropped_messages": 4}}),
            &passes,
            &trips,
            &comp,
        );
        assert_eq!(comp.lock().unwrap().len(), 1);
        // thinking, done; a `retrying` after the end starts the next pass, `failed` ends it
        assert_eq!((passes.starts(), passes.ends()), (2, 2));
    }
}
